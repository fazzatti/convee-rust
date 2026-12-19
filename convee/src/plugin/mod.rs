#![doc = include_str!("README.md")]
use crate::{
    Async, Cause, Context, ConveeError, Data, Domain, Immediate, Mode, Outcome, Phase, Plan,
    Process, State, Unit,
};
use futures::FutureExt;
mod gates;
mod selection;
pub use gates::Gates;
pub use selection::{Filterable, Filtered};
use std::{convert::Infallible, sync::Arc};

/// Registration metadata without a mutable reference to the stored callbacks.
///
/// The ID identifies the registration in run history. `phases` lists the installed handlers
/// in lifecycle order. The snapshot contains no callback or application data.
#[derive(Clone, Debug)]
pub struct PluginInfo {
    /// Stable name shared by copies of a plugin.
    pub id: Arc<str>,
    /// Lifecycle hooks that this plugin implements.
    pub phases: Vec<Phase>,
}
impl PluginInfo {
    /// Check whether the plugin participates in the given phase.
    ///
    /// Pass a lifecycle phase such as `Phase::Error`. Returns `false` for a missing hook
    /// and for `Phase::Run`, which belongs to the body.
    pub fn supports(&self, phase: Phase) -> bool {
        self.phases.contains(&phase)
    }
}

/// A plugin which can be attached to D and may alter its error and execution mode.
///
/// The definition `D` supplies the input, output and current body error. The associated
/// types describe the result of attaching this policy. Incompatible signatures fail at
/// compile time.
pub trait Attach<D: Unit>: Data {
    /// Error type after recovery.
    type BodyError: Domain;
    /// Fallible transformations on the derived definition.
    type Gates: Gates;
    /// Mode after attaching the plugin.
    type Mode: Mode;
    /// Describe the hooks provided by this plugin.
    ///
    /// Return a snapshot of the ID and installed phases. The result is independent of later
    /// builder changes and can be inspected before attachment.
    fn info(&self) -> PluginInfo;
}

/// Install callbacks into a particular invocation's plan.
#[doc(hidden)]
pub trait Install<D: Unit, S: State>: Attach<D> {
    fn install(
        &self,
        plan: Plan<D::Input, D::Output, D::BodyError, S, D::Gates>,
    ) -> Plan<D::Input, D::Output, Self::BodyError, S, Self::Gates>;
}

/// The definition of a locally extended step.
///
/// The type keeps both the earlier definition and the new registration so
/// [`crate::Step::without_last_plugin`] can recover the previous type.
#[derive(Clone)]
pub struct Decorated<D, P>(pub(crate) D, pub(crate) P);

impl<D: Unit, P: Attach<D>> Unit for Decorated<D, P> {
    const KIND: crate::FrameKind = D::KIND;
    type Input = D::Input;
    type Output = D::Output;
    type BodyError = P::BodyError;
    type Gates = P::Gates;
    type Error = <Self::Gates as Gates>::Combined<Self::BodyError>;
    type Mode = P::Mode;
    fn id(&self) -> Arc<str> {
        self.0.id()
    }
    fn identity(&self) -> String {
        self.0.identity()
    }
    fn supervises(&self) -> bool {
        self.0.supervises()
    }
    fn registrations(&self, out: &mut Vec<PluginInfo>) {
        self.0.registrations(out);
        out.push(self.1.info());
    }
}

impl<D: Process<S>, S: State, P: Install<D, S>> Process<S> for Decorated<D, P> {
    fn plan(&self) -> Plan<Self::Input, Self::Output, Self::BodyError, S, Self::Gates> {
        self.1.install(self.0.plan())
    }
}

/// Vacant hook slot. Only vacant slots expose a registration method.
#[doc(hidden)]
#[derive(Clone)]
pub struct Empty;
#[doc(hidden)]
#[derive(Clone)]
pub struct Map<F>(pub F);
#[doc(hidden)]
#[derive(Clone)]
pub struct Try<F>(pub F);
#[doc(hidden)]
#[derive(Clone)]
pub struct Await<F>(pub F);
#[doc(hidden)]
pub struct Wait<F, H, T>(F, std::marker::PhantomData<fn(T) -> H>);
impl<F: Clone, H, T> Clone for Wait<F, H, T> {
    fn clone(&self) -> Self {
        Self(self.0.clone(), std::marker::PhantomData)
    }
}
impl<F: Data, H: Domain, T: Data> Slot for Wait<F, H, T> {
    type Mode = Async;
    const PRESENT: bool = true;
}
impl<F: Data, H: Domain, T: Data> Present for Wait<F, H, T> {}
#[doc(hidden)]
pub struct Scoped<F, S, M = Immediate>(F, std::marker::PhantomData<fn(&S) -> M>);
impl<F: Clone, S, M> Clone for Scoped<F, S, M> {
    fn clone(&self) -> Self {
        Self(self.0.clone(), std::marker::PhantomData)
    }
}
impl<F: Data, S: State, M: Mode> Slot for Scoped<F, S, M> {
    type Mode = M;
    const PRESENT: bool = true;
}
impl<F: Data, S: State, M: Mode> Present for Scoped<F, S, M> {}
#[doc(hidden)]
#[derive(Clone)]
pub struct Inspect<F>(pub F);
#[doc(hidden)]
#[derive(Clone)]
pub struct Edit<F>(F);
#[doc(hidden)]
#[derive(Clone)]
pub struct Fallback<F>(pub F);

/// Type-checked immutable lifecycle builder. Each hook can be declared once.
///
/// The four parameters describe input, output, recovery and cleanup. Start with
/// [`plugin()`]. The builder takes ownership of each hook and returns a new builder. Its
/// methods disappear as the corresponding slots are filled.
#[derive(Clone)]
pub struct Plugin<A = Empty, B = Empty, C = Empty, D = Empty> {
    id: Arc<str>,
    input: A,
    output: B,
    error: C,
    finally: D,
}

/// Create a plugin. At least one hook must be present at attachment.
///
/// The empty builder gets a new ID and has no effect until passed to
/// [`crate::Step::with_plugin`]. Add a hook before attaching it. The compiler checks that
/// the callback can accept the step's types and execution mode.
///
/// ```
/// use convee::prelude::*;
/// let trim = plugin().on_input(|x: String| x.trim().to_string());
/// let length = step(|s: String| s.len()).with_plugin(trim);
/// assert_eq!(length(" one ".into()).unwrap(), 3);
/// ```
pub fn plugin() -> Plugin {
    Plugin {
        id: format!("plugin-{}", crate::context::unique()).into(),
        input: Empty,
        output: Empty,
        error: Empty,
        finally: Empty,
    }
}

impl<A, B, C, D> Plugin<A, B, C, D> {
    /// Give this registration a stable id.
    ///
    /// The returned builder keeps its handlers. Using the same ID on several steps shares
    /// the plugin's per-ID store and latest history entry within a run.
    pub fn named(mut self, id: impl Into<Arc<str>>) -> Self {
        self.id = id.into();
        self
    }
    /// Read its id.
    ///
    /// A generated ID survives cloning. Give the registration a stable name before using it
    /// for a history lookup or removal.
    pub fn id(&self) -> &str {
        &self.id
    }
}

impl<B, C, D> Plugin<Empty, B, C, D> {
    /// Read the input without changing it.
    ///
    /// The handler borrows `&I` during this phase and returns unit. The same
    /// input continues to the next handler.
    /// An unwinding panic stops this phase and proceeds to cleanup.
    pub fn inspect_input<F>(self, f: F) -> Plugin<Inspect<F>, B, C, D> {
        Plugin {
            input: Inspect(f),
            output: self.output,
            error: self.error,
            finally: self.finally,
            id: self.id,
        }
    }

    /// Edit the input before forwarding it.
    ///
    /// The handler receives `&mut I` and returns unit. Earlier retained snapshots
    /// remain available. A shared value detaches before this handler edits it.
    /// An unwinding panic stops this phase and proceeds to cleanup.
    pub fn edit_input<F>(self, f: F) -> Plugin<Edit<F>, B, C, D> {
        Plugin {
            input: Edit(f),
            output: self.output,
            error: self.error,
            finally: self.finally,
            id: self.id,
        }
    }

    /// Replace the effective input before the next input hook.
    ///
    /// Pass `Fn(I) -> I`. The handler takes ownership of the current input and returns the
    /// value for the next registration or the body. A panic that unwinds skips the body and
    /// proceeds to cleanup.
    pub fn on_input<F>(self, f: F) -> Plugin<Map<F>, B, C, D> {
        Plugin {
            input: Map(f),
            output: self.output,
            error: self.error,
            finally: self.finally,
            id: self.id,
        }
    }
    /// Read state and transform the current input in the plugin's own frame.
    /// The next input handler receives the returned value. A panic stops this phase.
    ///
    /// The closure receives an owned input and a borrowed `Context<S>`. Use `invocation()`
    /// to pass information to a later hook of this call only.
    pub fn on_input_with<S: State, T: Data, F: Fn(T, &Context<S>) -> T + Data>(
        self,
        f: F,
    ) -> Plugin<Scoped<F, S>, B, C, D> {
        Plugin {
            input: Scoped(f, std::marker::PhantomData),
            output: self.output,
            error: self.error,
            finally: self.finally,
            id: self.id,
        }
    }

    /// Transform the input or fail immediately, skipping body recovery.
    ///
    /// Pass `Fn(I) -> Result<I, H>`. An `Ok` supplies the new effective input. An `Err`
    /// adds a typed gate failure `H`, skips the remaining transformations and still runs
    /// all finalizers.
    pub fn try_input<F>(self, f: F) -> Plugin<Try<F>, B, C, D> {
        Plugin {
            input: Try(f),
            output: self.output,
            error: self.error,
            finally: self.finally,
            id: self.id,
        }
    }
    /// Transform the input asynchronously with an invocation context.
    ///
    /// The handler receives an owned input and `Context<S>` and resolves to `Result<I, H>`.
    /// A rejection skips the body and enters cleanup. Use `as_async()` before attaching
    /// this to an immediate step.
    pub fn async_input<
        T: Data,
        S: State,
        H: Domain,
        F: Fn(T, Context<S>) -> Fut + Data,
        Fut: Future<Output = Result<T, H>> + Send + 'static,
    >(
        self,
        f: F,
    ) -> Plugin<Wait<F, H, T>, B, C, D> {
        Plugin {
            input: Wait(f, std::marker::PhantomData),
            output: self.output,
            error: self.error,
            finally: self.finally,
            id: self.id,
        }
    }
}

impl<A, C, D> Plugin<A, Empty, C, D> {
    /// Read the output without changing it.
    ///
    /// The handler borrows `&O` during this phase and returns unit. The same
    /// output continues to the next handler.
    /// An unwinding panic stops this phase and proceeds to cleanup.
    pub fn inspect_output<F>(self, f: F) -> Plugin<A, Inspect<F>, C, D> {
        Plugin {
            input: self.input,
            output: Inspect(f),
            error: self.error,
            finally: self.finally,
            id: self.id,
        }
    }

    /// Edit the output before forwarding it.
    ///
    /// The handler receives `&mut O` and returns unit. Earlier retained snapshots
    /// remain available. A shared value detaches before this handler edits it.
    /// An unwinding panic stops this phase and proceeds to cleanup.
    pub fn edit_output<F>(self, f: F) -> Plugin<A, Edit<F>, C, D> {
        Plugin {
            input: self.input,
            output: Edit(f),
            error: self.error,
            finally: self.finally,
            id: self.id,
        }
    }

    /// Replace a successful or recovered output.
    ///
    /// Pass `Fn(O) -> O`. This runs after the body or a successful recovery, before later
    /// output handlers. An unwinding panic bypasses recovery at this level and proceeds to
    /// cleanup.
    pub fn on_output<F>(self, f: F) -> Plugin<A, Map<F>, C, D> {
        Plugin {
            input: self.input,
            output: Map(f),
            error: self.error,
            finally: self.finally,
            id: self.id,
        }
    }
    /// Transform a successful or recovered output using the run's state.
    /// A panic stops the remaining output handlers and still triggers cleanup.
    ///
    /// The closure receives an owned output and a borrowed `Context<S>`. Return the value
    /// for the next output handler or the caller.
    pub fn on_output_with<S: State, T: Data, F: Fn(T, &Context<S>) -> T + Data>(
        self,
        f: F,
    ) -> Plugin<A, Scoped<F, S>, C, D> {
        Plugin {
            input: self.input,
            output: Scoped(f, std::marker::PhantomData),
            error: self.error,
            finally: self.finally,
            id: self.id,
        }
    }

    /// Transform an output or fail without re-entering recovery.
    ///
    /// Pass `Fn(O) -> Result<O, H>`. A rejection adds a typed gate failure `H`, stops later
    /// output handlers and runs the finalizers. An enclosing pipeline can handle the
    /// failure.
    pub fn try_output<F>(self, f: F) -> Plugin<A, Try<F>, C, D> {
        Plugin {
            input: self.input,
            output: Try(f),
            error: self.error,
            finally: self.finally,
            id: self.id,
        }
    }
    /// Transform the output asynchronously with an invocation context.
    ///
    /// The handler takes an owned output and `Context<S>` and resolves to `Result<O, H>`.
    /// Later handlers observe the replacement on success. A rejection skips any remaining
    /// output hooks and preserves cleanup.
    pub fn async_output<
        T: Data,
        S: State,
        H: Domain,
        F: Fn(T, Context<S>) -> Fut + Data,
        Fut: Future<Output = Result<T, H>> + Send + 'static,
    >(
        self,
        f: F,
    ) -> Plugin<A, Wait<F, H, T>, C, D> {
        Plugin {
            input: self.input,
            output: Wait(f, std::marker::PhantomData),
            error: self.error,
            finally: self.finally,
            id: self.id,
        }
    }
}

impl<A, B, D> Plugin<A, B, Empty, D> {
    /// Recover a body failure or replace its domain error.
    ///
    /// Pass `Fn(E) -> Result<O, N>`. An `Ok` resumes at the first output hook. An `Err`
    /// changes the error seen by the next recovery hook to `N`. Framework and outstanding
    /// cleanup failures remain visible. Gate failures bypass this phase.
    pub fn on_error<F>(self, f: F) -> Plugin<A, B, Map<F>, D> {
        Plugin {
            input: self.input,
            output: self.output,
            error: Map(f),
            finally: self.finally,
            id: self.id,
        }
    }
    /// Handle a body error with its effective input and the plugin's live context.
    /// Return Ok to recover or Err to pass a typed replacement to later handlers.
    ///
    /// The closure borrows the effective input and context. It takes ownership of the
    /// domain error. Earlier cleanup failures survive a successful typed recovery.
    pub fn on_error_with<
        S: State,
        I: Data,
        O: Data,
        E: Domain,
        N: Domain,
        F: Fn(E, &I, &Context<S>) -> Result<O, N> + Data,
    >(
        self,
        f: F,
    ) -> Plugin<A, B, Scoped<F, S>, D> {
        Plugin {
            input: self.input,
            output: self.output,
            error: Scoped(f, std::marker::PhantomData),
            finally: self.finally,
            id: self.id,
        }
    }

    /// Resolve every domain error to a value, eliminating it from the signature.
    ///
    /// Pass `Fn(E) -> O`. The recovered value enters the output hooks. The remaining body
    /// error becomes `Infallible`, while gate errors, runtime faults and child cleanup
    /// failures can still reach the caller.
    pub fn recover<F>(self, f: F) -> Plugin<A, B, Fallback<F>, D> {
        Plugin {
            input: self.input,
            output: self.output,
            error: Fallback(f),
            finally: self.finally,
            id: self.id,
        }
    }
    /// Recover using the input that reached the body.
    ///
    /// Pass `Fn(E, &I) -> Result<O, N>`. The input reflects all earlier input hooks. Return
    /// a replacement output or pass a typed failure to the next handler. Existing cleanup
    /// failures remain attached.
    pub fn on_error_with_input<F>(self, f: F) -> Plugin<A, B, Inspect<F>, D> {
        Plugin {
            input: self.input,
            output: self.output,
            error: Inspect(f),
            finally: self.finally,
            id: self.id,
        }
    }
    /// Handle the complete failure, including a child's framework or finalization failure.
    ///
    /// Pass `Fn(ConveeError<E>, &I) -> Outcome<O, N>`. Returning `Ok` explicitly accepts
    /// the full failure, including any child cleanup errors. To preserve them, return `Err`
    /// with the original details or use a domain-only handler.
    pub fn on_failure<F>(self, f: F) -> Plugin<A, B, Try<F>, D> {
        Plugin {
            input: self.input,
            output: self.output,
            error: Try(f),
            finally: self.finally,
            id: self.id,
        }
    }
    /// Handle a failure while retaining access to the live asynchronous error frame.
    ///
    /// The callback owns the full error, the effective input in an `Arc` and this
    /// invocation's hook context. Its future may resume output with `Ok(O)` or
    /// propagate an `Outcome<O, N>` failure. Returning success explicitly accepts
    /// any pending cleanup failures. Return a mapped error to retain them.
    pub fn async_error_with<
        S: State,
        I: Data,
        O: Data,
        E: Domain,
        N: Domain,
        F: Fn(ConveeError<E>, Arc<I>, Context<S>) -> Fut + Data,
        Fut: Future<Output = Outcome<O, N>> + Send + 'static,
    >(
        self,
        f: F,
    ) -> Plugin<A, B, Scoped<F, S, Async>, D> {
        Plugin {
            input: self.input,
            output: self.output,
            error: Scoped(f, std::marker::PhantomData),
            finally: self.finally,
            id: self.id,
        }
    }

    /// Asynchronously handle a complete failure and effective input.
    ///
    /// The callback receives a `ConveeError<E>` and `Arc<I>`. Its future resolves to
    /// `Outcome<O, N>`. A successful recovery acknowledges earlier cleanup failures. Return
    /// a mapped error to preserve the child's diagnostics.
    pub fn async_error<F>(self, f: F) -> Plugin<A, B, Await<F>, D> {
        Plugin {
            input: self.input,
            output: self.output,
            error: Await(f),
            finally: self.finally,
            id: self.id,
        }
    }
}

impl<A, B, C> Plugin<A, B, C, Empty> {
    /// Run after every exit, including an earlier input failure.
    ///
    /// Pass `Fn() -> ()`. Cleanup runs once per completed invocation in attachment order.
    /// If the callback unwinds, its diagnostic joins the cleanup list and the next
    /// finalizer still runs. Use `async_finally` when cleanup has to be awaited.
    ///
    /// ```compile_fail
    /// use convee::prelude::*;
    /// let _ = plugin().on_finally(|| async {});
    /// ```
    pub fn on_finally<F: Fn() + Data>(self, f: F) -> Plugin<A, B, C, Map<F>> {
        Plugin {
            input: self.input,
            output: self.output,
            error: self.error,
            finally: Map(f),
            id: self.id,
        }
    }
    /// Read or release scoped state on every completed exit. A panic is added
    /// to the cleanup diagnostics and the remaining finalizers continue.
    ///
    /// The callback borrows the current `Context<S>`. Check for a missing resource if an
    /// earlier input handler may have failed before acquiring it.
    pub fn on_finally_with<S: State, F: Fn(&Context<S>) + Data>(
        self,
        f: F,
    ) -> Plugin<A, B, C, Scoped<F, S>> {
        Plugin {
            input: self.input,
            output: self.output,
            error: self.error,
            finally: Scoped(f, std::marker::PhantomData),
            id: self.id,
        }
    }
    /// Run fallible cleanup. Failure is aggregated and remaining hooks still run.
    ///
    /// Pass `Fn(Context<S>) -> Result<(), H>`. An error contributes a `PLG_FINALLY`
    /// diagnostic carrying `H`. The invocation returns `RT_000` and retains the original
    /// cause, if any.
    pub fn try_finally<S: State, H: Domain, F: Fn(Context<S>) -> Result<(), H> + Data>(
        self,
        f: F,
    ) -> Plugin<A, B, C, Try<F>> {
        Plugin {
            input: self.input,
            output: self.output,
            error: self.error,
            finally: Try(f),
            id: self.id,
        }
    }
    /// Await this finalizer before running the next one.
    ///
    /// Pass a function taking `Context<S>` whose future resolves to `Result<(), H>`.
    /// Failure adds a cleanup diagnostic. Use supervision if cleanup must continue when the
    /// caller drops its future.
    pub fn async_finally<
        S: State,
        H: Domain,
        F: Fn(Context<S>) -> Fut + Data,
        Fut: Future<Output = Result<(), H>> + Send + 'static,
    >(
        self,
        f: F,
    ) -> Plugin<A, B, C, Await<F>> {
        Plugin {
            input: self.input,
            output: self.output,
            error: self.error,
            finally: Await(f),
            id: self.id,
        }
    }
}

#[doc(hidden)]
pub trait Slot: Data {
    type Mode: Mode;
    const PRESENT: bool;
}
impl Slot for Empty {
    type Mode = Immediate;
    const PRESENT: bool = false;
}
macro_rules! slot {
    ($name:ident, $mode:ty) => {
        impl<F: Data> Slot for $name<F> {
            type Mode = $mode;
            const PRESENT: bool = true;
        }
        impl<F: Data> Present for $name<F> {}
    };
}
#[doc(hidden)]
pub trait Present: Slot {}
slot!(Map, Immediate);
slot!(Try, Immediate);
slot!(Inspect, Immediate);
slot!(Edit, Immediate);
slot!(Fallback, Immediate);
slot!(Await, Async);

#[doc(hidden)]
pub trait NonEmpty {}
impl<A: Present, B, C, D> NonEmpty for Plugin<A, B, C, D> {}
impl<B: Present, C, D> NonEmpty for Plugin<Empty, B, C, D> {}
impl<C: Present, D> NonEmpty for Plugin<Empty, Empty, C, D> {}
impl<D: Present> NonEmpty for Plugin<Empty, Empty, Empty, D> {}

impl<A: Slot, B: Slot, C: Slot, D: Slot> Plugin<A, B, C, D> {
    /// Whether this definition has an input transformation.
    ///
    /// Returns `true` for any installed input hook, including a fallible or async gate.
    /// This does not execute the callback.
    pub fn has_input(&self) -> bool {
        A::PRESENT
    }
    /// Whether this definition has an output transformation.
    ///
    /// Returns `true` if an output handler is installed. Whether it runs depends on the
    /// body or recovery succeeding.
    pub fn has_output(&self) -> bool {
        B::PRESENT
    }
    /// Whether this definition can handle a failure.
    ///
    /// Returns `true` for either a typed recovery or a full failure handler. It makes no
    /// prediction about the handler's outcome.
    pub fn has_error(&self) -> bool {
        C::PRESENT
    }
    /// Whether this definition runs cleanup.
    ///
    /// Returns `true` for every form of finalizer. The check is independent of the input,
    /// output and recovery slots.
    pub fn has_finally(&self) -> bool {
        D::PRESENT
    }

    /// Inspect supported phases and identity.
    ///
    /// Return a snapshot of the ID and installed phases. The result is independent of later
    /// builder changes and can be inspected before attachment.
    pub fn info(&self) -> PluginInfo {
        let pairs = [
            (self.has_input(), Phase::Input),
            (self.has_error(), Phase::Error),
            (self.has_output(), Phase::Output),
            (self.has_finally(), Phase::Finally),
        ];
        PluginInfo {
            id: self.id.clone(),
            phases: pairs
                .into_iter()
                .filter_map(|(yes, p)| yes.then_some(p))
                .collect(),
        }
    }
}

#[doc(hidden)]
pub trait Compatible<M: Mode>: Slot {}
impl<T: Slot<Mode = Immediate>> Compatible<Immediate> for T {}
impl<T: Slot> Compatible<Async> for T {}

#[doc(hidden)]
pub trait Transform<T>: Slot {
    type Add<G: Gates>: Gates;
}
impl<T> Transform<T> for Empty {
    type Add<G: Gates> = G;
}
impl<T, S: State, F: Fn(T, &Context<S>) -> T + Data> Transform<T> for Scoped<F, S> {
    type Add<G: Gates> = G;
}
impl<T, F: Fn(&T) + Data> Transform<T> for Inspect<F> {
    type Add<G: Gates> = G;
}
impl<T, F: Fn(&mut T) + Data> Transform<T> for Edit<F> {
    type Add<G: Gates> = G;
}
impl<T, F: Fn(T) -> T + Data> Transform<T> for Map<F> {
    type Add<G: Gates> = G;
}
impl<T, F: Fn(T) -> Result<T, H> + Data, H: Domain> Transform<T> for Try<F> {
    type Add<G: Gates> = crate::Either<H, G>;
}
impl<T: Data, F: Data, H: Domain> Transform<T> for Wait<F, H, T> {
    type Add<G: Gates> = crate::Either<H, G>;
}

#[doc(hidden)]
pub trait ErrorSlot<I, O, E>: Slot {
    type Out: Domain;
}
impl<I, O, E: Domain> ErrorSlot<I, O, E> for Empty {
    type Out = E;
}
impl<I, O, E, N: Domain, F: Fn(E) -> Result<O, N> + Data> ErrorSlot<I, O, E> for Map<F> {
    type Out = N;
}
impl<I, O, E, F: Fn(E) -> O + Data> ErrorSlot<I, O, E> for Fallback<F> {
    type Out = Infallible;
}
impl<I, O, E, N: Domain, S: State, F: Fn(E, &I, &Context<S>) -> Result<O, N> + Data>
    ErrorSlot<I, O, E> for Scoped<F, S>
{
    type Out = N;
}
impl<I, O, E, N: Domain, F: Fn(E, &I) -> Result<O, N> + Data> ErrorSlot<I, O, E> for Inspect<F> {
    type Out = N;
}
impl<I, O, E, N: Domain, F: Fn(ConveeError<E>, &I) -> Outcome<O, N> + Data> ErrorSlot<I, O, E>
    for Try<F>
{
    type Out = N;
}
impl<
    I,
    O,
    E,
    N: Domain,
    F: Fn(ConveeError<E>, Arc<I>) -> Fut + Data,
    Fut: Future<Output = Outcome<O, N>>,
> ErrorSlot<I, O, E> for Await<F>
{
    type Out = N;
}

impl<I, O, E, N: Domain, S: State, F, Fut> ErrorSlot<I, O, E> for Scoped<F, S, Async>
where
    F: Fn(ConveeError<E>, Arc<I>, Context<S>) -> Fut + Data,
    Fut: Future<Output = Outcome<O, N>>,
{
    type Out = N;
}

impl<U: Unit, A, B, C, D> Attach<U> for Plugin<A, B, C, D>
where
    A: Transform<U::Input> + Compatible<U::Mode>,
    B: Transform<U::Output> + Compatible<U::Mode>,
    C: ErrorSlot<U::Input, U::Output, U::BodyError> + Compatible<U::Mode>,
    D: Compatible<U::Mode>,
    Self: NonEmpty,
{
    type BodyError = C::Out;
    type Gates = B::Add<A::Add<U::Gates>>;
    type Mode = U::Mode;
    fn info(&self) -> PluginInfo {
        self.info()
    }
}

mod install;

/// Recover a typed body error or propagate its replacement to the next hook.
///
/// A callback returning `Ok(O)` resumes the output phase. Returning `Err(E)` makes `E` the
/// body error for any later recovery hook.
pub type Recovery<O, E> = Result<O, E>;

#[doc(hidden)]
pub use install::replace_async;
