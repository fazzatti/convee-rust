//! Dedicated threads with private mutable state. Channels are internal and
//! carry typed values directly. An active job is never retried.
use super::worker::{Config, Factory, WorkerError};
use crate::{
    BatchError, Cancellation, Context, Data, Domain, Outcome, Runtime,
    batch::Control,
    context::lock,
    core,
    ownership::{OwnerError, Resource},
    step::Payload,
};
use async_lock::Mutex as AsyncMutex;
use futures::{
    FutureExt,
    channel::oneshot,
    future::{self, BoxFuture, Either},
};
use std::{
    panic::AssertUnwindSafe,
    sync::{Arc, Mutex, mpsc},
    thread,
};

struct Request<I, O, E, X> {
    input: Payload<I>,
    context: Context<X>,
    runtime: Arc<dyn Runtime>,
    reply: oneshot::Sender<Outcome<O, E>>,
}

struct Thread<I, O, E, X> {
    tx: mpsc::Sender<Request<I, O, E, X>>,
    join: thread::JoinHandle<()>,
    startup: Cancellation,
    settled: mpsc::Receiver<()>,
    launched: std::time::Instant,
}

impl<I, O, E, X> Thread<I, O, E, X> {
    fn stop(self, limit: std::time::Duration) -> Result<(), OwnerError> {
        self.startup.cancel();
        drop(self.tx);
        // Even an abandoned warmup must have a bounded shutdown. The
        // sender disconnects after initialization or an initializer panic.
        let remaining = limit.saturating_sub(self.launched.elapsed());
        if let Err(mpsc::RecvTimeoutError::Timeout) = self.settled.recv_timeout(remaining) {
            return Err(unconfirmed());
        }
        self.join
            .join()
            .map_err(|_| OwnerError::Cleanup("worker thread panicked on shutdown".into()))
    }
}

fn unconfirmed() -> OwnerError {
    OwnerError::Cleanup("startup deadline expired or failed, cleanup is unconfirmed".into())
}

// A polled startup can outlive its waiter. Keep the handshake in the
// slot so a later warmup can never mistake a handle for a ready thread.
struct Slot<I, O, E, X> {
    index: usize,
    restart: usize,
    startup: Option<BoxFuture<'static, Result<(), WorkerError<E>>>>,
    orphan: Option<oneshot::Receiver<Outcome<O, E>>>,
    initialized: bool,
    thread: Option<Thread<I, O, E, X>>,
}

// If an unsupervised caller disappears, signal the job and quarantine
// the slot until its reply (including remote finalizers) has drained.
struct Flight<'a, O, E> {
    signal: Cancellation,
    reply: Option<oneshot::Receiver<Outcome<O, E>>>,
    orphan: &'a mut Option<oneshot::Receiver<Outcome<O, E>>>,
}
impl<O, E> Drop for Flight<'_, O, E> {
    fn drop(&mut self) {
        if let Some(reply) = self.reply.take() {
            self.signal.cancel();
            *self.orphan = Some(reply);
        }
    }
}

#[derive(Default)]
struct Budget {
    used: usize,
    unavailable: bool,
    failures: Vec<OwnerError>,
}

struct Inner<I, O, E, X> {
    config: Config,
    step_id: Arc<str>,
    factory: Factory<I, O, E, X>,
    slots: Vec<AsyncMutex<Slot<I, O, E, X>>>,
    budget: Mutex<Budget>,
    stop: Cancellation,
}

pub(super) struct Threads<I, O, E, X>(Arc<Inner<I, O, E, X>>);

impl<I: Data, O: Data, E: Domain, X: Data + Default> Threads<I, O, E, X> {
    pub fn new(config: Config, factory: Factory<I, O, E, X>) -> Self {
        let slots = (0..config.count)
            .map(|index| {
                AsyncMutex::new(Slot {
                    index,
                    restart: 0,
                    startup: None,
                    orphan: None,
                    initialized: false,
                    thread: None,
                })
            })
            .collect();
        Self(Arc::new(Inner {
            step_id: format!("@worker/{}", config.name).into(),
            config,
            factory,
            slots,
            budget: Mutex::default(),
            stop: Cancellation::default(),
        }))
    }

    pub fn step_id(&self) -> Arc<str> {
        self.0.step_id.clone()
    }

    pub fn available(&self) -> bool {
        !lock(&self.0.budget).unavailable
    }

    pub async fn call(
        &self,
        input: Payload<I>,
        ctx: Context<X>,
        rt: Arc<dyn Runtime>,
    ) -> Result<O, WorkerError<E>> {
        let inner = &self.0;
        let mut slot = if let Some(slot) = inner.slots.iter().find_map(|s| s.try_lock()) {
            slot
        } else {
            // Warmup can temporarily own all slots. Wait for the first free one.
            future::select_all(inner.slots.iter().map(|s| Box::pin(s.lock())))
                .await
                .0
        };
        inner.ensure(&mut slot, rt.clone()).await?;
        let (reply, receive) = oneshot::channel();
        let signal = ctx.cancellation().clone();
        let request = Request {
            input,
            context: ctx,
            runtime: rt.clone(),
            reply,
        };
        let deadline =
            crate::runtime::timer(&rt, inner.config.timeout).map_err(|_| WorkerError::Runtime)?;
        let thread = slot.thread.as_ref().expect("ready slot");
        // A disconnected channel drops the request and closes its oneshot.
        drop(thread.tx.send(request));
        let mut flight = Flight {
            signal,
            reply: Some(receive),
            orphan: &mut slot.orphan,
        };
        let receive = flight.reply.as_mut().expect("in flight");
        let response =
            match future::select(receive, future::select(deadline, inner.stop.cancelled())).await {
                Either::Left((reply, _)) => match reply {
                    Ok(Ok(v)) => {
                        flight.reply = None;
                        return Ok(v);
                    }
                    Ok(Err(error))
                        if !error.runtime_cause().is_some_and(|d| d.code == "RT_PANIC") =>
                    {
                        flight.reply = None;
                        return Err(WorkerError::Task(Box::new(error)));
                    }
                    _ => WorkerError::Crash,
                },
                Either::Right((why, rx)) => {
                    flight.signal.cancel();
                    // Native code cannot be killed safely. Keep the slot until the
                    // remote job has actually finished, even for a late response.
                    let _ = rx.await;
                    match why {
                        Either::Left((Ok(()), _)) => WorkerError::Timeout,
                        Either::Left((Err(_), _)) => WorkerError::Runtime,
                        Either::Right(_) => WorkerError::Unavailable,
                    }
                }
            };
        flight.reply = None;
        drop(flight);
        inner.retire(&mut slot);
        Err(response)
    }
}

impl<I: Data, O: Data, E: Domain, X: Data + Default> Inner<I, O, E, X> {
    fn retire(&self, slot: &mut Slot<I, O, E, X>) {
        let limit = self.config.startup;
        let result = slot.thread.take().map_or(Ok(()), |t| t.stop(limit));
        let mut budget = lock(&self.budget);
        if let Err(e) = result {
            budget.failures.push(e)
        }
        if !core::may_restart(
            budget.used,
            self.config.restarts,
            slot.initialized,
            !budget.failures.is_empty(),
        ) {
            budget.unavailable = true;
            drop(budget);
            self.stop.cancel();
        }
    }

    async fn ensure(
        &self,
        slot: &mut Slot<I, O, E, X>,
        rt: Arc<dyn Runtime>,
    ) -> Result<(), WorkerError<E>> {
        if let Some(reply) = &mut slot.orphan {
            let _ = reply.await;
            slot.orphan = None;
            self.retire(slot);
        }
        loop {
            if slot.startup.is_none() {
                let mut budget = lock(&self.budget);
                use crate::core::SlotAction;
                let attached = slot.thread.is_some();
                match core::slot_action(budget.unavailable, attached, slot.initialized) {
                    SlotAction::Reject => return Err(WorkerError::Unavailable),
                    SlotAction::Reuse => return Ok(()),
                    SlotAction::Create => {}
                    SlotAction::Replace => {
                        let failed = !budget.failures.is_empty();
                        let Some(next) = core::restart(budget.used, self.config.restarts, failed)
                        else {
                            budget.unavailable = true;
                            drop(budget);
                            self.stop.cancel();
                            return Err(WorkerError::Unavailable);
                        };
                        budget.used = next;
                        slot.restart = next;
                    }
                }
                drop(budget);
                slot.startup = Some(self.start(slot, rt.clone()));
            }
            let result = slot.startup.as_mut().expect("startup handshake").await;
            slot.startup = None;
            match result {
                Ok(()) => {
                    slot.initialized = true;
                    self.stop.check().map_err(|_| WorkerError::Unavailable)?;
                    return Ok(());
                }
                Err(e) => {
                    if core::abandon_start(
                        slot.thread.is_some(),
                        matches!(e, WorkerError::StartupTimeout),
                        matches!(e, WorkerError::Runtime),
                    ) {
                        // Neither deadline expiry nor a broken clock proves
                        // that the constructor stopped. Remove its channels
                        // and keep the owner from reopening this generation.
                        drop(slot.thread.take());
                        let mut budget = lock(&self.budget);
                        budget.unavailable = true;
                        budget.failures.push(unconfirmed());
                        drop(budget);
                        self.stop.cancel();
                        return Err(e);
                    }
                    self.retire(slot);
                    if lock(&self.budget).unavailable {
                        return Err(e);
                    }
                }
            }
        }
    }

    fn start(
        &self,
        slot: &mut Slot<I, O, E, X>,
        rt: Arc<dyn Runtime>,
    ) -> BoxFuture<'static, Result<(), WorkerError<E>>> {
        // Check timer availability before starting code that could block
        // waiting for this executor. A rejected timer must leave no thread.
        let Ok(timer) = crate::runtime::timer(&rt, self.config.startup) else {
            return future::ready(Err(WorkerError::Runtime)).boxed();
        };
        let (tx, rx) = mpsc::channel::<Request<I, O, E, X>>();
        let (ready, started) = oneshot::channel();
        let init = self.factory.clone();
        let startup = self.stop.child();
        let info = super::WorkerSlot {
            id: crate::context::unique(),
            group: self.config.name.clone(),
            index: slot.index,
            restart: slot.restart,
            signal: startup.clone(),
        };
        let assigned = info.clone();
        let (finished, settled) = mpsc::channel::<()>();
        let launched = std::time::Instant::now();
        let join = std::panic::catch_unwind(AssertUnwindSafe(|| {
            self.config.threads.start_slot(
                &info,
                Box::new(move || {
                    let init = std::panic::catch_unwind(AssertUnwindSafe(|| init(assigned)));
                    drop(finished);
                    let mut body = match init {
                        Ok(Ok(body)) => body,
                        Ok(Err(e)) => {
                            let _ = ready.send(Err(e));
                            return;
                        }
                        Err(_) => return,
                    };
                    let _ = ready.send(Ok(()));
                    for job in rx {
                        let result = std::panic::catch_unwind(AssertUnwindSafe(|| {
                            (body)(job.input, job.context, job.runtime)
                        }));
                        let Ok(value) = result else { break };
                        let _ = job.reply.send(value);
                    }
                }),
            )
        }))
        .unwrap_or_else(|_| Err(std::io::Error::other("thread factory panicked")));
        let result = join.map(|join| {
            slot.thread = Some(Thread {
                tx,
                join,
                startup: startup.clone(),
                settled,
                launched,
            });
        });
        async move {
            result.map_err(|e| {
                startup.cancel();
                WorkerError::Startup(e.to_string().into())
            })?;
            match future::select(started, timer).await {
                Either::Left((Ok(Ok(())), _)) => Ok(()),
                Either::Left((Ok(Err(e)), _)) => Err(WorkerError::Startup(e)),
                Either::Left((Err(_), _)) => Err(WorkerError::Crash),
                Either::Right((Ok(()), _)) => {
                    startup.cancel();
                    Err(WorkerError::StartupTimeout)
                }
                Either::Right((Err(_), _)) => {
                    startup.cancel();
                    Err(WorkerError::Runtime)
                }
            }
        }
        .boxed()
    }
}

impl<I: Data, O: Data, E: Domain, X: Data + Default> Resource for Threads<I, O, E, X> {
    fn needs_drain(&self) -> bool {
        self.0.slots.iter().any(|s| {
            let slot = s.try_lock().expect("all worker leases have settled");
            core::must_drain(slot.orphan.is_some(), slot.startup.is_some())
        })
    }
    fn release(&self) -> Result<(), OwnerError> {
        let mut failures = lock(&self.0.budget).failures.clone();
        for slot in &self.0.slots {
            let mut slot = slot.try_lock().expect("all worker leases have settled");
            if let Some(thread) = slot.thread.take()
                && let Err(e) = thread.stop(self.0.config.startup)
            {
                failures.push(e)
            }
        }
        crate::batch::cleanup_result(failures)
    }
}

impl<I: Data, O: Data, E: Domain, X: Data + Default> Control for Threads<I, O, E, X> {
    fn ready(&self, rt: Arc<dyn Runtime>) -> BoxFuture<'static, Result<(), BatchError>> {
        let inner = self.0.clone();
        async move {
            let tasks = inner.slots.iter().map(|slot| async {
                let mut slot = slot.lock().await;
                inner
                    .ensure(&mut slot, rt.clone())
                    .await
                    .map_err(|e| BatchError::new(e.code(), format!("{} {e:?}", inner.config.name)))
            });
            future::join_all(tasks).await.into_iter().collect()
        }
        .boxed()
    }
    fn terminate(&self) {
        lock(&self.0.budget).unavailable = true;
        self.0.stop.cancel();
    }
}

#[cfg(test)]
mod unit_tests;
