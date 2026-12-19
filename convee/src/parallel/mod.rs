#![doc = include_str!("README.md")]

use crate::{
    Context, Data, State, Step, Unit,
    batch::{BatchError, Builder, Engine, Generation, Groups, Operation, Resolution, Shape},
    ownership::{OwnerError, Policy, Pool, Status},
};
use std::sync::Arc;

/// One thread launch in a worker group.
///
/// An initial launch and its replacements share a slot index. Each launch has
/// a distinct ID and a cancellation token for its own lifetime.
#[derive(Clone)]
pub struct WorkerSlot {
    /// Unique launch ID, including replacement attempts and reopened generations.
    pub id: u64,
    /// The configured group name.
    pub group: Arc<str>,
    /// Zero-based position within the group, stable across replacements.
    pub index: usize,
    /// Zero for initial launches, then the group's one-based replacement attempt.
    pub restart: usize,
    /// Signals cancellation of this launch at startup expiry or shutdown.
    /// Each job also has its own separate cancellation token.
    pub signal: crate::Cancellation,
}

/// Custom thread construction for native workers. Implementations must return
/// a join handle that runs the supplied body exactly once on another thread.
///
/// Use a factory to control thread names, stack sizes or startup policy. A failed launch
/// becomes a worker startup error. Convee owns the returned handle and joins it at
/// retirement.
pub trait ThreadFactory: State {
    /// Start the given worker loop or report why no thread was created.
    ///
    /// Pass the supplied loop to the new thread and return its handle without waiting for
    /// completion.
    ///
    /// # Errors
    ///
    /// Return the OS launch error when no thread was created. A panic during startup also
    /// surfaces as a startup failure.
    fn start(&self, run: Box<dyn FnOnce() + Send>) -> std::io::Result<std::thread::JoinHandle<()>>;

    /// Launch a thread with its group, index and replacement metadata.
    ///
    /// Override this method to name or configure individual threads. The
    /// default forwards the body to [`Self::start`]. The returned handle is
    /// owned by Convee and must run the body exactly once.
    ///
    /// # Errors
    ///
    /// Return the launch error when the thread could not start.
    fn start_slot(
        &self,
        _slot: &WorkerSlot,
        run: Box<dyn FnOnce() + Send>,
    ) -> std::io::Result<std::thread::JoinHandle<()>> {
        self.start(run)
    }
}

/// Launch native workers with standard library threads.
///
/// The default implementation creates a named thread per requested slot. Provide a custom
/// `ThreadFactory` to control stack size or thread naming.
pub struct StandardThreads;
impl ThreadFactory for StandardThreads {
    fn start(&self, run: Box<dyn FnOnce() + Send>) -> std::io::Result<std::thread::JoinHandle<()>> {
        std::thread::Builder::new()
            .name("convee-worker".into())
            .spawn(run)
    }
}

/// Marks jobs that must execute on a dedicated native thread.
///
/// Native groups send owned, typed payloads across a thread boundary. Each remote execution
/// creates a fresh run context.
#[derive(Clone, Copy)]
pub struct Native;

/// Schedule jobs on one worker group or a tuple of independent groups.
///
/// The builder supplies typed handles to split. Each occurrence runs on
/// one available thread. Join receives the original result order. Threads
/// are scoped to the call unless the finished step is made persistent.
///
/// # Errors
///
/// A batch that exceeds capacity is rejected before dispatch. Worker
/// failures are collected in [`crate::BatchError`] or passed to join in
/// collect mode. Startup failure, panic and timeout never replay a job.
pub fn parallel<G: Groups<Native>>(groups: G) -> Builder<G, Native> {
    Builder::new(groups, Engine::Parallel)
}

mod threads;
mod worker;
pub use worker::{
    Worker, WorkerError, worker, worker_in, worker_with, worker_with_signal, worker_with_slot,
};

/// Explicit owner of a reusable set of worker threads. Dropping the owner
/// rejects new work even if another object still holds a step.
///
/// Use `step()` to obtain a callable view, `ready()` to warm it and `close()` to drain it.
/// The supplied policy determines whether another call can create a fresh generation.
#[must_use = "keep the worker owner alive while calling its step"]
pub struct Persistent<D: Unit> {
    unit: Step<D>,
    pool: Arc<Pool<Generation>>,
}

impl<G: Groups<Native>, M: Resolution<B>, I: Data, B: Shape, O: Data>
    Step<Operation<G, Native, M, I, B, O>>
{
    /// Promote the split and join to a persistent owner. Attach outer plugins
    /// to its step to include them in the draining boundary.
    ///
    /// The supplied policy controls automatic idle retirement and whether a successful
    /// close permits a new generation. No threads start until the first call or warmup.
    pub fn persistent(mut self, policy: Policy) -> Persistent<Operation<G, Native, M, I, B, O>> {
        self.definition.persistent(policy);
        let pool = self.definition.pool.clone();
        Persistent {
            unit: Step::new(self.definition),
            pool,
        }
    }
}

impl<D: Unit> Persistent<D> {
    /// Clone the ordinary async step. Admission still belongs to this owner.
    ///
    /// The returned step can be independently decorated or embedded into a pipeline.
    /// Dropping the owner prevents new admissions through all such views.
    pub fn step(&self) -> Step<D> {
        self.unit.clone()
    }

    /// Inspect the current generation and number of active lifecycles.
    ///
    /// Returns a snapshot. The active count covers complete invocations and warmups,
    /// including finalization. It is independent of the number of running jobs.
    pub fn status(&self) -> Status {
        self.pool.status()
    }

    /// Warm every configured worker using the current executor.
    ///
    /// This starts the configured slots without submitting jobs. Repeated warmup reuses
    /// healthy slots.
    ///
    /// # Errors
    ///
    /// Missing runtime services, invalid limits, closure, startup failures and cleanup
    /// failures are returned as `BatchError`. Healthy groups can remain ready after another
    /// group fails.
    pub async fn ready(&self) -> Result<(), BatchError> {
        self.ready_with(&Context::new(())).await
    }

    /// Warm all workers on the adapter selected by the supplied context.
    ///
    /// The context supplies runtime services and a possible batch timeout override. The
    /// warmup never calls split or join.
    ///
    /// # Errors
    ///
    /// Configuration is checked before any group starts. A later thread or initializer
    /// failure returns a `BatchError` and can disable its group.
    pub async fn ready_with<S: State>(&self, ctx: &Context<S>) -> Result<(), BatchError> {
        let rt = ctx
            .runtime()
            .map_err(|_| BatchError::new("RT_EXECUTOR", "warmup requires an executor"))?;
        let ticket = self
            .pool
            .enter(Some(rt.clone()))
            .map_err(BatchError::worker_admission)?;
        let generation = ticket.resource();
        let result = async {
            generation.validate(ctx.timeout)?;
            let calls = generation
                .groups
                .iter()
                .filter_map(|g| g.control.as_ref())
                .map(|c| c.ready(rt.clone()));
            futures::future::join_all(calls).await.into_iter().collect()
        }
        .await;
        ticket
            .finish()
            .map_err(|e| BatchError::new("WRK_CLEANUP", format!("{e:?}")))?;
        result
    }

    /// Drain admitted invocations. Reuse requires an explicit reopen policy.
    ///
    /// Closing also rejects a split that has not yet reserved its job tickets. Already
    /// reserved batches drain through their queued jobs, join and finalizers. A successful
    /// close leaves the owner closed or dormant under the configured policy.
    ///
    /// # Errors
    ///
    /// A failed resource release makes the owner terminal and returns
    /// `OwnerError::Cleanup`.
    pub async fn close(&self) -> Result<(), OwnerError> {
        self.pool.close(false).await
    }

    /// Permanently drain and close this owner, including retained steps.
    ///
    /// The owner stops accepting work even under a reopening policy. Active invocations may
    /// finish before their threads are joined.
    ///
    /// # Errors
    ///
    /// Returns a cleanup error if worker resources cannot be released safely.
    pub async fn dispose(&self) -> Result<(), OwnerError> {
        self.pool.close(true).await
    }

    /// Request cancellation on every worker and drain all calls. Native Rust
    /// threads must observe cancellation cooperatively.
    ///
    /// The request is permanent. A thread blocked in application code can delay this future
    /// indefinitely.
    ///
    /// # Errors
    ///
    /// A failure while releasing the generation is reported as an `OwnerError`.
    pub async fn terminate(&self) -> Result<(), OwnerError> {
        self.pool.terminate(|g| {
            for ctl in g.groups.iter().filter_map(|g| g.control.as_ref()) {
                ctl.terminate()
            }
        });
        self.dispose().await
    }
}

impl<D: Unit> Drop for Persistent<D> {
    fn drop(&mut self) {
        self.pool.dispose()
    }
}
