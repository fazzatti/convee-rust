#![doc = include_str!("README.md")]
use crate::{
    Capture, Context, Outcome, Process, State, Step, Unit,
    batch::{
        Builder, CapacityScope, Engine, GroupSpec, Groups, Handle, Launch, Registry, Split, Target,
    },
};
use futures::future::BoxFuture;
use std::sync::Arc;

/// Marks groups that run in the current process.
#[derive(Clone, Copy)]
pub struct Local;

/// Set optional per-task capacity and identity. A bare step is also a task.
#[derive(Clone)]
pub struct Task<D: Unit> {
    step: Step<D>,
    limit: usize,
    name: Option<Arc<str>>,
}

/// Configure a function wrapped by step, an async step or a pipeline.
pub fn task<D: Unit>(step: Step<D>) -> Task<D> {
    Task {
        step,
        limit: usize::MAX,
        name: None,
    }
}
impl<D: Unit> Task<D> {
    /// Limit how many occurrences of this group can run simultaneously.
    pub fn concurrency(mut self, limit: usize) -> Self {
        self.limit = limit;
        self
    }
    /// Override the group name reported on failures.
    pub fn named(mut self, name: impl Into<Arc<str>>) -> Self {
        self.name = Some(name.into());
        self
    }
}

impl<D: Unit> Target for Task<D> {
    type Input = D::Input;
    type Output = D::Output;
    type Error = D::Error;
    type Seed = ();
}

impl<D: Process<S>, S: State> Launch<S> for Task<D> {
    fn launch(
        &self,
        ctx: Context<S>,
        input: Self::Input,
        _: (),
        _: Capture,
    ) -> BoxFuture<'static, Outcome<Self::Output, Self::Error>> {
        self.step.definition.plan().execute_child(ctx, input)
    }
}
impl<D: Unit> Groups<Local> for Task<D> {
    type Handles = Handle<Self>;
    fn register(&self, reg: &mut Registry) {
        reg.groups.push(GroupSpec {
            #[cfg(feature = "parallel")]
            control: None,
            name: self.name.clone().unwrap_or_else(|| self.step.id()),
            limit: self.limit,
            target: Arc::new(self.clone()),
            available: Arc::new(|| true),
        });
    }
    fn handles(&self, scope: &mut Split) -> Self::Handles {
        scope.handle()
    }
}
impl<D: Unit> Groups<Local> for Step<D> {
    type Handles = Handle<Task<D>>;
    fn register(&self, reg: &mut Registry) {
        task(self.clone()).register(reg)
    }
    fn handles(&self, scope: &mut Split) -> Self::Handles {
        scope.handle()
    }
}

/// Create a bounded, supervised split-and-join operation.
///
/// Supply a step, a [`task`] configuration, or a tuple of groups. The builder
/// passes typed handles to the split function. Join receives results in
/// the shape and order returned by split, regardless of completion order.
/// The resulting step runs on the caller's executor with shared run state.
///
/// # Errors
///
/// Invalid settings and capacity violations reject the batch before any
/// job starts. By default, job failures are aggregated into a
/// [`crate::BatchError`] after draining. Choose `.collect()` to handle each
/// job result in join. Supervision requires a runtime adapter.
pub fn concurrent<G: Groups<Local>>(groups: G) -> Builder<G, Local> {
    Builder::new(groups, Engine::Concurrent)
}
impl<G, M> Builder<G, Local, M> {
    /// Maximum simultaneous jobs across all groups. Defaults to eight.
    pub fn concurrency(mut self, count: usize) -> Self {
        self.config.global = count;
        self
    }
    /// Share one budget across all calls, or keep invocation-local budgets.
    pub fn capacity_scope(mut self, scope: CapacityScope) -> Self {
        self.config.capacity = scope;
        self
    }
}

impl<D: Unit> crate::batch::sealed::Registry<Local> for Step<D> {}
impl<D: Unit> crate::batch::sealed::Registry<Local> for Task<D> {}
