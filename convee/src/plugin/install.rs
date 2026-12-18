use super::*;
use crate::step::execution::{Finalizer, Transform as Operation};

pub(super) trait Apply<T: Data, S: State> {
    fn apply(&self, id: &Arc<str>, hooks: &mut Vec<Operation<T, S>>);
}
impl<T: Data, S: State> Apply<T, S> for Empty {
    fn apply(&self, _: &Arc<str>, _: &mut Vec<Operation<T, S>>) {}
}
impl<T: Data, S: State, F: Fn(T) -> T + Data> Apply<T, S> for Map<F> {
    fn apply(&self, id: &Arc<str>, hooks: &mut Vec<Operation<T, S>>) {
        let f = self.0.clone();
        hooks.push((
            id.clone(),
            Box::new(move |v, _| async move { Ok(f(v)) }.boxed()),
        ));
    }
}
impl<T: Data, S: State, H: Domain, F: Fn(T) -> Result<T, H> + Data> Apply<T, S> for Try<F> {
    fn apply(&self, id: &Arc<str>, hooks: &mut Vec<Operation<T, S>>) {
        let f = self.0.clone();
        hooks.push((
            id.clone(),
            Box::new(move |v, c| {
                async move { f(v).map_err(|e| Diagnostic::new("PLG_HOOK", e, c.frame)) }.boxed()
            }),
        ));
    }
}
impl<T: Data, S: State, H: Domain, F, Fut> Apply<T, S> for Await<F>
where
    F: Fn(T, Context<S>) -> Fut + Data,
    Fut: Future<Output = Result<T, H>> + Send + 'static,
{
    fn apply(&self, id: &Arc<str>, hooks: &mut Vec<Operation<T, S>>) {
        let f = self.0.clone();
        hooks.push((
            id.clone(),
            Box::new(move |v, c| {
                async move {
                    f(v, c.clone())
                        .await
                        .map_err(|e| Diagnostic::new("PLG_HOOK", e, c.frame))
                }
                .boxed()
            }),
        ));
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
            Box::new(move |(), c| {
                async move { f(c.clone()).map_err(|e| Diagnostic::new("PLG_FINALLY", e, c.frame)) }
                    .boxed()
            }),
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
                async move {
                    f(c.clone())
                        .await
                        .map_err(|e| Diagnostic::new("PLG_FINALLY", e, c.frame))
                }
                .boxed()
            }),
        ));
    }
}

trait Handle<I: Data, O: Data, E: Domain, S: State>: ErrorSlot<I, O, E> {
    fn handle(&self, id: &Arc<str>, plan: Plan<I, O, E, S>) -> Plan<I, O, Self::Out, S>;
}

impl<I: Data, O: Data, E: Domain, S: State> Handle<I, O, E, S> for Empty {
    fn handle(&self, _: &Arc<str>, plan: Plan<I, O, E, S>) -> Plan<I, O, E, S> {
        plan
    }
}

/// Resolve a domain error while preserving framework and cleanup failures.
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
        Some(Cause::Domain(e)) => match f(e).await {
            Ok(v) if cleanup.is_empty() => return Ok(v),
            Ok(_) => None,
            Err(next) => Some(Cause::Domain(next)),
        },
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
    fn handle(&self, id: &Arc<str>, plan: Plan<I, O, E, S>) -> Plan<I, O, N, S> {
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
    fn handle(&self, id: &Arc<str>, plan: Plan<I, O, E, S>) -> Plan<I, O, Infallible, S> {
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
    fn handle(&self, id: &Arc<str>, plan: Plan<I, O, E, S>) -> Plan<I, O, N, S> {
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
    fn handle(&self, id: &Arc<str>, plan: Plan<I, O, E, S>) -> Plan<I, O, N, S> {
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
    fn handle(&self, id: &Arc<str>, plan: Plan<I, O, E, S>) -> Plan<I, O, N, S> {
        let f = self.0.clone();
        plan.recover(id.clone(), Box::new(move |(e, i), _| f(e, i).boxed()))
    }
}
impl<U: Unit, S: State, A, B, C, D> Install<U, S> for Plugin<A, B, C, D>
where
    A: Transform<U::Input> + Compatible<U::Mode> + Apply<U::Input, S>,
    B: Transform<U::Output> + Compatible<U::Mode> + Apply<U::Output, S>,
    C: Handle<U::Input, U::Output, U::Error, S> + Compatible<U::Mode>,
    D: Compatible<U::Mode> + Finish<S>,
    Self: NonEmpty,
{
    fn install(
        &self,
        mut plan: Plan<U::Input, U::Output, U::Error, S>,
    ) -> Plan<U::Input, U::Output, Self::Error, S> {
        self.input.apply(&self.id, &mut plan.inputs);
        self.output.apply(&self.id, &mut plan.outputs);
        self.finally.finish(&self.id, &mut plan.finally);
        self.error.handle(&self.id, plan)
    }
}
