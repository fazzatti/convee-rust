use super::*;
use crate::step::execution::Finalizer;

trait Input<I: Data, S: State>: Transform<I> {
    fn apply<O: Data, E: Domain, G: Gates>(
        &self,
        id: Arc<str>,
        p: Plan<I, O, E, S, G>,
    ) -> Plan<I, O, E, S, Self::Add<G>>;
}
trait Output<O: Data, S: State>: Transform<O> {
    fn apply<I: Data, E: Domain, G: Gates>(
        &self,
        id: Arc<str>,
        p: Plan<I, O, E, S, G>,
    ) -> Plan<I, O, E, S, Self::Add<G>>;
}

impl<I: Data, S: State> Input<I, S> for Empty {
    fn apply<O: Data, E: Domain, G: Gates>(
        &self,
        _: Arc<str>,
        p: Plan<I, O, E, S, G>,
    ) -> Plan<I, O, E, S, G> {
        p
    }
}

impl<I: Data, S: State, F: Fn(I) -> I + Data> Input<I, S> for Map<F> {
    fn apply<O: Data, E: Domain, G: Gates>(
        &self,
        id: Arc<str>,
        mut p: Plan<I, O, E, S, G>,
    ) -> Plan<I, O, E, S, G> {
        let f = self.0.clone();
        p.add_input_inline(id, false, move |v| crate::step::Payload::Owned(f(v.take())));
        p
    }
}
impl<I: Data, S: State, H: Domain, F: Fn(I) -> Result<I, H> + Data> Input<I, S> for Try<F> {
    fn apply<O: Data, E: Domain, G: Gates>(
        &self,
        id: Arc<str>,
        p: Plan<I, O, E, S, G>,
    ) -> Plan<I, O, E, S, crate::Either<H, G>> {
        let f = self.0.clone();
        p.try_input_inline(id, false, move |v| {
            f(v.take()).map(crate::step::Payload::Owned)
        })
    }
}
impl<
    I: Data,
    S: State,
    H: Domain,
    F: Fn(I, Context<S>) -> Fut + Data,
    Fut: Future<Output = Result<I, H>> + Send + 'static,
> Input<I, S> for Wait<F, H, I>
{
    fn apply<O: Data, E: Domain, G: Gates>(
        &self,
        id: Arc<str>,
        p: Plan<I, O, E, S, G>,
    ) -> Plan<I, O, E, S, crate::Either<H, G>> {
        p.try_input(id, self.0.clone())
    }
}

impl<O: Data, S: State> Output<O, S> for Empty {
    fn apply<I: Data, E: Domain, G: Gates>(
        &self,
        _: Arc<str>,
        p: Plan<I, O, E, S, G>,
    ) -> Plan<I, O, E, S, G> {
        p
    }
}

impl<O: Data, S: State, F: Fn(O) -> O + Data> Output<O, S> for Map<F> {
    fn apply<I: Data, E: Domain, G: Gates>(
        &self,
        id: Arc<str>,
        mut p: Plan<I, O, E, S, G>,
    ) -> Plan<I, O, E, S, G> {
        let f = self.0.clone();
        p.add_output_inline(id, false, move |v| crate::step::Payload::Owned(f(v.take())));
        p
    }
}
impl<O: Data, S: State, H: Domain, F: Fn(O) -> Result<O, H> + Data> Output<O, S> for Try<F> {
    fn apply<I: Data, E: Domain, G: Gates>(
        &self,
        id: Arc<str>,
        p: Plan<I, O, E, S, G>,
    ) -> Plan<I, O, E, S, crate::Either<H, G>> {
        let f = self.0.clone();
        p.try_output_inline(id, false, move |v| {
            f(v.take()).map(crate::step::Payload::Owned)
        })
    }
}
impl<
    O: Data,
    S: State,
    H: Domain,
    F: Fn(O, Context<S>) -> Fut + Data,
    Fut: Future<Output = Result<O, H>> + Send + 'static,
> Output<O, S> for Wait<F, H, O>
{
    fn apply<I: Data, E: Domain, G: Gates>(
        &self,
        id: Arc<str>,
        p: Plan<I, O, E, S, G>,
    ) -> Plan<I, O, E, S, crate::Either<H, G>> {
        p.try_output(id, self.0.clone())
    }
}
trait Finish<S: State> {
    fn finish(&self, id: &Arc<str>, hooks: &mut Vec<Finalizer<S>>);
}
impl<S: State> Finish<S> for Empty {
    fn finish(&self, _: &Arc<str>, _: &mut Vec<Finalizer<S>>) {}
}
impl<S: State, F: Fn() + Data> Finish<S> for Map<F> {
    fn finish(&self, id: &Arc<str>, hooks: &mut Vec<Finalizer<S>>) {
        let f = self.0.clone();
        hooks.push((
            id.clone(),
            Box::new(move |(), _| {
                async move {
                    f();
                    Ok(())
                }
                .boxed()
            }),
        ));
    }
}
impl<S: State, H: Domain, F: Fn(Context<S>) -> Result<(), H> + Data> Finish<S> for Try<F> {
    fn finish(&self, id: &Arc<str>, hooks: &mut Vec<Finalizer<S>>) {
        let f = self.0.clone();
        hooks.push((
            id.clone(),
            Box::new(move |(), c| async move { f(c.clone()).map_err(|e| c.failure(e)) }.boxed()),
        ));
    }
}
impl<S: State, H: Domain, F, Fut> Finish<S> for Await<F>
where
    F: Fn(Context<S>) -> Fut + Data,
    Fut: Future<Output = Result<(), H>> + Send + 'static,
{
    fn finish(&self, id: &Arc<str>, hooks: &mut Vec<Finalizer<S>>) {
        let f = self.0.clone();
        hooks.push((
            id.clone(),
            Box::new(move |(), c| {
                async move { f(c.clone()).await.map_err(|e| c.failure(e)) }.boxed()
            }),
        ));
    }
}

trait Handle<I: Data, O: Data, E: Domain, S: State>: ErrorSlot<I, O, E> {
    fn handle<G: Gates>(
        &self,
        id: &Arc<str>,
        plan: Plan<I, O, E, S, G>,
    ) -> Plan<I, O, Self::Out, S, G>;
}

impl<I: Data, O: Data, E: Domain, S: State> Handle<I, O, E, S> for Empty {
    fn handle<G: Gates>(&self, _: &Arc<str>, plan: Plan<I, O, E, S, G>) -> Plan<I, O, E, S, G> {
        plan
    }
}

/// Resolve a domain error while preserving framework and cleanup failures.
///
/// The callback receives only the domain payload. A successful result can resolve that
/// failure, but any pending cleanup diagnostics remain an error. The original frame trace
/// follows a replacement error.
pub async fn replace_async<O, E, N, F: Future<Output = Result<O, N>>>(
    error: ConveeError<E>,
    f: impl FnOnce(E) -> F,
) -> Outcome<O, N> {
    let ConveeError {
        cause,
        trace,
        cleanup,
    } = error;
    let cause = match cause {
        Some(Cause::Domain(e)) => {
            match crate::core::typed_recovery(f(e).await, !cleanup.is_empty()) {
                Ok(value) => return Ok(value),
                Err(next) => next.map(Cause::Domain),
            }
        }
        Some(Cause::Runtime(d)) => Some(Cause::Runtime(d)),
        None => None,
    };
    Err(ConveeError {
        cause,
        trace,
        cleanup,
    })
}

impl<I: Data, O: Data, E: Domain, N: Domain, S: State, F: Fn(E) -> Result<O, N> + Data>
    Handle<I, O, E, S> for Map<F>
{
    fn handle<G: Gates>(&self, id: &Arc<str>, plan: Plan<I, O, E, S, G>) -> Plan<I, O, N, S, G> {
        let f = self.0.clone();
        plan.recover(
            id.clone(),
            Box::new(move |(e, _), _| {
                async move { replace_async(e, |v| async move { f(v) }).await }.boxed()
            }),
        )
    }
}
impl<I: Data, O: Data, E: Domain, S: State, F: Fn(E) -> O + Data> Handle<I, O, E, S>
    for Fallback<F>
{
    fn handle<G: Gates>(
        &self,
        id: &Arc<str>,
        plan: Plan<I, O, E, S, G>,
    ) -> Plan<I, O, Infallible, S, G> {
        let f = self.0.clone();
        plan.recover(
            id.clone(),
            Box::new(move |(e, _), _| {
                async move { replace_async(e, |v| async move { Ok(f(v)) }).await }.boxed()
            }),
        )
    }
}
impl<I: Data, O: Data, E: Domain, N: Domain, S: State, F: Fn(E, &I) -> Result<O, N> + Data>
    Handle<I, O, E, S> for Inspect<F>
{
    fn handle<G: Gates>(&self, id: &Arc<str>, plan: Plan<I, O, E, S, G>) -> Plan<I, O, N, S, G> {
        let f = self.0.clone();
        plan.recover(
            id.clone(),
            Box::new(move |(e, i), _| {
                async move { replace_async(e, |v| async move { f(v, &i) }).await }.boxed()
            }),
        )
    }
}
impl<
    I: Data,
    O: Data,
    E: Domain,
    N: Domain,
    S: State,
    F: Fn(ConveeError<E>, &I) -> Outcome<O, N> + Data,
> Handle<I, O, E, S> for Try<F>
{
    fn handle<G: Gates>(&self, id: &Arc<str>, plan: Plan<I, O, E, S, G>) -> Plan<I, O, N, S, G> {
        let f = self.0.clone();
        plan.recover(
            id.clone(),
            Box::new(move |(e, i), _| async move { f(e, &i) }.boxed()),
        )
    }
}
impl<I: Data, O: Data, E: Domain, N: Domain, S: State, F, Fut> Handle<I, O, E, S> for Await<F>
where
    F: Fn(ConveeError<E>, Arc<I>) -> Fut + Data,
    Fut: Future<Output = Outcome<O, N>> + Send + 'static,
{
    fn handle<G: Gates>(&self, id: &Arc<str>, plan: Plan<I, O, E, S, G>) -> Plan<I, O, N, S, G> {
        let f = self.0.clone();
        plan.recover(id.clone(), Box::new(move |(e, i), _| f(e, i).boxed()))
    }
}
impl<I: Data, O: Data, E: Domain, N: Domain, S: State, F, Fut> Handle<I, O, E, S>
    for Scoped<F, S, Async>
where
    F: Fn(ConveeError<E>, Arc<I>, Context<S>) -> Fut + Data,
    Fut: Future<Output = Outcome<O, N>> + Send + 'static,
{
    fn handle<G: Gates>(&self, id: &Arc<str>, plan: Plan<I, O, E, S, G>) -> Plan<I, O, N, S, G> {
        let f = self.0.clone();
        plan.recover(id.clone(), Box::new(move |(e, i), c| f(e, i, c).boxed()))
    }
}

impl<U: Unit, S: State, A, B, C, D> Install<U, S> for Plugin<A, B, C, D>
where
    A: Transform<U::Input> + Compatible<U::Mode> + Input<U::Input, S>,
    B: Transform<U::Output> + Compatible<U::Mode> + Output<U::Output, S>,
    C: Handle<U::Input, U::Output, U::BodyError, S> + Compatible<U::Mode>,
    D: Compatible<U::Mode> + Finish<S>,
    Self: NonEmpty,
{
    fn install(
        &self,
        plan: Plan<U::Input, U::Output, U::BodyError, S, U::Gates>,
    ) -> Plan<U::Input, U::Output, Self::BodyError, S, Self::Gates> {
        let plan = self.input.apply(self.id.clone(), plan);
        let mut plan = self.output.apply(self.id.clone(), plan);
        self.finally.finish(&self.id, &mut plan.finally);
        self.error.handle(&self.id, plan)
    }
}

impl<I: Data, S: State, F: Fn(I, &Context<S>) -> I + Data> Input<I, S> for Scoped<F, S> {
    fn apply<O: Data, E: Domain, G: Gates>(
        &self,
        id: Arc<str>,
        mut p: Plan<I, O, E, S, G>,
    ) -> Plan<I, O, E, S, G> {
        let f = self.0.clone();
        p.add_input(id, move |i, c| async move { f(i, &c) });
        p
    }
}

impl<O: Data, S: State, F: Fn(O, &Context<S>) -> O + Data> Output<O, S> for Scoped<F, S> {
    fn apply<I: Data, E: Domain, G: Gates>(
        &self,
        id: Arc<str>,
        mut p: Plan<I, O, E, S, G>,
    ) -> Plan<I, O, E, S, G> {
        let f = self.0.clone();
        p.add_output(id, move |o, c| async move { f(o, &c) });
        p
    }
}

impl<
    I: Data,
    O: Data,
    E: Domain,
    N: Domain,
    S: State,
    F: Fn(E, &I, &Context<S>) -> Result<O, N> + Data,
> Handle<I, O, E, S> for Scoped<F, S>
{
    fn handle<G: Gates>(&self, id: &Arc<str>, p: Plan<I, O, E, S, G>) -> Plan<I, O, N, S, G> {
        let f = self.0.clone();
        p.recover(
            id.clone(),
            Box::new(move |(e, i), c| {
                async move { replace_async(e, |err| async move { f(err, &i, &c) }).await }.boxed()
            }),
        )
    }
}

impl<S: State, F: Fn(&Context<S>) + Data> Finish<S> for Scoped<F, S> {
    fn finish(&self, id: &Arc<str>, hooks: &mut Vec<Finalizer<S>>) {
        let f = self.0.clone();
        hooks.push((
            id.clone(),
            Box::new(move |(), c| {
                async move {
                    f(&c);
                    Ok(())
                }
                .boxed()
            }),
        ));
    }
}

impl<I: Data, S: State, F: Fn(&I) + Data> Input<I, S> for Inspect<F> {
    fn apply<O: Data, E: Domain, G: Gates>(
        &self,
        id: Arc<str>,
        mut p: Plan<I, O, E, S, G>,
    ) -> Plan<I, O, E, S, G> {
        let f = self.0.clone();
        p.add_input_inline(id, true, move |v| {
            f(v.view());
            v
        });
        p
    }
}

impl<I: Data, S: State, F: Fn(&mut I) + Data> Input<I, S> for Edit<F> {
    fn apply<O: Data, E: Domain, G: Gates>(
        &self,
        id: Arc<str>,
        mut p: Plan<I, O, E, S, G>,
    ) -> Plan<I, O, E, S, G> {
        let f = self.0.clone();
        p.add_input_inline(id, true, move |mut v| {
            f(v.edit());
            v
        });
        p
    }
}

impl<O: Data, S: State, F: Fn(&O) + Data> Output<O, S> for Inspect<F> {
    fn apply<I: Data, E: Domain, G: Gates>(
        &self,
        id: Arc<str>,
        mut p: Plan<I, O, E, S, G>,
    ) -> Plan<I, O, E, S, G> {
        let f = self.0.clone();
        p.add_output_inline(id, true, move |v| {
            f(v.view());
            v
        });
        p
    }
}

impl<O: Data, S: State, F: Fn(&mut O) + Data> Output<O, S> for Edit<F> {
    fn apply<I: Data, E: Domain, G: Gates>(
        &self,
        id: Arc<str>,
        mut p: Plan<I, O, E, S, G>,
    ) -> Plan<I, O, E, S, G> {
        let f = self.0.clone();
        p.add_output_inline(id, true, move |mut v| {
            f(v.edit());
            v
        });
        p
    }
}
