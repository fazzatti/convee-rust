#![doc = include_str!("README.md")]

pub use crate::core::Phase;
use crate::{Cancellation, Runtime, State, context::lock, core};
use event_listener::Event;
use futures::future::{self, Either};
use std::{
    panic::AssertUnwindSafe,
    sync::{Arc, Mutex},
    time::Duration,
};

/// Configuration shared by persistent workers and guest instances.
///
/// The default has no idle timer. A successful close is permanent unless reopening is
/// enabled. Disposal always prevents further admissions.
#[derive(Debug, Clone, Copy, Default)]
pub struct Policy {
    /// Allow an ordinary successful close to be followed by a fresh generation.
    pub reopen_on_use: bool,
    /// Automatically close after this much inactivity. Requires a timer adapter.
    pub idle_timeout: Option<Duration>,
}
impl Policy {
    /// Enable reuse after an explicit or automatic successful close.
    ///
    /// Pass `true` for a dormant state that allocates a fresh generation on the next
    /// accepted call. A disposal or cleanup failure remains terminal.
    pub fn reopen_on_use(mut self, enabled: bool) -> Self {
        self.reopen_on_use = enabled;
        self
    }
    /// Schedule idle retirement after the last full invocation completes.
    ///
    /// Supply a positive duration. Zero or a missing timer adapter fails admission. New
    /// work cancels any pending idle retirement before starting its own lifecycle.
    pub fn idle_timeout(mut self, d: Duration) -> Self {
        self.idle_timeout = Some(d);
        self
    }
}

/// Read-only lifecycle state.
///
/// The phase and active count describe one instant. A new generation increments
/// `generation`, even if the previous owner closed while idle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Status {
    /// Current phase.
    pub phase: Phase,
    /// Number of admitted invocations including warmups and outstanding finalizers.
    pub active: usize,
    /// How many persistent generations have been created.
    pub generation: u64,
}

/// Resource failure preceding work or during finalization.
///
/// A rejected admission runs no resource body. A failed release closes the owner
/// permanently so a later generation cannot silently hide a cleanup failure.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OwnerError {
    /// The owner is closing or permanently closed.
    Closed,
    /// The owner has reached its maximum number of simultaneous calls.
    Capacity,
    /// Zero capacity, zero idle duration or unavailable idle timer.
    Configuration,
    /// A resource could not be retired safely. The owner becomes terminal.
    Cleanup(Arc<str>),
}

impl std::fmt::Display for OwnerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Closed => f.write_str("the owner is closing or closed"),
            Self::Capacity => f.write_str("the owner has reached capacity"),
            Self::Configuration => f.write_str("invalid resource limits or unavailable idle timer"),
            Self::Cleanup(why) => write!(f, "resource cleanup failed ({why})"),
        }
    }
}
impl std::error::Error for OwnerError {}

pub(crate) trait Resource: State {
    // An abandoned native call can need the caller's reactor to finish.
    // Never join a thread in that state on the reactor itself.
    fn needs_drain(&self) -> bool {
        false
    }
    fn defer(&self, job: Box<dyn FnOnce() + Send>) -> Result<(), OwnerError> {
        defer(job)
    }
    fn release(&self) -> Result<(), OwnerError>;
}

struct Life<R> {
    status: Status,
    terminal: bool,
    releasing: bool,
    current: Option<Arc<R>>,
    failure: Option<OwnerError>,
    timer: Option<Cancellation>,
    epoch: u64,
}

pub(crate) struct Pool<R> {
    create: Box<dyn Fn() -> R + Send + Sync>,
    limit: usize,
    policy: Option<Policy>,
    life: Mutex<Life<R>>,
    changed: Event,
}

pub(crate) struct Lease<R: Resource> {
    pool: Arc<Pool<R>>,
    value: Option<Arc<R>>,
    runtime: Option<Arc<dyn Runtime>>,
}

impl<R: Resource> Pool<R> {
    pub fn new(create: impl Fn() -> R + State, limit: usize, policy: Option<Policy>) -> Arc<Self> {
        Arc::new(Self {
            create: Box::new(create),
            limit,
            policy,
            changed: Event::new(),
            life: Mutex::new(Life {
                status: Status {
                    phase: Phase::Open,
                    active: 0,
                    generation: 0,
                },
                terminal: false,
                releasing: false,
                current: None,
                failure: None,
                timer: None,
                epoch: 0,
            }),
        })
    }

    #[cfg(feature = "parallel")]
    pub fn terminate(self: &Arc<Self>, signal: impl FnOnce(&R)) {
        // Atomically stop admission and snapshot the live generation.
        let mut life = lock(&self.life);
        life.terminal = true;
        let generation = life.current.clone();
        drop(life);
        if let Some(generation) = generation {
            signal(&generation)
        }
        self.dispose()
    }

    #[cfg(any(test, feature = "parallel", feature = "wasm"))]
    pub fn status(&self) -> Status {
        lock(&self.life).status
    }

    fn available(life: &Life<R>) -> Result<(), OwnerError> {
        if let Some(error) = &life.failure {
            return Err(error.clone());
        }
        if core::accepts(life.status.phase, life.terminal) {
            Ok(())
        } else {
            Err(OwnerError::Closed)
        }
    }

    #[cfg(any(test, feature = "parallel", feature = "wasm"))]
    pub fn check(&self) -> Result<(), OwnerError> {
        Self::available(&lock(&self.life))
    }

    pub fn enter(
        self: &Arc<Self>,
        runtime: Option<Arc<dyn Runtime>>,
    ) -> Result<Lease<R>, OwnerError> {
        let mut life = lock(&self.life);
        Self::available(&life)?;
        if self.limit == 0
            || self
                .policy
                .and_then(|p| p.idle_timeout)
                .is_some_and(|d| d.is_zero() || runtime.is_none())
        {
            return Err(OwnerError::Configuration);
        }
        let active =
            core::admitted(life.status.active, 1, self.limit).ok_or(OwnerError::Capacity)?;
        let value = if self.policy.is_some() {
            if life.current.is_none() {
                life.current = Some(Arc::new((self.create)()));
                life.status.generation += 1;
            }
            life.current.clone().expect("initialized generation")
        } else {
            Arc::new((self.create)())
        };
        let timer = life.timer.take();
        life.epoch = life.epoch.wrapping_add(1);
        life.status.phase = Phase::Open;
        life.status.active = active;
        drop(life);
        if let Some(t) = timer {
            t.cancel()
        }
        Ok(Lease {
            pool: self.clone(),
            value: Some(value),
            runtime,
        })
    }

    fn retire(self: &Arc<Self>) -> Result<(), OwnerError> {
        let mut life = lock(&self.life);
        if !core::may_retire(life.status.phase, life.status.active, life.releasing) {
            return life.failure.clone().map_or(Ok(()), Err);
        }
        life.releasing = true;
        let generation = life.current.take();
        drop(life);
        if let Some(resource) = generation.as_ref().filter(|r| r.needs_drain()) {
            let pool = self.clone();
            let held = resource.clone();
            let scheduled = resource.defer(Box::new(move || {
                let _ = pool.finish_close(release(held));
            }));
            // Publishing a terminal error is safer than blocking an executor
            // if the OS cannot create another reaper thread.
            return scheduled.or_else(|failure| self.finish_close(Err(failure)));
        }
        self.finish_close(generation.map_or(Ok(()), release))
    }

    fn finish_close(&self, result: Result<(), OwnerError>) -> Result<(), OwnerError> {
        let mut life = lock(&self.life);
        life.failure = result.clone().err();
        life.status.phase = core::after_close(
            life.terminal,
            self.policy.is_some_and(|p| p.reopen_on_use),
            result.is_err(),
        );
        life.releasing = false;
        drop(life);
        self.changed.notify(usize::MAX);
        result
    }

    fn begin_close(self: &Arc<Self>, terminal: bool, epoch: Option<u64>) -> u64 {
        let mut life = lock(&self.life);
        let generation = life.status.generation;
        if epoch
            .is_some_and(|expected| !core::idle_matches(expected, life.epoch, life.status.active))
        {
            return generation;
        }
        life.terminal |= terminal;
        if life.status.phase != Phase::Closed {
            life.status.phase = Phase::Closing;
        }
        let timer = life.timer.take();
        drop(life);
        if let Some(signal) = timer {
            signal.cancel()
        }
        let _ = self.retire();
        generation
    }

    #[cfg(any(test, feature = "parallel", feature = "wasm"))]
    pub fn dispose(self: &Arc<Self>) {
        self.begin_close(true, None);
    }

    #[cfg(any(test, feature = "parallel", feature = "wasm"))]
    pub async fn close(self: &Arc<Self>, terminal: bool) -> Result<(), OwnerError> {
        let closing = self.begin_close(terminal, None);
        loop {
            let listener = self.changed.listen();
            {
                let life = lock(&self.life);
                if life.status.generation != closing {
                    // A later generation implies that this close succeeded.
                    return Ok(());
                }
                if life.status.phase != Phase::Closing {
                    return life.failure.clone().map_or(Ok(()), Err);
                }
            }
            listener.await;
        }
    }

    fn leave(
        self: &Arc<Self>,
        value: Arc<R>,
        runtime: Option<Arc<dyn Runtime>>,
    ) -> Result<(), OwnerError> {
        let fresh = if self.policy.is_none() {
            if value.needs_drain() {
                let held = value.clone();
                value.defer(Box::new(move || {
                    let _ = release(held);
                }))
            } else {
                release(value)
            }
        } else {
            Ok(())
        };
        let mut life = lock(&self.life);
        life.status.active = core::release(life.status.active);
        if life.status.active > 0 {
            return fresh;
        }
        if life.status.phase == Phase::Closing {
            drop(life);
            return self.retire();
        }
        if let (Some(timeout), Some(rt)) = (self.policy.and_then(|p| p.idle_timeout), runtime) {
            let cancel = Cancellation::default();
            life.timer = Some(cancel.clone());
            let epoch = life.epoch;
            let weak = Arc::downgrade(self);
            drop(life);
            let scheduled = crate::runtime::timer(&rt, timeout).and_then(|timer| {
                crate::runtime::spawn(
                    &rt,
                    Box::pin(async move {
                        if let Either::Right((result, _)) =
                            future::select(cancel.cancelled(), timer).await
                            && let Some(pool) = weak.upgrade()
                        {
                            pool.begin_close(result.is_err(), Some(epoch));
                        }
                    }),
                )
            });
            if scheduled.is_err() {
                self.begin_close(true, Some(epoch));
                return Err(OwnerError::Configuration);
            }
        }
        fresh
    }
}

fn defer(job: impl FnOnce() + Send + 'static) -> Result<(), OwnerError> {
    std::thread::Builder::new()
        .name("convee-drain".into())
        .spawn(job)
        .map(drop)
        .map_err(drain_error)
}

fn drain_error(error: std::io::Error) -> OwnerError {
    OwnerError::Cleanup(error.to_string().into())
}

fn release<R: Resource>(r: Arc<R>) -> Result<(), OwnerError> {
    std::panic::catch_unwind(AssertUnwindSafe(move || r.release()))
        .unwrap_or_else(|_| Err(OwnerError::Cleanup("panic during resource cleanup".into())))
}

impl<R: Resource> Lease<R> {
    pub fn resource(&self) -> Arc<R> {
        self.value.clone().expect("active lease")
    }
    pub fn finish(mut self) -> Result<(), OwnerError> {
        self.pool.leave(
            self.value.take().expect("active lease"),
            self.runtime.take(),
        )
    }
}
impl<R: Resource> Drop for Lease<R> {
    fn drop(&mut self) {
        if let Some(value) = self.value.take() {
            let _ = self.pool.leave(value, self.runtime.take());
        }
    }
}

#[cfg(test)]
mod unit_tests;
