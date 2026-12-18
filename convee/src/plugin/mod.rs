#![doc = include_str!("README.md")]
use crate::{
    Async, Cause, Context, ConveeError, Data, Diagnostic, Domain, Immediate, Mode, Outcome, Phase,
    Plan, Process, State, Unit,
};
use futures::FutureExt;
mod gates;
mod selection;
pub use gates::Gates;
pub use selection::{Filterable, Filtered};
use std::{convert::Infallible, sync::Arc};

/// Registration metadata without a mutable reference to the stored callbacks.
#[derive(Clone, Debug)]
pub struct PluginInfo {
    /// Stable name shared by copies of a plugin.
    pub id: Arc<str>,
    /// Lifecycle hooks that this plugin implements.
    pub phases: Vec<Phase>,
}
impl PluginInfo {
    /// Check whether the plugin participates in the given phase.
    pub fn supports(&self, phase: Phase) -> bool {
        self.phases.contains(&phase)
    }
}

/// A plugin which can be attached to D and may alter its error and execution mode.
pub trait Attach<D: Unit>: Data {
    /// Error type after recovery.
    type BodyError: Domain;
    /// Fallible transformations on the derived definition.
    type Gates: Gates;
    /// Mode after attaching the plugin.
    type Mode: Mode;
    /// Describe the hooks provided by this plugin.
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
#[derive(Clone)]
pub struct Decorated<D, P>(pub(crate) D, pub(crate) P);

impl<D: Unit, P: Attach<D>> Unit for Decorated<D, P> {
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
pub struct Scoped<F, S>(F, std::marker::PhantomData<fn(&S)>);
impl<F: Clone, S> Clone for Scoped<F, S> {
    fn clone(&self) -> Self {
        Self(self.0.clone(), std::marker::PhantomData)
    }
}
impl<F: Data, S: State> Slot for Scoped<F, S> {
    type Mode = Immediate;
    const PRESENT: bool = true;
}
impl<F: Data, S: State> Present for Scoped<F, S> {}
#[doc(hidden)]
#[derive(Clone)]
pub struct Inspect<F>(pub F);
#[doc(hidden)]
#[derive(Clone)]
pub struct Fallback<F>(pub F);

/// Type-checked immutable lifecycle builder. Each hook can be declared once.
#[derive(Clone)]
pub struct Plugin<A = Empty, B = Empty, C = Empty, D = Empty> {
    id: Arc<str>,
    input: A,
    output: B,
    error: C,
    finally: D,
}

/// Create a plugin. At least one hook must be present at attachment.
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
    pub fn named(mut self, id: impl Into<Arc<str>>) -> Self {
        self.id = id.into();
        self
    }
    /// Read its id.
    pub fn id(&self) -> &str {
        &self.id
    }
}

impl<B, C, D> Plugin<Empty, B, C, D> {
    /// Replace the effective input before the next input hook.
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
    /// Replace a successful or recovered output.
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
    /// Return Ok(output) to recover or Err(next) to pass a typed error on.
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
    pub fn recover<F>(self, f: F) -> Plugin<A, B, Fallback<F>, D> {
        Plugin {
            input: self.input,
            output: self.output,
            error: Fallback(f),
            finally: self.finally,
            id: self.id,
        }
    }
    /// As on_error, with read-only access to the effective input.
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
    pub fn on_failure<F>(self, f: F) -> Plugin<A, B, Try<F>, D> {
        Plugin {
            input: self.input,
            output: self.output,
            error: Try(f),
            finally: self.finally,
            id: self.id,
        }
    }
    /// Asynchronously handle a complete failure and effective input.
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
    pub fn on_finally<F>(self, f: F) -> Plugin<A, B, C, Map<F>> {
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
    pub fn try_finally<F>(self, f: F) -> Plugin<A, B, C, Try<F>> {
        Plugin {
            input: self.input,
            output: self.output,
            error: self.error,
            finally: Try(f),
            id: self.id,
        }
    }
    /// Await this finalizer before running the next one.
    pub fn async_finally<F>(self, f: F) -> Plugin<A, B, C, Await<F>> {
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
    pub fn has_input(&self) -> bool {
        A::PRESENT
    }
    /// Whether this definition has an output transformation.
    pub fn has_output(&self) -> bool {
        B::PRESENT
    }
    /// Whether this definition can handle a failure.
    pub fn has_error(&self) -> bool {
        C::PRESENT
    }
    /// Whether this definition runs cleanup.
    pub fn has_finally(&self) -> bool {
        D::PRESENT
    }

    /// Inspect supported phases and identity.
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
pub type Recovery<O, E> = Result<O, E>;

#[doc(hidden)]
pub use install::replace_async;
