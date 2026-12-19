#![doc = include_str!("README.md")]

use crate::core::{BatchFailure, resolve_batch, stop_and_drain};
use crate::ownership::{OwnerError, Pool, Resource};
use crate::step::Payload;
use crate::{Cancellation, Context, Data, Plan, Process, State, Step, Unit, context::unique};
use futures::{
    FutureExt,
    future::{self, BoxFuture, Either},
};
use std::{any::Any, marker::PhantomData, sync::Arc, time::Duration};

macro_rules! arities {
    ($apply:ident) => {
        $apply!((A, a, 0));
        $apply!((A, a, 0), (B, b, 1));
        $apply!((A, a, 0), (B, b, 1), (C, c, 2));
        $apply!((A, a, 0), (B, b, 1), (C, c, 2), (D, d, 3));
        $apply!((A, a, 0), (B, b, 1), (C, c, 2), (D, d, 3), (E, e, 4));
        $apply!(
            (A, a, 0),
            (B, b, 1),
            (C, c, 2),
            (D, d, 3),
            (E, e, 4),
            (F, f, 5)
        );
        $apply!(
            (A, a, 0),
            (B, b, 1),
            (C, c, 2),
            (D, d, 3),
            (E, e, 4),
            (F, f, 5),
            (G, g, 6)
        );
        $apply!(
            (A, a, 0),
            (B, b, 1),
            (C, c, 2),
            (D, d, 3),
            (E, e, 4),
            (F, f, 5),
            (G, g, 6),
            (H, h, 7)
        );
    };
}
pub(crate) use arities;
mod error;
mod job;
mod scheduler;
pub use error::{BatchError, Failure, Rejection, Settled};
use job::{Dispatch, Leaf, Run, Validation};
pub use job::{Handle, Job, Shape};
pub(crate) use job::{Launch, Target};
use scheduler::{Limits, Scheduler};

#[cfg(feature = "parallel")]
pub(crate) trait Control: Resource {
    fn ready(&self, rt: Arc<dyn crate::Runtime>) -> BoxFuture<'static, Result<(), BatchError>>;
    fn terminate(&self);
}

// Preserve every failure when shutting down a group or a whole generation.
// Keep the public OwnerError::Cleanup representation shared with WASM.
#[cfg(feature = "parallel")]
pub(crate) fn cleanup_result(errors: Vec<OwnerError>) -> Result<(), OwnerError> {
    if errors.is_empty() {
        return Ok(());
    }
    let message = errors
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("; ");
    Err(OwnerError::Cleanup(message.into()))
}

#[doc(hidden)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Engine {
    Concurrent,
    #[cfg(feature = "parallel")]
    Parallel,
}
impl Engine {
    fn default_slots(self) -> usize {
        if self == Engine::Concurrent {
            8
        } else {
            usize::MAX
        }
    }

    pub(crate) fn code(self, local: &'static str, remote: &'static str) -> &'static str {
        if self == Engine::Concurrent {
            local
        } else {
            remote
        }
    }
}

#[derive(Clone)]
pub(crate) struct GroupSpec {
    #[cfg(feature = "parallel")]
    pub control: Option<Arc<dyn Control>>,
    pub name: Arc<str>,
    pub limit: usize,
    pub target: Arc<dyn Any + Send + Sync>,
    pub available: Arc<dyn Fn() -> bool + Send + Sync>,
}

#[doc(hidden)]
pub struct Registry {
    pub(crate) groups: Vec<GroupSpec>,
}

#[doc(hidden)]
pub struct Split {
    id: u64,
    next: usize,
    signal: Cancellation,
}

impl Split {
    pub(crate) fn handle<T: Target>(&mut self) -> Handle<T> {
        let group = self.next;
        self.next += 1;
        Handle {
            group,
            split: self.id,
            signal: self.signal.clone(),
            marker: PhantomData,
        }
    }
}

// Only the built-in registry and its tuple combinations can construct handles.
// This keeps the handle layout and native generation factory trusted.
pub(crate) mod sealed {
    pub trait Registry<K> {}
}

#[doc(hidden)]
pub trait Groups<K>: Data + sealed::Registry<K> {
    type Handles: Send + 'static;
    fn register(&self, reg: &mut Registry);
    fn handles(&self, scope: &mut Split) -> Self::Handles;
}

macro_rules! groups {
    ($(($ty:ident, $name:ident, $index:tt)),+) => {
        impl<K, $($ty: Groups<K>),+> sealed::Registry<K> for ($($ty,)+) {}

        impl<K, $($ty: Groups<K>),+> Groups<K> for ($($ty,)+) {
            type Handles = ($($ty::Handles,)+);

            fn register(&self, reg: &mut Registry) {
                $(self.$index.register(reg);)+
            }

            fn handles(&self, scope: &mut Split) -> Self::Handles {
                ($(self.$index.handles(scope),)+)
            }
        }
    };
}
arities!(groups);

/// Await all admitted jobs and aggregate failures in split order.
///
/// This is the default resolution policy. Join receives the success values only when every
/// job succeeds. Otherwise the step returns a `BatchError`.
#[derive(Clone, Copy)]
pub struct All;

/// Pass individual settled outcomes to join.
///
/// Join receives a `Settled` value at each position. Admission failures, cancellation and
/// deadlines still fail the whole batch.
#[derive(Clone, Copy)]
pub struct Collect;

#[doc(hidden)]
pub trait Resolution<B: Shape>: Data {
    type Joined: Send + 'static;
    fn resolve(engine: Engine, r: B::Collected) -> Result<Self::Joined, BatchError>;
}
impl<B: Shape> Resolution<B> for All {
    type Joined = B::Values;
    fn resolve(engine: Engine, r: B::Collected) -> Result<Self::Joined, BatchError> {
        let mut failures = vec![];
        B::values(r, &mut failures).ok_or_else(|| BatchError::batch(engine, failures))
    }
}
impl<B: Shape> Resolution<B> for Collect {
    type Joined = B::Collected;
    fn resolve(_: Engine, r: B::Collected) -> Result<Self::Joined, BatchError> {
        Ok(r)
    }
}

/// Determines which invocations share admission and execution slots.
///
/// An invocation budget resets for every call. A shared budget coordinates overlapping
/// invocations of the same definition, including its clones.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CapacityScope {
    /// Independent budgets per call.
    #[default]
    Invocation,
    /// All calls using the same definition and its clones share budgets.
    Shared,
}

#[derive(Clone)]
pub(crate) struct Config {
    engine: Engine,
    pub(crate) global: usize,
    pub(crate) capacity: CapacityScope,
    pending: usize,
    timeout: Option<Duration>,
    supervised: bool,
    name: Arc<str>,
    identity: u64,
}

/// Typed batch configuration. Call split, then join, to obtain an ordinary step.
///
/// Choose execution limits and an error policy before supplying the split. Configuring the
/// builder runs no tasks and allocates no worker threads.
#[must_use = "define a split and join to build a runnable step"]
pub struct Builder<G, K, M = All> {
    pub(crate) groups: G,
    pub(crate) config: Config,
    marker: PhantomData<fn() -> (K, M)>,
}

type Splitter<H, I, B> =
    Arc<dyn Fn(H, Payload<I>) -> BoxFuture<'static, Result<B, BatchError>> + Send + Sync>;
type Joiner<J, O> = Arc<dyn Fn(J) -> BoxFuture<'static, Result<O, BatchError>> + Send + Sync>;

/// The split is typed. Join can now infer the exact shape and error mode of its input.
///
/// The builder owns the split callback. Finish with `join_values`, `join`, `try_join`
/// or `join_async`. Each returns a callable asynchronous step.
#[must_use = "finish the split with join_values(), join(), try_join() or join_async()"]
pub struct Partition<G: Groups<K>, K, M, I, B> {
    builder: Builder<G, K, M>,
    split: Splitter<G::Handles, I, B>,
    shared: bool,
}

impl<G: Groups<K>, K, M> Builder<G, K, M> {
    pub(crate) fn new(groups: G, engine: Engine) -> Self {
        let identity = unique();
        let prefix = engine.code("concurrent", "parallel");
        Self {
            groups,
            config: Config {
                name: format!("{prefix}-{identity}").into(),
                identity,
                engine,
                global: engine.default_slots(),
                capacity: CapacityScope::Invocation,
                pending: 1024,
                timeout: None,
                supervised: true,
            },
            marker: PhantomData,
        }
    }
    /// Give the outer step a stable name.
    ///
    /// This name identifies the full invocation in diagnostics and run history. Each task
    /// or worker group retains its own name.
    pub fn named(mut self, name: impl Into<Arc<str>>) -> Self {
        self.config.name = name.into();
        self
    }
    /// Limit the total running and queued job count. Defaults to 1024.
    ///
    /// Each descriptor occurrence consumes one place until its job cleanup completes. A
    /// batch that cannot fit fails atomically with `CNC_CAPACITY` or `WRK_CAPACITY`. A zero
    /// limit is a configuration error.
    pub fn max_pending(mut self, count: usize) -> Self {
        self.config.pending = count;
        self
    }
    /// Override the default whole-batch deadline. Running work is drained cooperatively.
    ///
    /// A positive duration covers split, queue wait, execution and join. The caller can
    /// override it with `Context::with_timeout`. Zero is invalid. The timer starts after
    /// outer input handlers and requires a configured runtime.
    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.config.timeout = Some(timeout);
        self
    }
    /// Request or disable automatic supervision. Dropping an unsupervised future
    /// can interrupt asynchronous cleanup. Prefer the default for resource owners.
    ///
    /// With the default `true`, the outermost supervising step owns a draining task.
    /// Disabling supervision removes this request for the batch. Enclosing supervised
    /// pipelines still drain their children.
    pub fn supervision(mut self, enabled: bool) -> Self {
        self.config.supervised = enabled;
        self
    }
    /// Give join every typed outcome, including task failures.
    ///
    /// The returned builder changes the joined leaf type to `Settled<T, E>`. Successful and
    /// rejected jobs keep their split positions. Batch admission and coordination failures
    /// still skip join.
    pub fn collect(self) -> Builder<G, K, Collect> {
        Builder {
            groups: self.groups,
            config: self.config,
            marker: PhantomData,
        }
    }
    /// Send one input to several tasks or workers without cloning its contents.
    ///
    /// The callback receives typed handles and a reference to one shared value.
    /// Pass it to each handle's [`Handle::job_shared`]. The resulting step still
    /// accepts `I`. Splitting runs once before admission, with the same validation,
    /// join and error behavior as [`Self::split`].
    pub fn split_shared<I: Data, B: Shape>(
        self,
        f: impl Fn(G::Handles, &Arc<I>) -> B + State,
    ) -> Partition<G, K, M, I, B> {
        Partition {
            builder: self,
            shared: true,
            split: Arc::new(move |h, i| future::ready(Ok(f(h, &i.share()))).boxed()),
        }
    }

    /// Describe the complete, inert job tree for one input.
    ///
    /// The callback receives typed group handles and the effective input. Return a job or a
    /// nested combination of jobs, arrays, vectors and tuples. No job runs until the entire
    /// shape passes validation and admission.
    pub fn split<I: Data, B: Shape>(
        self,
        f: impl Fn(G::Handles, I) -> B + State,
    ) -> Partition<G, K, M, I, B> {
        self.try_split(move |h, i| Ok(f(h, i)))
    }
    /// Return a configuration or application failure instead of submitting partial work.
    ///
    /// The callback takes typed handles and the invocation input. Return `Ok(tree)` to
    /// proceed or `Err(BatchError)` to skip all jobs and join. Existing outer cleanup still
    /// runs.
    pub fn try_split<I: Data, B: Shape>(
        self,
        f: impl Fn(G::Handles, I) -> Result<B, BatchError> + State,
    ) -> Partition<G, K, M, I, B> {
        self.split_async(move |h, i| future::ready(f(h, i)))
    }
    /// Await the split function before admitting any jobs.
    ///
    /// The callback receives group handles and the owned input. Its future resolves to a
    /// job tree or `BatchError`. Cancellation drains an in-progress split, and a rejected
    /// split keeps its own error.
    pub fn split_async<I: Data, B: Shape, F>(
        self,
        f: impl Fn(G::Handles, I) -> F + State,
    ) -> Partition<G, K, M, I, B>
    where
        F: Future<Output = Result<B, BatchError>> + Send + 'static,
    {
        Partition {
            builder: self,
            shared: false,
            split: Arc::new(move |h, i| f(h, i.take()).boxed()),
        }
    }
}

pub(crate) struct Generation {
    pub(crate) groups: Arc<[GroupSpec]>,
    scheduler: Arc<Scheduler>,
    timeout: Option<Duration>,
}

impl Resource for Generation {
    #[cfg(feature = "parallel")]
    fn needs_drain(&self) -> bool {
        self.groups
            .iter()
            .filter_map(|g| g.control.as_ref())
            .any(|c| c.needs_drain())
    }

    fn release(&self) -> Result<(), OwnerError> {
        #[cfg(feature = "parallel")]
        {
            let mut failures = Vec::new();
            for group in &*self.groups {
                if let Some(control) = &group.control
                    && let Err(error) = control.release()
                {
                    failures.push(OwnerError::Cleanup(
                        format!("{}: {error}", group.name).into(),
                    ));
                }
            }
            cleanup_result(failures)?;
        }
        Ok(())
    }
}
impl Generation {
    fn register<K, G: Groups<K>>(groups: &G) -> Arc<[GroupSpec]> {
        let mut registry = Registry { groups: vec![] };
        groups.register(&mut registry);
        registry.groups.into()
    }

    fn new(groups: Arc<[GroupSpec]>, c: &Config) -> Self {
        let limits = Limits {
            global: c.global,
            pending: c.pending,
            engine: c.engine,
            groups: groups.clone(),
        };
        Self {
            groups,
            scheduler: Arc::new(Scheduler::new(limits)),
            timeout: c.timeout,
        }
    }

    pub(crate) fn validate(
        &self,
        timeout: Option<Duration>,
    ) -> Result<Option<Duration>, BatchError> {
        let limits = &self.scheduler.limits;
        let timeout = timeout.or(self.timeout);
        if !crate::core::valid_limits(
            limits.global,
            limits.pending,
            self.groups.iter().all(|g| g.limit > 0),
            timeout.map(|d| d.as_nanos()),
        ) {
            return Err(BatchError::new(
                limits.engine.code("CNC_CONFIG", "WRK_CONFIG"),
                "invalid group configuration, limit or deadline",
            ));
        }
        Ok(timeout)
    }
}

/// A split-and-join definition. Its direct return type is always asynchronous.
///
/// One invocation consumes one input, runs a validated job tree and returns one joined
/// output. The caller can attach plugins around this entire operation.
pub struct Operation<G: Groups<K>, K, M: Resolution<B>, I, B: Shape, O> {
    definition: Arc<Definition<G, K, M, I, B, O>>,
    pub(crate) pool: Arc<Pool<Generation>>,
}

struct Definition<G: Groups<K>, K, M: Resolution<B>, I, B: Shape, O> {
    partition: Partition<G, K, M, I, B>,
    join: Joiner<M::Joined, O>,
}

impl<G: Groups<K>, K: 'static, M: Resolution<B>, I: Data, B: Shape> Partition<G, K, M, I, B> {
    /// Return the ordered results without an extra transformation.
    ///
    /// Equivalent to `.join(std::convert::identity)`. In the default mode, failures
    /// reject the batch. With `.collect()`, each leaf is a [`Settled`] result. The
    /// complete shape must be a valid step output.
    pub fn join_values(self) -> Step<Operation<G, K, M, I, B, M::Joined>>
    where
        M::Joined: Data,
    {
        self.join(std::convert::identity)
    }

    /// Assemble successful results in the original nested shape.
    ///
    /// The callback consumes the resolved shape and returns the step output. In the default
    /// mode a job error skips this callback. With `collect()`, the callback receives each
    /// outcome and chooses how to combine them.
    pub fn join<O: Data>(
        self,
        f: impl Fn(M::Joined) -> O + State,
    ) -> Step<Operation<G, K, M, I, B, O>> {
        self.try_join(move |v| Ok(f(v)))
    }
    /// Assemble results or report a failure to the outer error hooks.
    ///
    /// The callback consumes ordered results and returns `Result<O, BatchError>`. A
    /// rejected join enters the batch's outer recovery phase. Completed jobs are never
    /// retried.
    pub fn try_join<O: Data>(
        self,
        f: impl Fn(M::Joined) -> Result<O, BatchError> + State,
    ) -> Step<Operation<G, K, M, I, B, O>> {
        self.join_async(move |v| future::ready(f(v)))
    }
    /// Await result aggregation once all job finalizers have finished.
    ///
    /// The callback receives the resolved shape and returns a future producing `Result<O,
    /// BatchError>`. A deadline requests cancellation and drains an already-running join. A
    /// rejected join retains its own failure.
    pub fn join_async<O: Data, F>(
        self,
        f: impl Fn(M::Joined) -> F + State,
    ) -> Step<Operation<G, K, M, I, B, O>>
    where
        F: Future<Output = Result<O, BatchError>> + Send + 'static,
    {
        let c = &self.builder.config;
        let policy = (c.capacity == CapacityScope::Shared).then(crate::ownership::Policy::default);
        let config = c.clone();
        // Freeze local definitions here. User-defined Clone and id methods
        // never execute under the pool's lifecycle mutex. Native worker
        // groups allocate fresh slots in each generation.
        let groups = self.builder.groups.clone();
        let local = (c.engine == Engine::Concurrent).then(|| Generation::register(&groups));
        let pool = Pool::new(
            move || {
                Generation::new(
                    local
                        .clone()
                        .unwrap_or_else(|| Generation::register(&groups)),
                    &config,
                )
            },
            usize::MAX,
            policy,
        );
        Step::new(Operation {
            definition: Arc::new(Definition {
                partition: self,
                join: Arc::new(move |v| f(v).boxed()),
            }),
            pool,
        })
    }
}

impl<G: Groups<K>, K, M: Resolution<B>, I: Data, B: Shape, O: Data> Clone
    for Operation<G, K, M, I, B, O>
{
    fn clone(&self) -> Self {
        Self {
            definition: self.definition.clone(),
            pool: self.pool.clone(),
        }
    }
}
impl<G: Groups<K>, K: 'static, M: Resolution<B>, I: Data, B: Shape, O: Data> Unit
    for Operation<G, K, M, I, B, O>
{
    type Input = I;
    type Output = O;
    type BodyError = BatchError;
    type Gates = ::std::convert::Infallible;
    type Error = BatchError;
    type Mode = crate::Async;
    fn id(&self) -> Arc<str> {
        self.definition.partition.builder.config.name.clone()
    }
    fn supervises(&self) -> bool {
        self.definition.partition.builder.config.supervised
    }
    fn identity(&self) -> String {
        self.definition
            .partition
            .builder
            .config
            .identity
            .to_string()
    }
}

impl<G: Groups<K>, K: 'static, M: Resolution<B>, I: Data, B: Shape, O: Data> crate::step::Base
    for Operation<G, K, M, I, B, O>
{
}
impl<G: Groups<K>, K: 'static, M: Resolution<B>, I: Data, B: Shape, O: Data, S: State> Process<S>
    for Operation<G, K, M, I, B, O>
where
    B: Run<S>,
{
    fn plan(&self) -> Plan<I, O, BatchError, S> {
        let def = self.definition.clone();
        let owner = self.pool.clone();
        let mut p = Plan::leased(
            self.id(),
            self.pool.clone(),
            self.definition.partition.shared,
            move |input, ctx, permit| async move {
                let generation = permit.map_err(BatchError::worker_admission)?;
                def.invoke(input, ctx, generation, &owner).await
            },
        );
        // Split receives typed handles, join receives results and each job
        // enters its own frame. Only outer hooks can observe this frame.
        p.access = crate::core::Access::History;
        p.supervised = self.supervises();
        p
    }
}

impl<G: Groups<K>, K: 'static, M: Resolution<B>, I: Data, B: Shape, O: Data>
    Definition<G, K, M, I, B, O>
{
    async fn invoke<S: State>(
        self: Arc<Self>,
        input: Payload<I>,
        mut ctx: Context<S>,
        generation: Arc<Generation>,
        owner: &Pool<Generation>,
    ) -> Result<O, BatchError>
    where
        B: Run<S>,
    {
        let c = &self.partition.builder.config;
        let timeout = generation.validate(ctx.timeout.take())?;
        let parent = ctx.cancel.clone();
        let signal = parent.child();
        ctx.cancel = signal.clone();
        let aborted = || BatchError::new(c.engine.code("CNC_ABORTED", "WRK_ABORTED"), "cancelled");
        if parent.check().is_err() {
            return Err(aborted());
        }
        let timer = if let Some(duration) = timeout {
            ctx.runtime()
                .and_then(|rt| crate::runtime::timer(&rt, duration))
                .map_err(|_| {
                    BatchError::new("RT_EXECUTOR", "a deadline requires a timer adapter")
                })?
        } else {
            future::pending().boxed()
        };
        let work = self.process(input, ctx, generation, owner).boxed();
        match future::select(future::select(parent.cancelled(), timer), work).await {
            Either::Left((why, work)) => {
                let reason = match why {
                    Either::Left(_) => aborted(),
                    Either::Right((Ok(()), _)) => BatchError::new(
                        c.engine.code("CNC_TIMEOUT", "WRK_TIMEOUT"),
                        "deadline expired",
                    ),
                    Either::Right((Err(_), _)) => {
                        BatchError::new("RT_EXECUTOR", "the deadline timer failed")
                    }
                };
                stop_and_drain(|| signal.cancel(), work, reason).await
            }
            Either::Right((result, _)) => {
                resolve_batch(result, signal.check().err().map(|_| aborted()))
            }
        }
    }

    async fn process<S: State>(
        &self,
        input: Payload<I>,
        ctx: Context<S>,
        generation: Arc<Generation>,
        owner: &Pool<Generation>,
    ) -> Result<O, BatchFailure<BatchError>>
    where
        B: Run<S>,
    {
        let id = unique();
        let builder = &self.partition.builder;
        let c = &builder.config;
        let mut scope = Split {
            id,
            next: 0,
            signal: ctx.cancel.clone(),
        };
        let handles = builder.groups.handles(&mut scope);
        let jobs = (self.partition.split)(handles, input)
            .await
            .map_err(BatchFailure::Callback)?;
        let check = || {
            ctx.check_cancelled().map_err(|_| {
                BatchError::new(c.engine.code("CNC_ABORTED", "WRK_ABORTED"), "cancelled")
            })
        };
        check()?;
        let mut valid = Validation {
            split: id,
            engine: c.engine,
            path: vec![],
            leaves: vec![],
            limit: c.pending,
        };
        jobs.validate(&mut valid)?;
        let tickets = generation.scheduler.admit(valid.leaves, owner)?;
        let mut dispatch = Dispatch {
            ctx: ctx.clone(),
            groups: generation.groups.clone(),
            tickets,
        };
        let r = jobs.dispatch(&mut dispatch).await;
        check()?;
        (self.join)(M::resolve(c.engine, r)?)
            .await
            .map_err(BatchFailure::Callback)
    }
}

#[cfg(feature = "parallel")]
impl<G, K, M, I, B, O> Operation<G, K, M, I, B, O>
where
    G: Groups<K>,
    K: 'static,
    M: Resolution<B>,
    I: Data,
    B: Shape,
    O: Data,
{
    pub(crate) fn persistent(&mut self, policy: crate::ownership::Policy) {
        let builder = &self.definition.partition.builder;
        let config = builder.config.clone();
        let groups = builder.groups.clone();
        self.pool = Pool::new(
            move || Generation::new(Generation::register(&groups), &config),
            usize::MAX,
            Some(policy),
        );
    }
}
