#![doc = include_str!("README.md")]

use crate::{
    Context, Domain, Outcome,
    plugin::{Attach, Decorated, PluginInfo},
};
use futures::{FutureExt, future::BoxFuture};
use std::{
    convert::Infallible,
    marker::PhantomData,
    ops::Deref,
    sync::{Arc, OnceLock},
};

mod contextual;
pub(crate) mod execution;
mod value;
pub use contextual::{Contextual, async_step_with, step_with, try_step_with};
pub use execution::Plan;
use execution::{Entry, prepare};
#[doc(hidden)]
pub use value::Payload;

/// Shared application data must be safe to pass between executor threads.
///
/// Use this bound for values stored in a run or shared by callbacks. Sharing does not
/// require `Clone`. Use explicit interior mutability when a value must change during a run.
pub trait State: Send + Sync + 'static {}
impl<S: Send + Sync + 'static + ?Sized> State for S {}

/// A value that can be retained in a run snapshot.
///
/// Readers can borrow a shared version. Editors and consuming callbacks need an
/// independent value while a snapshot survives. Cloning must preserve the value.
/// Changes through interior mutability can also be visible in history.
pub trait Data: State + Clone {}
impl<T: State + Clone> Data for T {}

/// A statically synchronous operation.
///
/// A call yields its completed `Outcome` on the calling thread. An immediate body can be
/// promoted to an awaitable step with [`Step::as_async`].
#[derive(Clone, Copy)]
pub struct Immediate;
/// An operation that may suspend.
///
/// Calling a step with this mode returns a future. Poll the future to begin execution or
/// use [`Step::start`] to submit a separate task immediately.
#[derive(Clone, Copy)]
pub struct Async;

/// Result and call signature selected by a definition.
///
/// `Immediate` returns a completed result. `Async` returns a future producing that same
/// result. The signature controls both direct calls and explicit `run` methods.
pub trait Mode: State + Copy {
    /// Actual type returned to callers.
    type Return<T: Send + 'static>: Send;
    /// Function used by Rust's call operator.
    type Call<I: Data, O: Data, E: Domain>: ?Sized + State;
    #[doc(hidden)]
    fn drive<T: Send + 'static>(future: BoxFuture<'static, T>) -> Self::Return<T>;
    #[doc(hidden)]
    fn callable<D: Process<(), Mode = Self>>(d: D) -> Arc<Callable<D>>;
}

impl Mode for Immediate {
    type Return<T: Send + 'static> = T;
    type Call<I: Data, O: Data, E: Domain> = dyn Fn(I) -> Outcome<O, E> + Send + Sync;
    fn drive<T: Send + 'static>(future: BoxFuture<'static, T>) -> T {
        future
            .now_or_never()
            .expect("a synchronous definition cannot suspend")
    }
    fn callable<D: Process<(), Mode = Self>>(d: D) -> Arc<Callable<D>> {
        Arc::new(move |i| Self::drive(prepare(&d, i, Entry::Fresh)(Context::new(()))))
    }
}

impl Mode for Async {
    type Return<T: Send + 'static> = BoxFuture<'static, T>;
    type Call<I: Data, O: Data, E: Domain> =
        dyn Fn(I) -> BoxFuture<'static, Outcome<O, E>> + Send + Sync;
    fn drive<T: Send + 'static>(future: BoxFuture<'static, T>) -> Self::Return<T> {
        future
    }
    fn callable<D: Process<(), Mode = Self>>(d: D) -> Arc<Callable<D>> {
        Arc::new(move |i| prepare(&d, i, Entry::Fresh)(Context::new(())))
    }
}

/// The union of two execution modes is async if either can suspend.
///
/// Appending an asynchronous child to an immediate chain promotes the whole call. Adding a
/// synchronous child to an asynchronous chain keeps it awaitable.
pub trait Merge<M: Mode>: Mode {
    /// Execution mode of the composition.
    type Output: Mode;
}
impl<M: Mode> Merge<M> for Immediate {
    type Output = M;
}
impl<M: Mode> Merge<M> for Async {
    type Output = Async;
}

/// Static contract of a definition, independent of application state.
///
/// The associated types describe the value entering the unit, the value leaving it and
/// every unrecovered domain failure. Implement [`Process`] for each supported context
/// state.
pub trait Unit: Clone + State {
    /// Diagnostic role of this definition. Wrappers preserve the wrapped role.
    const KIND: crate::FrameKind = crate::FrameKind::Step;
    /// Payload, or tuple for multiple arguments.
    type Input: Data;
    /// Successful value.
    type Output: Data;
    /// Failures still possible in the body after recovery.
    type BodyError: Domain;
    /// Ordered alternatives introduced by fallible transformations.
    type Gates: crate::plugin::Gates<Combined<Self::BodyError> = Self::Error>;
    /// All domain failures visible at the call boundary.
    type Error: Domain;
    /// Synchronous or asynchronous execution.
    ///
    /// `Immediate` returns a completed result. `Async` returns a future producing that same
    /// result. The signature controls both direct calls and explicit `run` methods.
    type Mode: Mode;
    /// Stable identity used for history and routing.
    ///
    /// Use this name for history lookups within a run. The returned handle shares the name
    /// with the definition and survives dropping the step.
    fn id(&self) -> Arc<str>;
    #[doc(hidden)]
    fn identity(&self) -> String {
        std::any::type_name::<Self>().to_owned()
    }
    #[doc(hidden)]
    fn registrations(&self, _out: &mut Vec<PluginInfo>) {}
    /// Whether enclosing execution should supervise the whole lifecycle.
    ///
    /// A supervised child causes its enclosing pipeline to drain the entire lifecycle in
    /// one task. Custom asynchronous definitions that require this behavior should also
    /// return a supervised plan.
    fn supervises(&self) -> bool {
        false
    }
}

/// Definition that owns no outer plugin registrations. Used for typed removal.
#[doc(hidden)]
pub trait Base: Unit {}

/// A unit that can execute with application state S.
///
/// Implementations can require particular capabilities on S. All children in a
/// pipeline must accept the same S.
///
/// Return a fresh plan for each call. The plan owns its handlers, captures the current
/// definition and consumes its input once. Use an asynchronous mode for any plan that can
/// suspend.
pub trait Process<S: State>: Unit {
    /// Prepare one invocation including its selected plugin registrations.
    ///
    /// The result must match the declared unit signature. The driver executes a plan once
    /// with the caller's input and context and applies installed lifecycle hooks.
    /// If plan construction unwinds, SDK invocation returns `RT_PANIC` without
    /// starting any part of the incomplete lifecycle. Acquire resources in a hook
    /// or body after planning succeeds.
    fn plan(&self) -> Plan<Self::Input, Self::Output, Self::BodyError, S, Self::Gates>;
}

/// Return type of a call to definition D.
///
/// The mode determines whether callers receive `Outcome` directly or await it. Both cases
/// retain the definition's exact output and error types.
pub type CallResult<D> =
    <<D as Unit>::Mode as Mode>::Return<Outcome<<D as Unit>::Output, <D as Unit>::Error>>;

/// Result of a shared call. Only the successful value gains a shared handle.
/// Execution mode, domain errors and cleanup diagnostics match [`CallResult`].
pub type SharedResult<D> =
    <<D as Unit>::Mode as Mode>::Return<Outcome<Arc<<D as Unit>::Output>, <D as Unit>::Error>>;

#[doc(hidden)]
pub type Callable<D> =
    <<D as Unit>::Mode as Mode>::Call<<D as Unit>::Input, <D as Unit>::Output, <D as Unit>::Error>;

/// Immutable, callable process. Cloning preserves identity.
///
/// Use [`Step::with_plugin`] to derive another definition. A requirement on
/// application state is checked when calling [`Step::run_with`].
#[must_use = "steps are immutable, use the returned definition to execute or compose it"]
pub struct Step<D: Unit> {
    #[doc(hidden)]
    pub(crate) definition: D,
    call: Cache<D>,
}

enum Cache<D: Unit> {
    // Named definitions can share the same callable without global mutations.
    Static(fn() -> &'static OnceLock<Arc<Callable<D>>>),
    Owned(OnceLock<Arc<Callable<D>>>),
}

impl<D: Unit> Clone for Step<D> {
    fn clone(&self) -> Self {
        Self::new(self.definition.clone())
    }
}

impl<D: Unit> Step<D> {
    /// Wrap a custom definition without executing it.
    ///
    /// The definition supplies the process signature and creates a plan per invocation. A
    /// direct call is available when the process accepts empty application state.
    pub fn new(definition: D) -> Self {
        Self {
            definition,
            call: Cache::Owned(OnceLock::new()),
        }
    }

    /// Construct a constant definition backed by its own static callable slot.
    #[doc(hidden)]
    pub const fn shared(definition: D, slot: fn() -> &'static OnceLock<Arc<Callable<D>>>) -> Self {
        Self {
            definition,
            call: Cache::Static(slot),
        }
    }

    /// Inspect the definition by reference. Derivations cannot invalidate an existing
    /// callable.
    ///
    /// Use the returned reference for generic inspection without preparing a plan. Clone it
    /// when constructing a separate step with the same identity.
    pub fn definition(&self) -> &D {
        &self.definition
    }

    /// True if calling this step returns an immediate result.
    ///
    /// Returns `false` for explicitly promoted steps and pipelines containing asynchronous
    /// work. Calling this method never polls the body.
    pub fn is_sync(&self) -> bool {
        std::any::TypeId::of::<D::Mode>() == std::any::TypeId::of::<Immediate>()
    }

    /// Allow asynchronous hooks on an immediate step without modifying that definition.
    ///
    /// The new definition keeps its identity, plugins and error types. Its body runs on the
    /// polling thread. Use a native worker for blocking or CPU-intensive execution.
    pub fn as_async(&self) -> Step<AsAsync<D>> {
        Step::new(AsAsync(self.definition.clone()))
    }

    /// Stable definition identifier.
    ///
    /// Use this name for history lookups within a run. The returned handle shares the name
    /// with the definition and survives dropping the step.
    pub fn id(&self) -> Arc<str> {
        self.definition.id()
    }

    /// List immutable plugin registrations in execution order.
    ///
    /// The returned list describes this step's outer handlers after filtering. On a
    /// pipeline, inspect individual children through `steps()` to see their own
    /// registrations.
    pub fn plugins(&self) -> Vec<PluginInfo> {
        let mut result = vec![];
        self.definition.registrations(&mut result);
        result
    }

    /// Derive a local version with a typed plugin. Ancestors stay unchanged.
    ///
    /// Pass a nonempty plugin whose hooks fit the current input, output
    /// and error types. Calling the returned step runs this plugin after
    /// earlier registrations in each phase. Its error type reflects any
    /// new gate failures, translations and total recoveries.
    ///
    /// The compiler rejects incompatible hooks. To add an asynchronous
    /// hook to a synchronous step, call [`Step::as_async`] first.
    pub fn with_plugin<P: Attach<D>>(&self, plugin: P) -> Step<Decorated<D, P>> {
        Step::new(Decorated(self.definition.clone(), plugin))
    }

    /// Execute using a caller-supplied run context.
    ///
    /// The definition consumes the input and creates a fresh invocation.
    /// Hooks and child steps share the supplied run's state and history.
    /// The call returns an [`Outcome`] for synchronous steps and a future
    /// resolving to that outcome for asynchronous steps.
    ///
    /// # Errors
    ///
    /// Unrecovered body and hook failures, runtime faults and cleanup
    /// failures are returned with their originating frames. A cleanup
    /// failure preserves the earlier cause, if any.
    pub fn run_with<S: State>(&self, ctx: &Context<S>, input: D::Input) -> CallResult<D>
    where
        D: Process<S>,
    {
        D::Mode::drive(prepare(&self.definition, input, Entry::Root)(ctx.clone()))
    }

    /// Pass a value or existing `Arc` to a fresh invocation and share its result.
    ///
    /// Readers borrow the supplied input. On success this returns an `Arc` to
    /// the final value. Use a normal call when only an owned result is needed.
    ///
    /// # Errors
    ///
    /// Body, gate, runtime and cleanup failures are identical to [`Self::run`].
    pub fn run_shared(&self, input: impl Into<Arc<D::Input>>) -> SharedResult<D>
    where
        D: Process<()>,
    {
        D::Mode::drive(execution::shared(
            &self.definition,
            Context::new(()),
            input.into(),
            Entry::Fresh,
        ))
    }

    /// Execute with caller-owned state and share the final result with history.
    ///
    /// Pass a value or an existing `Arc`. A successful call returns an `Arc`
    /// to the same version that [`Context::output_of`] exposes when capture
    /// keeps outputs. Holding the result extends that version's lifetime.
    ///
    /// # Errors
    ///
    /// Returns the same typed failures and diagnostics as [`Self::run_with`].
    pub fn run_shared_with<S: State>(
        &self,
        ctx: &Context<S>,
        input: impl Into<Arc<D::Input>>,
    ) -> SharedResult<D>
    where
        D: Process<S>,
    {
        D::Mode::drive(execution::shared(
            &self.definition,
            ctx.clone(),
            input.into(),
            Entry::Root,
        ))
    }

    /// Start a supervised execution now. The returned handle owns a private
    /// cancellation signal and can be awaited to drain outstanding work.
    ///
    /// An independent executor task runs the body and cleanup with the supplied state and
    /// input. Dropping the handle requests cooperative cancellation. The parent context
    /// remains usable.
    ///
    /// # Errors
    ///
    /// Awaiting the handle yields an `Outcome`. Missing or rejected execution services
    /// produce `RT_EXECUTOR`. A runtime shutdown can interrupt cleanup.
    pub fn start<S: State>(
        &self,
        ctx: &Context<S>,
        input: D::Input,
    ) -> crate::Running<D::Output, D::Error>
    where
        D: Process<S>,
    {
        let run = prepare(&self.definition, input, Entry::Child);
        crate::runtime::start(ctx.clone(), run)
    }

    /// Run on the context's executor and drain finalizers if the caller drops its future.
    /// A missing or stopped runtime returns an RT_EXECUTOR failure.
    ///
    /// The first poll starts an independent task for this input. Calling through a context
    /// borrowed from another callback preserves its state and cancellation link while
    /// giving this future its own cleanup guarantee.
    ///
    /// # Errors
    ///
    /// Awaiting the future returns a typed body error, framework fault or cleanup failure
    /// if execution cannot complete successfully.
    pub fn supervised<S: State>(
        &self,
        ctx: &Context<S>,
        input: D::Input,
    ) -> BoxFuture<'static, Outcome<D::Output, D::Error>>
    where
        D: Process<S>,
    {
        prepare(&self.definition, input, Entry::Supervised)(ctx.clone())
    }

    /// Execute with a fresh context when no application state is required.
    ///
    /// Consumes one input and returns the same value or future as direct call syntax. Use
    /// [`Step::run_with`] to keep history or provide typed application state.
    ///
    /// # Errors
    ///
    /// All domain, runtime and cleanup failures appear in the resulting `Outcome`. A
    /// supervised batch requires an available executor.
    pub fn run(&self, input: D::Input) -> CallResult<D>
    where
        D: Process<()>,
    {
        let run = prepare(&self.definition, input, Entry::Fresh);
        D::Mode::drive(run(Context::new(())))
    }
}

impl<D: Process<()>> Deref for Step<D> {
    type Target = Callable<D>;
    fn deref(&self) -> &Self::Target {
        let slot: &OnceLock<_> = match &self.call {
            Cache::Static(slot) => slot(),
            Cache::Owned(slot) => slot,
        };
        slot.get_or_init(|| D::Mode::callable(self.definition.clone()))
    }
}

/// An explicit switch to awaitable execution for a synchronous definition.
///
/// The wrapped unit keeps its existing gates and recovery behavior. Adding async hooks can
/// now suspend the call before or after its body.
#[derive(Clone)]
pub struct AsAsync<D>(pub(crate) D);

impl<D: Unit> Unit for AsAsync<D> {
    const KIND: crate::FrameKind = D::KIND;
    type Input = D::Input;
    type Output = D::Output;
    type BodyError = D::BodyError;
    type Gates = D::Gates;
    type Error = D::Error;
    type Mode = Async;
    fn id(&self) -> Arc<str> {
        self.0.id()
    }
    fn identity(&self) -> String {
        self.0.identity()
    }
    fn registrations(&self, out: &mut Vec<PluginInfo>) {
        self.0.registrations(out)
    }
    fn supervises(&self) -> bool {
        self.0.supervises()
    }
}
impl<D: Process<S>, S: State> Process<S> for AsAsync<D> {
    fn plan(&self) -> Plan<Self::Input, Self::Output, Self::BodyError, S, Self::Gates> {
        self.0.plan()
    }
}

/// Signature of a process created from a closure.
///
/// The input, success type, body error and execution mode determine which plugins and
/// pipeline connections the compiler accepts.
pub struct Function<I, O, E, M> {
    body: FunctionBody<I, O, E>,
    id: Arc<str>,
    identity: u64,
    mode: PhantomData<M>,
}
type BorrowFn<I, O, E> = dyn Fn(Payload<I>) -> Result<Payload<O>, E> + Send + Sync;

enum FunctionBody<I, O, E> {
    Owned(Callback<I, O, E>),
    Borrowed(Arc<BorrowFn<I, O, E>>),
}

impl<I, O, E> Clone for FunctionBody<I, O, E> {
    fn clone(&self) -> Self {
        match self {
            Self::Owned(callback) => Self::Owned(callback.clone()),
            Self::Borrowed(callback) => Self::Borrowed(callback.clone()),
        }
    }
}

// Keep immediate callbacks unboxed at call time. An async callback erases
// its future type only when it actually returns a future.
enum Callback<I, O, E> {
    Immediate(Arc<dyn Fn(I) -> Result<O, E> + Send + Sync>),
    Async(Arc<dyn Fn(I) -> BoxFuture<'static, Result<O, E>> + Send + Sync>),
}

impl<I, O, E> Clone for Callback<I, O, E> {
    fn clone(&self) -> Self {
        match self {
            Self::Immediate(f) => Self::Immediate(f.clone()),
            Self::Async(f) => Self::Async(f.clone()),
        }
    }
}

impl<I, O, E, M> Clone for Function<I, O, E, M> {
    fn clone(&self) -> Self {
        Self {
            body: self.body.clone(),
            id: self.id.clone(),
            identity: self.identity,
            mode: PhantomData,
        }
    }
}
impl<I: Data, O: Data, E: Domain, M: Mode> Unit for Function<I, O, E, M> {
    type Input = I;
    type Output = O;
    type BodyError = E;
    type Gates = Infallible;
    type Error = E;
    type Mode = M;
    fn id(&self) -> Arc<str> {
        self.id.clone()
    }
    fn identity(&self) -> String {
        self.identity.to_string()
    }
}
impl<I: Data, O: Data, E: Domain, M: Mode> Base for Function<I, O, E, M> {}
impl<I: Data, O: Data, E: Domain, M: Mode, S: State> Process<S> for Function<I, O, E, M> {
    fn plan(&self) -> Plan<I, O, E, S> {
        match &self.body {
            FunctionBody::Owned(callback) => callback.function_plan(self.id()),
            FunctionBody::Borrowed(callback) => {
                let f = callback.clone();
                Plan::borrowed(self.id(), move |v| std::future::ready(f(v)))
            }
        }
    }
}

impl<I: Data, O: Data, E: Domain> Callback<I, O, E> {
    fn function_plan<S: State>(&self, id: Arc<str>) -> Plan<I, O, E, S> {
        match self.clone() {
            Callback::Immediate(f) => Plan::function(id, move |v| std::future::ready(f(v))),
            Callback::Async(f) => Plan::function(id, move |v| f(v)),
        }
    }
}
impl<I: Data, O: Data, E: Domain, M: Mode> Step<Function<I, O, E, M>> {
    /// Assign a stable identity before composing an anonymous function.
    ///
    /// The returned definition uses `name` for routing and history. Choose a name distinct
    /// from other direct definitions and from the enclosing pipeline.
    pub fn named(self, name: impl Into<Arc<str>>) -> Self {
        Self::new(Function {
            id: name.into(),
            ..self.definition
        })
    }
}

fn function<I: Data, O: Data, E: Domain, M: Mode>(
    body: FunctionBody<I, O, E>,
) -> Step<Function<I, O, E, M>> {
    let identity = crate::context::unique();
    Step::new(Function {
        body,
        id: format!("step-{identity}").into(),
        identity,
        mode: PhantomData,
    })
}

/// Wrap a synchronous function that takes one owned input and returns a value.
///
/// The returned step is callable with the same input. Its successful outcome
/// contains that value. Use a tuple for multiple arguments and `()` for none.
///
/// # Errors
///
/// The body has no domain error. A panic that unwinds through the body is
/// captured as `RT_PANIC`. Use [`try_step`] for a body that returns `Result`.
pub fn step<I: Data, O: Data>(
    f: impl Fn(I) -> O + State,
) -> Step<Function<I, O, Infallible, Immediate>> {
    try_step(move |v| Ok(f(v)))
}

/// Read an input through a shared reference and return an independent result.
///
/// Call the step with `I` as usual. The callback borrows `&I` only for the
/// duration of the call. A reader can reuse the buffer held by history or jobs.
///
/// # Errors
///
/// An unwinding panic becomes `RT_PANIC`. Use [`try_step_ref`] for domain errors.
pub fn step_ref<I: Data, O: Data>(
    f: impl Fn(&I) -> O + State,
) -> Step<Function<I, O, Infallible, Immediate>> {
    try_step_ref(move |v| Ok(f(v)))
}

/// Read a borrowed input and return a typed result.
///
/// The caller supplies `I`. A successful callback supplies the next `O`.
///
/// # Errors
///
/// An `Err(E)` enters recovery with the effective input. An unwinding panic
/// becomes a runtime fault and all registered cleanup handlers still run.
pub fn try_step_ref<I: Data, O: Data, E: Domain>(
    f: impl Fn(&I) -> Result<O, E> + State,
) -> Step<Function<I, O, E, Immediate>> {
    function(FunctionBody::Borrowed(Arc::new(move |v| {
        f(v.view()).map(Payload::Owned)
    })))
}

/// Edit one input and forward its new value.
///
/// The callback takes `&mut I`. The step accepts and returns `I`, reusing its
/// allocation when exclusive and detaching before editing a shared version.
///
/// # Errors
///
/// An unwinding panic becomes `RT_PANIC`. Use [`try_step_mut`] for domain errors.
pub fn step_mut<I: Data>(
    f: impl Fn(&mut I) + State,
) -> Step<Function<I, I, Infallible, Immediate>> {
    try_step_mut(move |v| {
        f(v);
        Ok(())
    })
}

/// Edit a value and forward it only when the callback succeeds.
///
/// Pass an editor taking `&mut I` and returning `Result<(), E>`. The step's
/// successful result is the edited `I`.
///
/// # Errors
///
/// An `Err(E)` enters recovery with the pre-edit input. The edited value is
/// discarded. External side effects and interior mutations are not rolled back.
pub fn try_step_mut<I: Data, E: Domain>(
    f: impl Fn(&mut I) -> Result<(), E> + State,
) -> Step<Function<I, I, E, Immediate>> {
    function(FunctionBody::Borrowed(Arc::new(move |mut v| {
        f(v.edit())?;
        Ok(v)
    })))
}

/// Wrap a synchronous function returning a typed result.
///
/// The callable takes the same input as `f`. The successful outcome carries
/// `O`, including a value returned by a recovery hook.
///
/// # Errors
///
/// A returned `Err(E)` enters the recovery phase. If it reaches the caller,
/// inspect the typed value via [`crate::ConveeError::domain`]. A panic that
/// unwinds through the body becomes a runtime fault.
pub fn try_step<I: Data, O: Data, E: Domain>(
    f: impl Fn(I) -> Result<O, E> + State,
) -> Step<Function<I, O, E, Immediate>> {
    function(FunctionBody::Owned(Callback::Immediate(Arc::new(f))))
}

/// Wrap an asynchronous function returning a typed result.
///
/// Calling the step consumes one input and returns a future that resolves
/// to an [`Outcome`]. The body runs on the executor polling that future.
/// Use [`Step::start`] to give the lifecycle an independent task.
///
/// # Errors
///
/// A returned `Err(E)` enters recovery. Panics while creating or polling
/// the body future become runtime faults under unwinding.
pub fn async_step<I: Data, O: Data, E: Domain, F>(
    f: impl Fn(I) -> F + State,
) -> Step<Function<I, O, E, Async>>
where
    F: Future<Output = Result<O, E>> + Send + 'static,
{
    function(FunctionBody::Owned(Callback::Async(Arc::new(move |v| {
        f(v).boxed()
    }))))
}

#[cfg(test)]
mod unit_tests;
