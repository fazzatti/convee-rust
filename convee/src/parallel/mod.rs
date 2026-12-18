#![doc = include_str!("README.md")]

use crate::{
    Context, Data, Runtime, State, Step, Unit,
    batch::{BatchError, Builder, Engine, Generation, Groups, Operation, Resolution, Shape},
    ownership::{OwnerError, Policy, Pool, Resource, Status},
};
use futures::future::BoxFuture;
use std::sync::Arc;

/// Custom thread construction for native workers. Implementations must return
/// a join handle that runs the supplied body exactly once on another thread.
pub trait ThreadFactory: State {
    /// Start the given worker loop or report why no thread was created.
    fn start(&self, run: Box<dyn FnOnce() + Send>) -> std::io::Result<std::thread::JoinHandle<()>>;
}

/// Launch native workers with standard library threads.
pub struct StandardThreads;
impl ThreadFactory for StandardThreads {
    fn start(&self, run: Box<dyn FnOnce() + Send>) -> std::io::Result<std::thread::JoinHandle<()>> {
        std::thread::Builder::new()
            .name("convee-worker".into())
            .spawn(run)
    }
}

/// Marks jobs that must execute on a dedicated native thread.
#[derive(Clone, Copy)]
pub struct Native;

pub(crate) trait Control: Resource {
    fn ready(&self, rt: Arc<dyn Runtime>) -> BoxFuture<'static, Result<(), BatchError>>;
    fn terminate(&self);
}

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
pub use worker::{Worker, WorkerError, worker, worker_in, worker_with};

/// Explicit owner of a reusable set of worker threads. Dropping the owner
/// rejects new work even if another object still holds a step.
pub struct Persistent<D: Unit> {
    unit: Step<D>,
    pool: Arc<Pool<Generation>>,
}

impl<G: Groups<Native>, M: Resolution<B>, I: Data, B: Shape, O: Data>
    Step<Operation<G, Native, M, I, B, O>>
{
    /// Promote the split and join to a persistent owner. Attach outer plugins
    /// to its step to include them in the draining boundary.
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
    pub fn step(&self) -> Step<D> {
        self.unit.clone()
    }

    /// Inspect the current generation and number of active lifecycles.
    pub fn status(&self) -> Status {
        self.pool.status()
    }

    /// Warm every configured worker using the current executor.
    pub async fn ready(&self) -> Result<(), BatchError> {
        self.ready_with(&Context::new(())).await
    }

    /// Warm all workers on the adapter selected by the supplied context.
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
    pub async fn close(&self) -> Result<(), OwnerError> {
        self.pool.close(false).await
    }

    /// Permanently drain and close this owner, including retained steps.
    pub async fn dispose(&self) -> Result<(), OwnerError> {
        self.pool.close(true).await
    }

    /// Request cancellation on every worker and drain all calls. Native Rust
    /// threads must observe cancellation cooperatively.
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
