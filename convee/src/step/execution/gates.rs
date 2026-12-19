//! Typed input and output gates. Both phases keep the same ownership,
//! hook ordering, fault attribution and error widening rules.
use super::{Hook, Plan, guarded_frame};
use crate::core::exposure;
use crate::plugin::Gates;
use crate::step::Payload;
use crate::{Context, ConveeError, Data, Domain, Either, Outcome, Phase, State};
use futures::FutureExt;
use std::sync::Arc;

type Check<T, G> = Box<dyn FnOnce(Payload<T>) -> Result<Payload<T>, G> + Send>;
enum TransformHook<T, S, G> {
    Inline(Box<dyn FnOnce(Payload<T>) -> Payload<T> + Send>),
    Check(Check<T, G>),
    Deferred(Hook<Payload<T>, Result<Payload<T>, G>, S>),
}
pub(crate) struct Transform<T, S, G> {
    id: Arc<str>,
    borrows: bool,
    pub(super) live: bool,
    hook: TransformHook<T, S, G>,
}

// Use the same conversion rules at both gates. `borrows` describes ownership
// of the incoming value. `live` is independent and describes context access.
impl<T: Data, S: State, G: Gates> Transform<T, S, G> {
    fn inline(
        id: Arc<str>,
        borrows: bool,
        f: impl FnOnce(Payload<T>) -> Payload<T> + Send + 'static,
    ) -> Self {
        Self {
            id,
            borrows,
            live: false,
            hook: TransformHook::Inline(Box::new(f)),
        }
    }

    fn deferred<F: Future<Output = Result<Payload<T>, G>> + Send + 'static>(
        id: Arc<str>,
        borrows: bool,
        live: bool,
        hook: impl FnOnce(Payload<T>, Context<S>) -> F + Send + 'static,
    ) -> Self {
        Self {
            id,
            borrows,
            live,
            hook: TransformHook::Deferred(Box::new(move |v, c| hook(v, c).boxed())),
        }
    }

    fn owned<F: Future<Output = T> + Send + 'static>(
        id: Arc<str>,
        hook: impl FnOnce(T, Context<S>) -> F + Send + 'static,
    ) -> Self {
        Self::deferred(id, false, true, move |v, c| async move {
            Ok(Payload::Owned(hook(v.take(), c).await))
        })
    }

    fn payload<F: Future<Output = Payload<T>> + Send + 'static>(
        id: Arc<str>,
        borrows: bool,
        live: bool,
        hook: impl FnOnce(Payload<T>, Context<S>) -> F + Send + 'static,
    ) -> Self {
        Self::deferred(id, borrows, live, move |v, c| async move {
            Ok(hook(v, c).await)
        })
    }
}

impl<T: Data, S: State, H: Domain, G: Gates> Transform<T, S, Either<H, G>> {
    fn check(
        id: Arc<str>,
        borrows: bool,
        f: impl FnOnce(Payload<T>) -> Result<Payload<T>, H> + Send + 'static,
    ) -> Self {
        Self {
            id,
            borrows,
            live: false,
            hook: TransformHook::Check(Box::new(move |v| f(v).map_err(Either::Left))),
        }
    }

    fn try_owned<F: Future<Output = Result<T, H>> + Send + 'static>(
        id: Arc<str>,
        hook: impl FnOnce(T, Context<S>) -> F + Send + 'static,
    ) -> Self {
        Self::try_payload(id, false, true, move |v, c| async move {
            hook(v.take(), c).await.map(Payload::Owned)
        })
    }

    fn try_payload<F: Future<Output = Result<Payload<T>, H>> + Send + 'static>(
        id: Arc<str>,
        borrows: bool,
        live: bool,
        hook: impl FnOnce(Payload<T>, Context<S>) -> F + Send + 'static,
    ) -> Self {
        Self::deferred(id, borrows, live, move |v, c| async move {
            hook(v, c).await.map_err(Either::Left)
        })
    }
}

fn widen<T: Data, S: State, H: Domain, G: Gates>(
    hooks: Vec<Transform<T, S, G>>,
) -> Vec<Transform<T, S, Either<H, G>>> {
    hooks
        .into_iter()
        .map(|item| Transform {
            id: item.id,
            borrows: item.borrows,
            live: item.live,
            hook: match item.hook {
                TransformHook::Inline(f) => TransformHook::Inline(f),
                TransformHook::Check(f) => {
                    TransformHook::Check(Box::new(move |v| f(v).map_err(Either::Right)))
                }
                TransformHook::Deferred(f) => TransformHook::Deferred(Box::new(move |v, c| {
                    async move { f(v, c).await.map_err(Either::Right) }.boxed()
                })),
            },
        })
        .collect()
}

impl<I: Data, O: Data, E: Domain, S: State, G: Gates> Plan<I, O, E, S, G> {
    fn widen<H: Domain>(self) -> Plan<I, O, E, S, Either<H, G>> {
        Plan {
            inputs: widen(self.inputs),
            outputs: widen(self.outputs),
            finally: self.finally,
            access: self.access,
            borrows: self.borrows,
            enter: self.enter,
            release: self.release,
            kind: self.kind,
            supervised: self.supervised,
            invalid: self.invalid,
            body: self.body,
            id: self.id,
        }
    }

    /// Register an infallible input transformation.
    ///
    /// The callback receives the current input and hook context. Its future supplies the
    /// replacement input. An unwinding panic stops the phase and enters cleanup.
    pub fn add_input<F: Future<Output = I> + Send + 'static>(
        &mut self,
        id: Arc<str>,
        hook: impl FnOnce(I, Context<S>) -> F + Send + 'static,
    ) {
        self.inputs.push(Transform::owned(id, hook));
    }

    #[doc(hidden)]
    pub fn add_input_inline(
        &mut self,
        id: Arc<str>,
        borrows: bool,
        f: impl FnOnce(Payload<I>) -> Payload<I> + Send + 'static,
    ) {
        self.inputs.push(Transform::inline(id, borrows, f));
    }

    #[doc(hidden)]
    pub fn add_input_payload<F: Future<Output = Payload<I>> + Send + 'static>(
        &mut self,
        id: Arc<str>,
        borrows: bool,
        live: bool,
        hook: impl FnOnce(Payload<I>, Context<S>) -> F + Send + 'static,
    ) {
        self.inputs
            .push(Transform::payload(id, borrows, live, hook));
    }

    /// Register an infallible output transformation.
    ///
    /// The callback receives a successful or recovered output and hook context. Its future
    /// supplies the value for the next output transformation or the caller.
    pub fn add_output<F: Future<Output = O> + Send + 'static>(
        &mut self,
        id: Arc<str>,
        hook: impl FnOnce(O, Context<S>) -> F + Send + 'static,
    ) {
        self.outputs.push(Transform::owned(id, hook));
    }

    #[doc(hidden)]
    pub fn add_output_inline(
        &mut self,
        id: Arc<str>,
        borrows: bool,
        f: impl FnOnce(Payload<O>) -> Payload<O> + Send + 'static,
    ) {
        self.outputs.push(Transform::inline(id, borrows, f));
    }

    #[doc(hidden)]
    pub fn add_output_payload<F: Future<Output = Payload<O>> + Send + 'static>(
        &mut self,
        id: Arc<str>,
        borrows: bool,
        live: bool,
        hook: impl FnOnce(Payload<O>, Context<S>) -> F + Send + 'static,
    ) {
        self.outputs
            .push(Transform::payload(id, borrows, live, hook));
    }

    /// Register a fallible input transformation.
    ///
    /// The callback receives the effective input and context. Its rejection adds a typed
    /// gate alternative and bypasses body recovery. All finalizers still run.
    pub fn try_input<H: Domain, F: Future<Output = Result<I, H>> + Send + 'static>(
        self,
        id: Arc<str>,
        hook: impl FnOnce(I, Context<S>) -> F + Send + 'static,
    ) -> Plan<I, O, E, S, Either<H, G>> {
        let mut p = self.widen();
        p.inputs.push(Transform::try_owned(id, hook));
        p
    }

    #[doc(hidden)]
    pub fn try_input_inline<H: Domain>(
        self,
        id: Arc<str>,
        borrows: bool,
        f: impl FnOnce(Payload<I>) -> Result<Payload<I>, H> + Send + 'static,
    ) -> Plan<I, O, E, S, Either<H, G>> {
        let mut p = self.widen();
        p.inputs.push(Transform::check(id, borrows, f));
        p
    }

    #[doc(hidden)]
    pub fn try_input_payload<
        H: Domain,
        F: Future<Output = Result<Payload<I>, H>> + Send + 'static,
    >(
        self,
        id: Arc<str>,
        borrows: bool,
        live: bool,
        hook: impl FnOnce(Payload<I>, Context<S>) -> F + Send + 'static,
    ) -> Plan<I, O, E, S, Either<H, G>> {
        let mut p = self.widen();
        p.inputs
            .push(Transform::try_payload(id, borrows, live, hook));
        p
    }

    /// Register a fallible output transformation.
    ///
    /// The returned plan includes the new gate error type. If the callback rejects an
    /// output, later output handlers are skipped and cleanup still runs.
    pub fn try_output<H: Domain, F: Future<Output = Result<O, H>> + Send + 'static>(
        self,
        id: Arc<str>,
        hook: impl FnOnce(O, Context<S>) -> F + Send + 'static,
    ) -> Plan<I, O, E, S, Either<H, G>> {
        let mut p = self.widen();
        p.outputs.push(Transform::try_owned(id, hook));
        p
    }

    #[doc(hidden)]
    pub fn try_output_inline<H: Domain>(
        self,
        id: Arc<str>,
        borrows: bool,
        f: impl FnOnce(Payload<O>) -> Result<Payload<O>, H> + Send + 'static,
    ) -> Plan<I, O, E, S, Either<H, G>> {
        let mut p = self.widen();
        p.outputs.push(Transform::check(id, borrows, f));
        p
    }

    #[doc(hidden)]
    pub fn try_output_payload<
        H: Domain,
        F: Future<Output = Result<Payload<O>, H>> + Send + 'static,
    >(
        self,
        id: Arc<str>,
        borrows: bool,
        live: bool,
        hook: impl FnOnce(Payload<O>, Context<S>) -> F + Send + 'static,
    ) -> Plan<I, O, E, S, Either<H, G>> {
        let mut p = self.widen();
        p.outputs
            .push(Transform::try_payload(id, borrows, live, hook));
        p
    }
}

fn save_hook<S, T, E: Domain>(ctx: &Context<S>, frame: crate::Frame, result: &Outcome<T, E>) {
    let failure = result
        .as_ref()
        .err()
        .map(|e| crate::error::bounded(format_args!("{}", e)));
    ctx.finish_frame(frame, failure);
}

pub(super) async fn transform<T: Data, S: State, E: Domain, G: Gates>(
    ctx: &Context<S>,
    phase: Phase,
    mut value: Payload<T>,
    hooks: Vec<Transform<T, S, G>>,
    record: bool,
    borrows: bool,
    history: bool,
) -> Outcome<Payload<T>, G::Combined<E>> {
    for Transform {
        id, borrows, hook, ..
    } in hooks
    {
        value = value.record(ctx, phase, exposure(record, borrows));
        let frame = ctx.hook_frame(&id, phase);
        let call = async {
            match hook {
                TransformHook::Inline(f) => Ok(f(value)),
                TransformHook::Check(f) => f(value),
                TransformHook::Deferred(f) => {
                    let scope = ctx.hook_context(frame.clone());
                    let _guard = scope.scope();
                    f(value, scope.clone()).await
                }
            }
        };
        let result = guarded_frame(&frame, call)
            .await
            .map_err(ConveeError::fault)
            .and_then(|r| {
                r.map_err(|e| ConveeError::application(G::combine(Err(e)), frame.clone()))
            });
        if history {
            save_hook(ctx, frame, &result);
        }
        value = result?;
    }
    Ok(value.record(ctx, phase, exposure(record, borrows)))
}
