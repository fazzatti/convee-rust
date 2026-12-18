//! Immutable, typed processes. A definition can run directly, in a chain, or as a job.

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

pub(crate) mod execution;
pub use execution::Plan;

/// Shared application data must be safe to pass between executor threads.
pub trait State: Send + Sync + 'static {}
impl<S: Send + Sync + 'static + ?Sized> State for S {}

/// A value that can be retained in a run snapshot. Use Arc for large payloads.
pub trait Data: State + Clone {}
impl<T: State + Clone> Data for T {}

/// A statically synchronous operation.
#[derive(Clone, Copy)]
pub struct Immediate;
/// An operation that may suspend.
#[derive(Clone, Copy)]
pub struct Async;

/// Result and call signature selected by a definition.
pub trait Mode: State + Copy {
    /// Actual type returned to callers.
    type Return<T: Send + 'static>: Send;
    /// Function used by Rust's call operator.
    type Call<I: Data, O: Data, E: Domain>: ?Sized + State;
    #[doc(hidden)]
    fn drive<T: Send + 'static>(future: BoxFuture<'static, T>) -> Self::Return<T>;
    #[doc(hidden)]
    fn callable<D: Process<(), Mode = Self>>(
        d: D,
    ) -> Arc<Self::Call<D::Input, D::Output, D::Error>>;
}

impl Mode for Immediate {
    type Return<T: Send + 'static> = T;
    type Call<I: Data, O: Data, E: Domain> = dyn Fn(I) -> Outcome<O, E> + Send + Sync;
    fn drive<T: Send + 'static>(future: BoxFuture<'static, T>) -> T {
        future
            .now_or_never()
            .expect("a synchronous definition cannot suspend")
    }
    fn callable<D: Process<(), Mode = Self>>(
        d: D,
    ) -> Arc<Self::Call<D::Input, D::Output, D::Error>> {
        Arc::new(move |i| Self::drive(d.plan().execute(Context::new(()), i)))
    }
}

impl Mode for Async {
    type Return<T: Send + 'static> = BoxFuture<'static, T>;
    type Call<I: Data, O: Data, E: Domain> =
        dyn Fn(I) -> BoxFuture<'static, Outcome<O, E>> + Send + Sync;
    fn drive<T: Send + 'static>(future: BoxFuture<'static, T>) -> Self::Return<T> {
        future
    }
    fn callable<D: Process<(), Mode = Self>>(
        d: D,
    ) -> Arc<Self::Call<D::Input, D::Output, D::Error>> {
        Arc::new(move |i| d.plan().execute(Context::new(()), i))
    }
}

/// The union of two execution modes is async if either can suspend.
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
pub trait Unit: Clone + State {
    /// Payload, or tuple for multiple arguments.
    type Input: Data;
    /// Successful value.
    type Output: Data;
    /// Failures still possible in the body after recovery.
    type BodyError: Domain;
    /// Ordered alternatives introduced by fallible transformations.
    type Gates: crate::plugin::Gates<Combined<Self::BodyError>=Self::Error>;
    /// All domain failures visible at the call boundary.
    type Error: Domain;
    /// Synchronous or asynchronous execution.
    type Mode: Mode;
    /// Stable identity used for history and routing.
    fn id(&self) -> Arc<str>;
    #[doc(hidden)]
    fn identity(&self) -> String {
        std::any::type_name::<Self>().to_owned()
    }
    #[doc(hidden)]
    fn registrations(&self, _out: &mut Vec<PluginInfo>) {}
}

/// A unit that can execute with application state S.
///
/// Implementations can require particular capabilities on S. All children in a
/// pipeline must accept the same S.
pub trait Process<S: State>: Unit {
    /// Prepare one invocation including its selected plugin registrations.
    fn plan(&self) -> Plan<Self::Input, Self::Output, Self::BodyError, S, Self::Gates>;
}

/// Return type of a call to definition D.
pub type CallResult<D> =
    <<D as Unit>::Mode as Mode>::Return<Outcome<<D as Unit>::Output, <D as Unit>::Error>>;
type Callable<D> =
    <<D as Unit>::Mode as Mode>::Call<<D as Unit>::Input, <D as Unit>::Output, <D as Unit>::Error>;

/// Immutable, callable process. Cloning preserves identity.
///
/// Use [`Step::with_plugin`] to derive another definition. A requirement on
/// application state is checked when calling [`Step::run_with`].
pub struct Step<D: Unit> {
    #[doc(hidden)]
    pub definition: D,
    call: OnceLock<Arc<Callable<D>>>,
}

impl<D: Unit> Clone for Step<D> {
    fn clone(&self) -> Self {
        Self::new(self.definition.clone())
    }
}

impl<D: Unit> Step<D> {
    /// Wrap a custom definition without executing it.
    pub const fn new(definition: D) -> Self {
        Self {
            definition,
            call: OnceLock::new(),
        }
    }

    /// Stable definition identifier.
    pub fn id(&self) -> Arc<str> {
        self.definition.id()
    }

    /// List immutable plugin registrations in execution order.
    pub fn plugins(&self) -> Vec<PluginInfo> {
        let mut result = vec![];
        self.definition.registrations(&mut result);
        result
    }

    /// Derive a local version with a typed plugin. Ancestors stay unchanged.
    pub fn with_plugin<P: Attach<D>>(&self, plugin: P) -> Step<Decorated<D, P>> {
        Step::new(Decorated(self.definition.clone(), plugin))
    }

    /// Execute using a caller-supplied run context. Hooks and children share its state.
    pub fn run_with<S: State>(&self, ctx: &Context<S>, input: D::Input) -> CallResult<D>
    where
        D: Process<S>,
    {
        D::Mode::drive(self.definition.plan().execute(ctx.clone(), input))
    }

    /// Run on the context's executor and drain finalizers if the caller drops its future.
    /// A missing or stopped runtime returns an RT_EXECUTOR failure.
    pub fn supervised<S: State>(
        &self,
        ctx: &Context<S>,
        input: D::Input,
    ) -> BoxFuture<'static, Outcome<D::Output, D::Error>>
    where
        D: Process<S>,
    {
        self.definition
            .plan()
            .supervised()
            .execute(ctx.clone(), input)
    }

    /// Execute with a fresh context when no application state is required.
    pub fn run(&self, input: D::Input) -> CallResult<D>
    where
        D: Process<()>,
    {
        self.run_with(&Context::new(()), input)
    }
}

impl<D: Process<()>> Deref for Step<D> {
    type Target = Callable<D>;
    fn deref(&self) -> &Self::Target {
        self.call
            .get_or_init(|| D::Mode::callable(self.definition.clone()))
    }
}

/// Signature of a process created from a closure.
pub struct Function<I, O, E, M> {
    body: Arc<dyn Fn(I) -> BoxFuture<'static, Result<O, E>> + Send + Sync>,
    id: Arc<str>,
    identity: u64,
    mode: PhantomData<M>,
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
impl<I: Data, O: Data, E: Domain, M: Mode, S: State> Process<S> for Function<I, O, E, M> {
    fn plan(&self) -> Plan<I, O, E, S> {
        let body = self.body.clone();
        Plan::domain(self.id(), move |v, _| body(v))
    }
}
impl<I: Data, O: Data, E: Domain, M: Mode> Step<Function<I, O, E, M>> {
    /// Assign a stable identity before composing an anonymous function.
    pub fn named(self, name: impl Into<Arc<str>>) -> Self {
        Self::new(Function {
            id: name.into(),
            ..self.definition
        })
    }
}

fn function<I: Data, O: Data, E: Domain, M: Mode>(
    body: impl Fn(I) -> BoxFuture<'static, Result<O, E>> + Send + Sync + 'static,
) -> Step<Function<I, O, E, M>> {
    let identity = crate::context::unique();
    Step::new(Function {
        body: Arc::new(body),
        id: format!("step-{identity}").into(),
        identity,
        mode: PhantomData,
    })
}

/// Wrap an infallible synchronous function. Direct calls return a framework result.
pub fn step<I: Data, O: Data>(
    f: impl Fn(I) -> O + State,
) -> Step<Function<I, O, Infallible, Immediate>> {
    try_step(move |v| Ok(f(v)))
}

/// Wrap a synchronous function returning a typed result.
pub fn try_step<I: Data, O: Data, E: Domain>(
    f: impl Fn(I) -> Result<O, E> + State,
) -> Step<Function<I, O, E, Immediate>> {
    function(move |v| futures::future::ready(f(v)).boxed())
}

/// Wrap an asynchronous function returning a typed result.
pub fn async_step<I: Data, O: Data, E: Domain, F>(
    f: impl Fn(I) -> F + State,
) -> Step<Function<I, O, E, Async>>
where
    F: Future<Output = Result<O, E>> + Send + 'static,
{
    function(move |v| f(v).boxed())
}

#[cfg(test)]
mod unit_tests;
