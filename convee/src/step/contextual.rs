//! Ordinary closures with an explicit state requirement and live invocation scope.
use super::*;

/// A closure whose declared state type must match the calling context.
/// Each invocation receives an independent scope within that shared run.
///
/// The caller supplies `Context<S>` through `run_with`. A context of a different type fails
/// to compile even when the value passed to the body has the right type.
pub struct Contextual<I, O, E, S, M> {
    body: Callback<(I, Context<S>), O, E>,
    id: Arc<str>,
    identity: u64,
    mode: PhantomData<M>,
}
impl<I, O, E, S, M> Clone for Contextual<I, O, E, S, M> {
    fn clone(&self) -> Self {
        Self {
            body: self.body.clone(),
            id: self.id.clone(),
            identity: self.identity,
            mode: PhantomData,
        }
    }
}
impl<I: Data, O: Data, E: Domain, S: State, M: Mode> Unit for Contextual<I, O, E, S, M> {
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
impl<I: Data, O: Data, E: Domain, S: State, M: Mode> Base for Contextual<I, O, E, S, M> {}
impl<I: Data, O: Data, E: Domain, S: State, M: Mode> Process<S> for Contextual<I, O, E, S, M> {
    fn plan(&self) -> Plan<I, O, E, S> {
        self.body.context_plan(self.id())
    }
}

impl<I: Data, O: Data, E: Domain, S: State> Callback<(I, Context<S>), O, E> {
    fn context_plan(&self, id: Arc<str>) -> Plan<I, O, E, S> {
        match self.clone() {
            Callback::Immediate(f) => {
                Plan::domain(id, move |v, ctx| std::future::ready(f((v, ctx))))
            }
            Callback::Async(f) => Plan::domain(id, move |v, ctx| f((v, ctx))),
        }
    }
}
impl<I: Data, O: Data, E: Domain, S: State, M: Mode> Step<Contextual<I, O, E, S, M>> {
    /// Assign a stable ID for history and repeated invocations of this closure.
    ///
    /// The returned definition keeps the original context requirement and body. Clones made
    /// before this call keep their old name.
    pub fn named(self, name: impl Into<Arc<str>>) -> Self {
        Self::new(Contextual {
            id: name.into(),
            ..self.definition
        })
    }
}
fn contextual<I: Data, O: Data, E: Domain, S: State, M: Mode>(
    body: Callback<(I, Context<S>), O, E>,
) -> Step<Contextual<I, O, E, S, M>> {
    let identity = crate::context::unique();
    Step::new(Contextual {
        body,
        id: format!("step-{identity}").into(),
        identity,
        mode: PhantomData,
    })
}

/// Use a synchronous closure that accesses the current invocation. The
/// caller supplies a matching Context through run_with. A panic is reported
/// as a runtime error and still goes through finalization.
///
/// The closure takes `I` and `&Context<S>` and returns `O`. The resulting step has no
/// domain error. A panic that unwinds through the callback becomes `RT_PANIC`.
pub fn step_with<I: Data, O: Data, S: State>(
    f: impl Fn(I, &Context<S>) -> O + State,
) -> Step<Contextual<I, O, Infallible, S, Immediate>> {
    try_step_with(move |v, ctx| Ok(f(v, ctx)))
}

/// Pass a borrowed context to a fallible synchronous closure. The error
/// branch enters recovery before it reaches the caller.
///
/// The callback receives an owned input and `&Context<S>` and returns `Result<O, E>`.
/// Inspect `domain()` for an unrecovered `E` and `cleanup` for finalizer errors.
pub fn try_step_with<I: Data, O: Data, E: Domain, S: State>(
    f: impl Fn(I, &Context<S>) -> Result<O, E> + State,
) -> Step<Contextual<I, O, E, S, Immediate>> {
    contextual(Callback::Immediate(Arc::new(move |(v, ctx)| f(v, &ctx))))
}

/// Move a scoped context into an asynchronous body. The closure can await
/// cancellation and use invocation state without borrowing the parent future.
/// A returned error enters this step's recovery lane.
///
/// A callback accepts `I` and `Context<S>` and returns a future resolving to `Result<O,
/// E>`. The caller can await the step directly with empty state or supply a context through
/// `run_with`.
pub fn async_step_with<I: Data, O: Data, E: Domain, S: State, F>(
    f: impl Fn(I, Context<S>) -> F + State,
) -> Step<Contextual<I, O, E, S, Async>>
where
    F: Future<Output = Result<O, E>> + Send + 'static,
{
    contextual(Callback::Async(Arc::new(move |(v, ctx)| f(v, ctx).boxed())))
}
