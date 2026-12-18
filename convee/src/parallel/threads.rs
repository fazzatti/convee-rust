//! Dedicated threads with private mutable state. Channels are internal and
//! carry typed values directly. An active job is never retried.
use super::{
    Control,
    worker::{Config, Factory, WorkerError},
};
use crate::{
    BatchError, Cancellation, Context, Data, Domain, Outcome, Runtime,
    context::lock,
    core,
    ownership::{OwnerError, Resource},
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
    input: I,
    context: Context<X>,
    runtime: Arc<dyn Runtime>,
    reply: oneshot::Sender<Outcome<O, E>>,
}

struct Thread<I, O, E, X> {
    tx: mpsc::Sender<Request<I, O, E, X>>,
    join: thread::JoinHandle<()>,
}

impl<I, O, E, X> Thread<I, O, E, X> {
    fn stop(self) -> Result<(), OwnerError> {
        drop(self.tx);
        self.join
            .join()
            .map_err(|_| OwnerError::Cleanup("worker thread panicked on shutdown".into()))
    }
}

struct Slot<I, O, E, X> {
    initialized: bool,
    thread: Option<Thread<I, O, E, X>>,
}

#[derive(Default)]
struct Budget {
    used: usize,
    unavailable: bool,
    failed: Option<OwnerError>,
}

struct Inner<I, O, E, X> {
    config: Config,
    factory: Factory<I, O, E, X>,
    slots: Vec<AsyncMutex<Slot<I, O, E, X>>>,
    budget: Mutex<Budget>,
    stop: Cancellation,
}

pub(super) struct Threads<I, O, E, X>(Arc<Inner<I, O, E, X>>);

impl<I: Data, O: Data, E: Domain, X: Data + Default> Threads<I, O, E, X> {
    pub fn new(config: Config, factory: Factory<I, O, E, X>) -> Self {
        let slots = (0..config.count)
            .map(|_| {
                AsyncMutex::new(Slot {
                    initialized: false,
                    thread: None,
                })
            })
            .collect();
        Self(Arc::new(Inner {
            config,
            factory,
            slots,
            budget: Mutex::default(),
            stop: Cancellation::default(),
        }))
    }

    pub fn available(&self) -> bool {
        !lock(&self.0.budget).unavailable
    }

    pub async fn call(
        &self,
        input: I,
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
        let thread = slot.thread.as_ref().expect("ready slot");
        // A disconnected channel drops the request and closes its oneshot.
        drop(thread.tx.send(request));
        let deadline = rt.sleep(inner.config.timeout);
        let response =
            match future::select(receive, future::select(deadline, inner.stop.cancelled())).await {
                Either::Left((reply, _)) => match reply {
                    Ok(Ok(v)) => return Ok(v),
                    Ok(Err(error))
                        if !error.runtime_cause().is_some_and(|d| d.code == "RT_PANIC") =>
                    {
                        return Err(WorkerError::Task(Box::new(error)));
                    }
                    _ => WorkerError::Crash,
                },
                Either::Right((why, rx)) => {
                    signal.cancel();
                    // Native code cannot be killed safely. Keep the slot until the
                    // remote job has actually finished, even for a late response.
                    let _ = rx.await;
                    if matches!(why, Either::Left(_)) {
                        WorkerError::Timeout
                    } else {
                        WorkerError::Unavailable
                    }
                }
            };
        inner.retire(&mut slot);
        Err(response)
    }
}

impl<I: Data, O: Data, E: Domain, X: Data + Default> Inner<I, O, E, X> {
    fn retire(&self, slot: &mut Slot<I, O, E, X>) {
        let result = slot.thread.take().map_or(Ok(()), Thread::stop);
        let mut budget = lock(&self.budget);
        if let Err(e) = result {
            budget.failed = Some(e)
        }
        if !core::may_restart(
            budget.used,
            self.config.restarts,
            slot.initialized,
            budget.failed.is_some(),
        ) {
            budget.unavailable = true;
        }
    }

    async fn ensure(
        &self,
        slot: &mut Slot<I, O, E, X>,
        rt: Arc<dyn Runtime>,
    ) -> Result<(), WorkerError<E>> {
        loop {
            {
                let mut budget = lock(&self.budget);
                if budget.unavailable {
                    return Err(WorkerError::Unavailable);
                }
                if slot.thread.is_some() {
                    return Ok(());
                }
                if slot.initialized {
                    if !core::may_restart(budget.used, self.config.restarts, true, false) {
                        budget.unavailable = true;
                        return Err(WorkerError::Unavailable);
                    }
                    budget.used += 1;
                }
            }
            let result = self.start(slot, rt.clone()).await;
            match result {
                Ok(()) => {
                    slot.initialized = true;
                    return Ok(());
                }
                Err(e) => {
                    self.retire(slot);
                    if lock(&self.budget).unavailable {
                        return Err(e);
                    }
                }
            }
        }
    }

    async fn start(
        &self,
        slot: &mut Slot<I, O, E, X>,
        rt: Arc<dyn Runtime>,
    ) -> Result<(), WorkerError<E>> {
        let (tx, rx) = mpsc::channel::<Request<I, O, E, X>>();
        let (ready, started) = oneshot::channel();
        let init = self.factory.clone();
        let join = self
            .config
            .threads
            .start(Box::new(move || {
                let init = std::panic::catch_unwind(AssertUnwindSafe(|| init()));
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
            }))
            .map_err(|e| WorkerError::Startup(e.to_string().into()))?;
        slot.thread = Some(Thread { tx, join });
        match future::select(started, rt.sleep(self.config.startup)).await {
            Either::Left((Ok(Ok(())), _)) => Ok(()),
            Either::Left((Ok(Err(e)), _)) => Err(WorkerError::Startup(e)),
            Either::Left((Err(_), _)) => Err(WorkerError::Crash),
            Either::Right((_, rx)) => {
                let _ = rx.await;
                Err(WorkerError::StartupTimeout)
            }
        }
    }
}

impl<I: Data, O: Data, E: Domain, X: Data + Default> Resource for Threads<I, O, E, X> {
    fn release(&self) -> Result<(), OwnerError> {
        let mut failure = lock(&self.0.budget).failed.clone();
        for slot in &self.0.slots {
            let mut slot = slot.try_lock().expect("all worker leases have settled");
            if let Some(thread) = slot.thread.take() {
                if let Err(e) = thread.stop() {
                    failure = Some(e)
                }
            }
        }
        failure.map_or(Ok(()), Err)
    }
}

impl<I: Data, O: Data, E: Domain, X: Data + Default> Control for Threads<I, O, E, X> {
    fn ready(&self, rt: Arc<dyn Runtime>) -> BoxFuture<'static, Result<(), BatchError>> {
        let inner = self.0.clone();
        async move {
            if inner.slots.is_empty() {
                return Err(BatchError::new("WRK_CONFIG", "empty group"));
            }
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
