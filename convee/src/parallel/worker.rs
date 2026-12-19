use super::{Native, WorkerSlot, threads::Threads};
use crate::{
    Async, Cancellation, Capture, Context, ConveeError, Data, Domain, Outcome, Plan, Process,
    State, Step, Unit,
    batch::{GroupSpec, Groups, Handle, Job, Launch, Registry, Split, Target},
    plugin::{Attach, Decorated},
    step::Payload,
};
use futures::future::BoxFuture;
use std::{marker::PhantomData, sync::Arc, time::Duration};

/// Errors crossing the native thread boundary preserve typed Rust failures.
///
/// A `Task` error preserves its `ConveeError<E>`. Infrastructure failures describe startup,
/// deadlines, crashes or availability. No failure replays the job.
#[derive(Debug)]
pub enum WorkerError<E> {
    /// An ordinary child error. These do not retire worker state.
    Task(Box<ConveeError<E>>),
    /// Failure creating the worker or its local resources.
    Startup(Arc<str>),
    /// Worker setup exceeded its deadline.
    StartupTimeout,
    /// The remote operation exceeded its execution deadline and was drained.
    Timeout,
    /// A panic or lost thread makes reuse unsafe.
    Crash,
    /// Permanent closure, a failed initial startup or exhausted restart allowance.
    Unavailable,
    /// No adapter is available for native worker execution.
    Runtime,
}

impl<E: Domain> std::fmt::Display for WorkerError<E> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Task(error) => write!(f, "{} {error}", self.code()),
            Self::Startup(reason) => write!(f, "{} {reason}", self.code()),
            _ => f.write_str(self.code()),
        }
    }
}
impl<E: Domain> std::error::Error for WorkerError<E> {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.task_error().map(|e| e as _)
    }
}

impl<E> WorkerError<E> {
    /// Inspect a remote step failure with its original type and cleanup trace.
    ///
    /// Returns `Some` for a task failure and `None` when the operation failed at the worker
    /// boundary. Borrow the inner error to inspect its cleanup list.
    pub fn task_error(&self) -> Option<&ConveeError<E>> {
        match self {
            Self::Task(error) => Some(error),
            _ => None,
        }
    }
    /// Stable code for handling infrastructure errors.
    ///
    /// The code identifies a category. Match the enum itself to distinguish a startup
    /// timeout from other setup errors.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Task(_) => "WRK_TASK",
            Self::Startup(_) | Self::StartupTimeout => "WRK_STARTUP",
            Self::Timeout => "WRK_TIMEOUT",
            Self::Crash => "WRK_CRASH",
            Self::Unavailable => "WRK_UNAVAILABLE",
            Self::Runtime => "RT_EXECUTOR",
        }
    }
}

#[derive(Clone)]
pub(super) struct Config {
    pub name: Arc<str>,
    pub count: usize,
    pub timeout: Duration,
    pub startup: Duration,
    pub restarts: usize,
    pub threads: Arc<dyn super::ThreadFactory>,
}

impl Config {
    fn validated(mut self) -> Self {
        if self.startup.is_zero()
            || self.timeout.is_zero()
            || self.count > 1024
            || self.name.trim().is_empty()
        {
            self.count = 0
        }
        self
    }
}

/// Local execution loop, constructed on the dedicated thread. A handler
/// may retain non-Send state that never leaves its thread.
pub(super) type Handler<I, O, E, X> =
    Box<dyn FnMut(Payload<I>, Context<X>, Arc<dyn crate::Runtime>) -> Outcome<O, E>>;
type Middleware<I, O, E, X, D> = Arc<dyn Fn(Step<Remote<I, O, E, X>>) -> Step<D> + Send + Sync>;
pub(super) type Factory<I, O, E, X> =
    Arc<dyn Fn(WorkerSlot) -> Result<Handler<I, O, E, X>, Arc<str>> + Send + Sync>;

/// One worker group with a single typed task. Importing or cloning a definition starts no
/// threads.
///
/// A group can maintain several slots for the same operation. Caller hooks wrap individual
/// dispatches and the embedded definition executes on a worker.
pub struct Worker<I: Data, O: Data, E: Domain, X: Data + Default = (), D: Unit = Remote<I, O, E, X>>
{
    config: Config,
    factory: Factory<I, O, E, X>,
    wrap: Middleware<I, O, E, X, D>,
    pool: Option<Arc<Threads<I, O, E, X>>>,
}

impl<I: Data, O: Data, E: Domain, X: Data + Default, D: Unit> Clone for Worker<I, O, E, X, D> {
    fn clone(&self) -> Self {
        Self {
            config: self.config.clone(),
            factory: self.factory.clone(),
            wrap: self.wrap.clone(),
            pool: self.pool.clone(),
        }
    }
}

fn build<I: Data, O: Data, E: Domain, X: Data + Default>(
    factory: Factory<I, O, E, X>,
    name: Arc<str>,
) -> Worker<I, O, E, X> {
    Worker {
        factory,
        config: Config {
            name,
            count: 1,
            timeout: Duration::from_secs(30),
            startup: Duration::from_secs(10),
            restarts: 2,
            threads: Arc::new(super::StandardThreads),
        },
        wrap: Arc::new(std::convert::identity),
        pool: None,
    }
}

/// Run a step or pipeline with a fresh empty context for each job.
///
/// The returned group starts with one slot and the supplied step's ID. Inner plugins run on
/// the worker. On a task failure, caller-side recovery receives `WorkerError::Task` with
/// the original error.
pub fn worker<D: Process<()>>(step: Step<D>) -> Worker<D::Input, D::Output, D::Error> {
    worker_in::<(), D>(step)
}

/// Run a step or pipeline with a typed worker-local context. Use
/// `job.with_context(seed, capture)` to supply individual seeds.
///
/// The seed type `X` determines the context available to the inner callback. Omitting a
/// seed uses `X::default()`. The parent retains its own state and history. An inner failure
/// returns through `WorkerError`.
pub fn worker_in<X: Data + Default, D: Process<X>>(
    step: Step<D>,
) -> Worker<D::Input, D::Output, D::Error, X> {
    let name = step.id();
    build(
        Arc::new(move |_| {
            let body = step.clone();
            Ok(Box::new(move |input, mut ctx: Context<X>, rt| {
                // This dedicated thread drains the job even if its waiter
                // disappears. Keep nested batches on this thread as well.
                ctx.supervised = true;
                let future = crate::step::execution::child(&body.definition, ctx, input);
                let (tx, rx) = std::sync::mpsc::sync_channel(1);
                rt.block_on(Box::pin(async move {
                    let _ = tx.send(future.await);
                }));
                rx.recv().expect("worker adapter did not complete its task")
            }))
        }),
        name,
    )
}

/// Create one stateful function per thread. The factory is shared but its
/// return value stays on the worker. Use a fallible factory to report setup errors.
///
/// The factory runs on each new thread and returns a mutable handler. Its state may be
/// thread-local. The handler receives the input and a fresh context per job. A factory
/// error reports `WRK_STARTUP`. A handler error becomes a typed task failure.
pub fn worker_with<I: Data, O: Data, E: Domain, X: Data + Default, F, H: Domain>(
    init: impl Fn() -> Result<F, H> + State,
) -> Worker<I, O, E, X>
where
    F: FnMut(I, &Context<X>) -> Result<O, E> + 'static,
{
    worker_with_signal(move |_| init())
}

/// Initialize worker-local state with a cooperative cancellation signal.
///
/// This variant of [`worker_with`] passes the initializer a token linked to its
/// group. Check it during expensive setup and release partial resources if
/// cancellation is requested. Each fresh thread receives its own token.
/// The handler still receives a separate fresh context for each job.
///
/// # Errors
///
/// An initializer error fails startup. When the deadline expires, a still
/// running initializer loses its job channel and its group becomes unavailable.
/// Shutdown reports unconfirmed cleanup. Native threads cannot be forcibly killed.
pub fn worker_with_signal<I: Data, O: Data, E: Domain, X: Data + Default, F, H: Domain>(
    init: impl Fn(Cancellation) -> Result<F, H> + State,
) -> Worker<I, O, E, X>
where
    F: FnMut(I, &Context<X>) -> Result<O, E> + 'static,
{
    worker_with_slot(move |slot| init(slot.signal))
}

/// Build one thread-local handler per launch using its [`WorkerSlot`].
///
/// The initializer receives the same launch information as the thread
/// factory. Its returned handler owns any local state until the thread
/// stops. Use the slot index for a stable partition and the ID to distinguish
/// a fresh thread from a replacement. Each job has a separate context.
///
/// # Errors
///
/// A failed initializer reports a startup failure. A failed job keeps its
/// typed error. Panics retire the thread without replaying the job.
pub fn worker_with_slot<I: Data, O: Data, E: Domain, X: Data + Default, F, H: Domain>(
    init: impl Fn(WorkerSlot) -> Result<F, H> + State,
) -> Worker<I, O, E, X>
where
    F: FnMut(I, &Context<X>) -> Result<O, E> + 'static,
{
    build(
        Arc::new(move |slot| {
            let mut run = init(slot)
                .map_err(|e| Arc::<str>::from(crate::error::bounded(format_args!("{e:?}"))))?;
            Ok(Box::new(move |i, ctx, _| {
                run(i.take(), &ctx).map_err(|e| ConveeError::application(e, ctx.frame))
            }))
        }),
        format!("worker-{}", crate::context::unique()).into(),
    )
}

impl<I: Data, O: Data, E: Domain, X: Data + Default, D: Unit<Input = I, Output = O, Mode = Async>>
    Worker<I, O, E, X, D>
{
    /// Set the number of independent slots available to this group (1 through 1,024).
    ///
    /// The resulting group can execute at most `n` jobs at once. A job runs on just one
    /// slot. Counts outside the range fail validation with `WRK_CONFIG` before thread
    /// creation.
    pub fn count(mut self, n: usize) -> Self {
        self.config.count = n;
        self
    }
    /// Set the group name used in diagnostics and caller hook frames.
    ///
    /// A name identifies the group in collected results. Changing it leaves the embedded
    /// step's identity and plugin configuration untouched.
    pub fn named(mut self, name: impl Into<Arc<str>>) -> Self {
        self.config.name = name.into();
        self
    }
    /// Set the deadline from dispatch through remote cleanup, excluding the queue and
    /// caller hooks.
    ///
    /// The default is 30 seconds. Expiry requests cancellation and drains the worker before
    /// retirement. A zero duration rejects the configuration.
    pub fn timeout(mut self, d: Duration) -> Self {
        self.config.timeout = d;
        self
    }
    /// Set the deadline for an individual thread's initialization.
    ///
    /// The default is 10 seconds. A timeout signals the initializer and closes its
    /// job channel. The owner reports unconfirmed cleanup and prevents replacement.
    /// A zero duration rejects the configuration.
    pub fn startup_timeout(mut self, d: Duration) -> Self {
        self.config.startup = d;
        self
    }
    /// Customize native thread names, stack sizes or launch policy.
    ///
    /// The factory receives the worker loop. It must run it exactly once on a new thread
    /// and return its join handle. A launch failure produces a startup error.
    pub fn thread_factory(mut self, threads: impl super::ThreadFactory) -> Self {
        self.config.threads = Arc::new(threads);
        self
    }

    /// Permit this many replacement starts after a crash or timeout in this generation.
    ///
    /// The default is two additional starts shared by the group. A failed replacement
    /// spends one attempt. Zero disables replacements. The triggering job is never
    /// replayed.
    pub fn max_restarts(mut self, n: usize) -> Self {
        self.config.restarts = n;
        self
    }

    /// Wrap individual jobs in caller-side hooks. The worker's own steps and plugins stay
    /// unchanged.
    ///
    /// The derived group keeps the existing limits. Input runs before dispatch. Output,
    /// recovery and cleanup run on the caller after the reply or dispatch failure. A typed
    /// recovery can change the job's error type.
    pub fn with_plugin<P: Attach<D, Mode = Async>>(
        &self,
        plugin: P,
    ) -> Worker<I, O, E, X, Decorated<D, P>> {
        let wrap = self.wrap.clone();
        Worker {
            factory: self.factory.clone(),
            config: self.config.clone(),
            pool: None,
            wrap: Arc::new(move |raw| wrap(raw).with_plugin(plugin.clone())),
        }
    }
}

#[doc(hidden)]
pub struct Remote<I: Data, O: Data, E: Domain, X: Data + Default> {
    threads: Arc<Threads<I, O, E, X>>,
    seed: X,
    capture: Capture,
    marker: PhantomData<fn(I) -> (O, E)>,
}

impl<I: Data, O: Data, E: Domain, X: Data + Default> Clone for Remote<I, O, E, X> {
    fn clone(&self) -> Self {
        Self {
            threads: self.threads.clone(),
            seed: self.seed.clone(),
            capture: self.capture,
            marker: PhantomData,
        }
    }
}

impl<I: Data, O: Data, E: Domain, X: Data + Default> crate::step::Base for Remote<I, O, E, X> {}
impl<I: Data, O: Data, E: Domain, X: Data + Default> Unit for Remote<I, O, E, X> {
    type Input = I;
    type Output = O;
    type BodyError = WorkerError<E>;
    type Gates = ::std::convert::Infallible;
    type Error = WorkerError<E>;
    type Mode = Async;
    fn id(&self) -> Arc<str> {
        self.threads.step_id()
    }
}
impl<I: Data, O: Data, E: Domain, X: Data + Default, S: State> Process<S> for Remote<I, O, E, X> {
    fn plan(&self) -> Plan<I, O, WorkerError<E>, S> {
        let remote = self.clone();
        let mut plan = Plan::transport(self.id(), true, move |i, c: Context<S>| async move {
            let rt = c.runtime().map_err(|_| WorkerError::Runtime)?;
            let ctx = c
                .fork(remote.seed, remote.capture)
                .with_shared_runtime(rt.clone());
            remote.threads.call(i, ctx, rt).await
        });
        // A worker sees a separate run. The dispatcher only needs the runtime
        // and cancellation signal. Caller-side plugins can still request live data.
        plan.access = crate::core::Access::History;
        plan
    }
}

impl<I: Data, O: Data, E: Domain, X: Data + Default, D: Unit> Target for Worker<I, O, E, X, D> {
    type Input = I;
    type Output = O;
    type Error = D::Error;
    type Seed = X;
}

impl<I: Data, O: Data, E: Domain, X: Data + Default, D: Unit> Job<Worker<I, O, E, X, D>> {
    /// Assign seed and retention policy for the fresh inner run. State and
    /// history never implicitly merge into the parent context.
    ///
    /// The returned descriptor owns the seed. Its worker receives a new run with the
    /// requested capture policy and an inherited cancellation link.
    pub fn with_context(mut self, seed: X, capture: Capture) -> Self {
        self.seed = seed;
        self.capture = capture;
        self
    }
}

impl<
    I: Data,
    O: Data,
    E: Domain,
    X: Data + Default,
    D: Process<S, Input = I, Output = O, Mode = Async>,
    S: State,
> Launch<S> for Worker<I, O, E, X, D>
{
    fn launch(
        &self,
        ctx: Context<S>,
        input: Payload<I>,
        seed: X,
        capture: Capture,
    ) -> BoxFuture<'static, Outcome<O, D::Error>> {
        let remote = Remote {
            threads: self.pool.clone().expect("registered group"),
            seed,
            capture,
            marker: PhantomData,
        };
        let step = (self.wrap)(Step::new(remote));
        crate::step::execution::child(&step.definition, ctx, input)
    }
}

impl<I: Data, O: Data, E: Domain, X: Data + Default, D: Unit<Input = I, Output = O, Mode = Async>>
    Groups<Native> for Worker<I, O, E, X, D>
{
    type Handles = Handle<Self>;
    fn register(&self, reg: &mut Registry) {
        let config = self.config.clone().validated();
        let count = config.count;
        let threads = Arc::new(Threads::new(config, self.factory.clone()));
        let mut target = self.clone();
        target.pool = Some(threads.clone());
        let check = threads.clone();
        reg.groups.push(GroupSpec {
            name: self.config.name.clone(),
            limit: count,
            target: Arc::new(target),
            available: Arc::new(move || check.available()),
            control: Some(threads),
        });
    }
    fn handles(&self, scope: &mut Split) -> Self::Handles {
        scope.handle()
    }
}

impl<I: Data, O: Data, E: Domain, X: Data + Default, D: Unit> crate::batch::sealed::Registry<Native>
    for Worker<I, O, E, X, D>
{
}
