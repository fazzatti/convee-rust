//! One driver for synchronous, asynchronous, nested and recovered invocations.
use super::{
    Data, Payload, Process, State,
    value::{Delivery, Forward, Return, Share},
};
use crate::core::{Access, exposure};
use crate::{Cause, Context, ConveeError, Diagnostic, Domain, Outcome, Phase};
use crate::{Either, plugin::Gates};
use futures::{FutureExt, future::BoxFuture};
use std::{
    any::Any,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::Arc,
};

pub(crate) type Hook<I, O, S> = Box<dyn FnOnce(I, Context<S>) -> BoxFuture<'static, O> + Send>;
type Check<T, G> = Box<dyn FnOnce(Payload<T>) -> Result<Payload<T>, G> + Send>;
enum TransformHook<T, S, G> {
    Inline(Box<dyn FnOnce(Payload<T>) -> Payload<T> + Send>),
    Check(Check<T, G>),
    Deferred(Hook<Payload<T>, Result<Payload<T>, G>, S>),
}
pub(crate) struct Transform<T, S, G> {
    id: Arc<str>,
    borrows: bool,
    live: bool,
    hook: TransformHook<T, S, G>,
}
pub(crate) struct Finalizer<S> {
    id: Arc<str>,
    live: bool,
    hook: Hook<(), Result<(), Diagnostic>, S>,
}

impl<S> Finalizer<S> {
    pub(crate) fn new(
        id: Arc<str>,
        live: bool,
        hook: Hook<(), Result<(), Diagnostic>, S>,
    ) -> Self {
        Self { id, live, hook }
    }
}
type Release<S> = Hook<(), Result<(), Diagnostic>, S>;
type Admission<S> = Box<dyn FnOnce(&Context<S>) + Send>;
type RecoveryHook<I, O, E, N, S> = Hook<(ConveeError<E>, Arc<I>), Outcome<O, N>, S>;
type Body<I, O, E, S> = Box<
    dyn for<'a> FnOnce(Payload<I>, &'a Context<S>) -> BoxFuture<'a, Outcome<Payload<O>, E>> + Send,
>;

/// A single invocation's private lifecycle. The runtime consumes the plan exactly once.
///
/// A custom `Process` supplies a new plan for each input. The plan owns the callbacks
/// needed by its caller. Prefer the public step and plugin builders for ordinary use.
#[doc(hidden)]
pub struct Plan<I, O, E, S, G = std::convert::Infallible> {
    pub(crate) inputs: Vec<Transform<I, S, G>>,
    pub(crate) outputs: Vec<Transform<O, S, G>>,
    pub(crate) finally: Vec<Finalizer<S>>,
    // Includes recovery. Other hook lists are checked after composition.
    pub(crate) access: Access,
    borrows: bool,
    enter: Option<Admission<S>>,
    release: Option<Release<S>>,
    pub(crate) kind: crate::FrameKind,
    pub(crate) supervised: bool,
    pub(crate) invalid: Option<Arc<str>>,
    body: Body<I, O, E, S>,
    pub(crate) id: Arc<str>,
}

pub(crate) fn guarded<T, S>(
    ctx: &Context<S>,
    f: impl Future<Output = T>,
) -> impl Future<Output = Result<T, Diagnostic>> {
    guarded_frame(&ctx.frame, f)
}

fn guarded_frame<T>(
    frame: &crate::Frame,
    f: impl Future<Output = T>,
) -> impl Future<Output = Result<T, Diagnostic>> {
    AssertUnwindSafe(f)
        .catch_unwind()
        .map(move |result| result.map_err(|payload| panic_fault(frame, payload)))
}

fn panic_fault(frame: &crate::Frame, payload: Box<dyn Any + Send>) -> Diagnostic {
    let message = payload
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| payload.downcast_ref::<&str>().map(|s| s.to_string()))
        .unwrap_or_else(|| "non-string panic".into());
    Diagnostic::new("RT_PANIC", message, frame.clone())
}

pub(crate) enum Entry {
    // Only the call operator and run() create a context with no external handle.
    Fresh,
    Root,
    Supervised,
    Child,
}

// Capture exactly once at invocation, before handing a plan to another task.
// A custom definition or plugin installation can unwind here, before any
// lifecycle exists. Record that failure without running a partial hook list.
pub(crate) fn prepare<S: State, D: Process<S>>(
    definition: &D,
    input: D::Input,
    entry: Entry,
) -> impl FnOnce(Context<S>) -> BoxFuture<'static, Outcome<D::Output, D::Error>> + Send + 'static {
    prepare_value::<S, D, Return>(definition, Payload::Owned(input), entry)
}

fn prepare_value<S: State, D: Process<S>, R: Delivery<D::Output>>(
    definition: &D,
    input: Payload<D::Input>,
    entry: Entry,
) -> impl FnOnce(Context<S>) -> BoxFuture<'static, Outcome<R::Output, D::Error>> + Send + 'static {
    let plan = catch_unwind(AssertUnwindSafe(|| {
        let mut plan = definition.plan();
        plan.kind = D::KIND;
        plan
    }))
    .map_err(|payload| {
        let id = catch_unwind(AssertUnwindSafe(|| definition.id()))
            .unwrap_or_else(|_| Arc::from("<unknown>"));
        (id, payload)
    });
    move |ctx| match plan {
        Ok(plan) => match entry {
            Entry::Supervised => plan.supervised().drive::<R>(ctx, input, Entry::Root),
            _ => plan.drive::<R>(ctx, input, entry),
        },
        Err((id, payload)) => async move {
            let frame = ctx.enter(id, D::KIND);
            let _scope = frame.scope();
            let fault = panic_fault(&frame.frame, payload);
            frame.finish(Some(fault.to_string()));
            Err(ConveeError::fault(fault))
        }
        .boxed(),
    }
}

pub(super) fn shared<S: State, D: Process<S>>(
    definition: &D,
    ctx: Context<S>,
    input: Arc<D::Input>,
    entry: Entry,
) -> BoxFuture<'static, Outcome<Arc<D::Output>, D::Error>> {
    prepare_value::<S, D, Share>(definition, Payload::Shared(input), entry)(ctx)
}

pub(crate) fn child<S: State, D: Process<S>>(
    definition: &D,
    ctx: Context<S>,
    input: Payload<D::Input>,
) -> BoxFuture<'static, Outcome<D::Output, D::Error>> {
    prepare_value::<S, D, Return>(definition, input, Entry::Child)(ctx)
}

pub(crate) fn forward<S: State, D: Process<S>>(
    definition: &D,
    ctx: Context<S>,
    input: Payload<D::Input>,
) -> BoxFuture<'static, Outcome<Payload<D::Output>, D::Error>> {
    prepare_value::<S, D, Forward>(definition, input, Entry::Child)(ctx)
}

impl<I: Data, O: Data, E: Domain, S: State> Plan<I, O, E, S> {
    /// Build a plan for a callback with no access to its invocation context.
    ///
    /// The callback takes the effective input and returns a value or domain error.
    /// Without hooks, the driver only copies payloads selected for history.
    pub fn function<F: Future<Output = Result<O, E>> + Send + 'static>(
        id: impl Into<Arc<str>>,
        f: impl FnOnce(I) -> F + Send + 'static,
    ) -> Self {
        let mut plan = Self::build(
            id,
            false,
            move |input, _| f(input.take()),
            Self::application,
        );
        plan.access = Access::None;
        plan
    }

    /// Build a plan for a fallible application callback.
    ///
    /// The callback receives the effective input and the current context. Its future
    /// returns a value or an error that the driver associates with this invocation.
    pub fn domain<F: Future<Output = Result<O, E>> + Send + 'static>(
        id: impl Into<Arc<str>>,
        f: impl FnOnce(I, Context<S>) -> F + Send + 'static,
    ) -> Self {
        Self::transport(id, false, move |v, c| f(v.take(), c))
    }

    pub(crate) fn transport<F: Future<Output = Result<O, E>> + Send + 'static>(
        id: impl Into<Arc<str>>,
        borrows: bool,
        f: impl FnOnce(Payload<I>, Context<S>) -> F + Send + 'static,
    ) -> Self {
        Self::build(id, borrows, move |v, c| f(v, c.clone()), Self::application)
    }

    fn application(result: Result<O, E>, ctx: &Context<S>) -> Outcome<Payload<O>, E> {
        Self::checked(result.map(Payload::Owned), ctx)
    }

    fn checked(result: Result<Payload<O>, E>, ctx: &Context<S>) -> Outcome<Payload<O>, E> {
        result.map_err(|e| ConveeError::application(e, ctx.frame.clone()))
    }

    #[doc(hidden)]
    pub fn borrowed<F: Future<Output = Result<Payload<O>, E>> + Send + 'static>(
        id: impl Into<Arc<str>>,
        f: impl FnOnce(Payload<I>) -> F + Send + 'static,
    ) -> Self {
        Self {
            access: Access::None,
            ..Self::build(id, true, move |input, _| f(input), Self::checked)
        }
    }

    #[doc(hidden)]
    pub fn borrowed_with<F: Future<Output = Result<Payload<O>, E>> + Send + 'static>(
        id: impl Into<Arc<str>>,
        f: impl FnOnce(Payload<I>, Context<S>) -> F + Send + 'static,
    ) -> Self {
        Self::build(
            id,
            true,
            move |input, ctx| f(input, ctx.clone()),
            Self::checked,
        )
    }

    pub(crate) fn sequence<F: Future<Output = Outcome<Payload<O>, E>> + Send + 'static>(
        id: impl Into<Arc<str>>,
        f: impl FnOnce(Payload<I>, Context<S>) -> F + Send + 'static,
    ) -> Self {
        Self::build(
            id,
            true,
            move |input, ctx| f(input, ctx.clone()),
            Self::nested,
        )
    }

    /// Build a plan whose callback produces a complete outcome.
    ///
    /// Use this for a nested process that already supplies a trace and cleanup failures.
    /// The returned plan starts without plugin registrations.
    pub fn new<F: Future<Output = Outcome<O, E>> + Send + 'static>(
        id: impl Into<Arc<str>>,
        f: impl FnOnce(I, Context<S>) -> F + Send + 'static,
    ) -> Self {
        Self::build(
            id,
            false,
            move |input, ctx| f(input.take(), ctx.clone()),
            Self::nested,
        )
    }

    // Built-in chains already forward payloads. Custom plans still return plain O.
    fn nested<T: Into<Payload<O>>>(out: Outcome<T, E>, _: &Context<S>) -> Outcome<Payload<O>, E> {
        out.map(Into::into)
    }

    // Borrow the invocation across polling and recovery. Only a callback taking an
    // owned Context needs a clone, and only an application error needs a frame copy.
    fn build<T: Send + 'static, F: Future<Output = T> + Send + 'static>(
        id: impl Into<Arc<str>>,
        borrows: bool,
        f: impl FnOnce(Payload<I>, &Context<S>) -> F + Send + 'static,
        finish: fn(T, &Context<S>) -> Outcome<Payload<O>, E>,
    ) -> Self {
        Self {
            access: Access::Live,
            borrows,
            enter: None,
            release: None,
            kind: crate::FrameKind::Step,
            supervised: false,
            invalid: None,
            inputs: vec![],
            outputs: vec![],
            finally: vec![],
            id: id.into(),
            body: Box::new(move |v, ctx| {
                async move {
                    let task = async { finish(f(v, ctx).await, ctx) };
                    let result = guarded(ctx, task)
                        .await
                        .unwrap_or_else(|d| Err(ConveeError::fault(d)));
                    if let Err(e) = &result {
                        ctx.record_error(crate::error::bounded(format_args!("{}", e)));
                    }
                    result
                }
                .boxed()
            }),
        }
    }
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
    pub(crate) fn widen<H: Domain>(self) -> Plan<I, O, E, S, Either<H, G>> {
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

    /// Wrap only the recovery lane. Preserve earlier phases and do not catch
    /// failures thrown by a sibling error hook in the same invocation.
    ///
    /// The callback receives the complete failure, the effective input and the hook
    /// context. Returning a value resumes the output phase. An unrecovered failure
    /// determines the new body error type.
    pub fn recover<N: Domain>(
        self,
        id: Arc<str>,
        hook: RecoveryHook<I, O, E, N, S>,
    ) -> Plan<I, O, N, S, G> {
        self.recovery(id, Access::Live, move |error, frame| {
            hook((error, frame.current_input::<I>()), frame.clone())
        })
    }

    // A domain-only handler cannot inspect the input. Preserve the strongest
    // access required by the original body or any earlier recovery.
    #[doc(hidden)]
    pub fn recover_error<N: Domain, F: Future<Output = Outcome<O, N>> + Send + 'static>(
        self,
        id: Arc<str>,
        hook: impl FnOnce(ConveeError<E>) -> F + Send + 'static,
    ) -> Plan<I, O, N, S, G> {
        let access = self.access;
        self.recovery(id, access, move |error, _| hook(error).boxed())
    }

    fn recovery<N: Domain>(
        self,
        id: Arc<str>,
        access: Access,
        hook: impl FnOnce(ConveeError<E>, &Context<S>) -> BoxFuture<'static, Outcome<O, N>>
        + Send
        + 'static,
    ) -> Plan<I, O, N, S, G> {
        let Plan {
            access: _,
            borrows,
            enter,
            release,
            kind,
            supervised,
            invalid,
            inputs,
            outputs,
            finally,
            body,
            id: step,
        } = self;
        Plan {
            access,
            borrows,
            enter,
            release,
            kind,
            supervised,
            invalid,
            inputs,
            outputs,
            finally,
            id: step,
            body: Box::new(move |v, ctx| {
                async move {
                    let result = body(v, ctx).await;
                    let hook_failed = result.is_err() && ctx.recovery_failed();
                    if !crate::core::recoverable(result.is_err(), hook_failed) {
                        return result.map_err(|e| ConveeError {
                            cause: e.runtime_cause().cloned().map(Box::new).map(Cause::Runtime),
                            cleanup: e.cleanup,
                            trace: e.trace,
                        });
                    }
                    let error = result.err().expect("checked failure");
                    let frame = ctx.hook(&id, Phase::Error);
                    let _guard = frame.scope();
                    // Recovery consumes the typed cause. If the hook unwinds,
                    // keep the existing cleanup evidence and child frames.
                    let cleanup = error.cleanup.clone();
                    let trace = error.trace.clone();
                    let call = async { hook(error, &frame).await };
                    let recovered = guarded(&frame, call).await.unwrap_or_else(|d| {
                        let mut failure = ConveeError::fault(d);
                        failure.cleanup = cleanup;
                        failure.trace.extend(trace);
                        Err(failure)
                    });
                    if let Err(e) = &recovered {
                        if matches!(&e.cause,Some(Cause::Runtime(d)) if d.frame==frame.frame) {
                            ctx.fail_recovery();
                        }
                        ctx.record_error(crate::error::bounded(format_args!("{}", e)));
                    }
                    frame.finish(None);
                    recovered.map(Payload::Owned)
                }
                .boxed()
            }),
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

    /// Register a finalizer for all completed invocation paths.
    ///
    /// The callback takes the hook context and resolves to unit or a diagnostic. Each
    /// failure joins the cleanup list without suppressing later finalizers.
    pub fn add_finally<F: Future<Output = Result<(), Diagnostic>> + Send + 'static>(
        &mut self,
        id: Arc<str>,
        hook: impl FnOnce(Context<S>) -> F + Send + 'static,
    ) {
        self.add_cleanup(id, true, hook);
    }

    #[doc(hidden)]
    pub fn add_cleanup<F: Future<Output = Result<(), Diagnostic>> + Send + 'static>(
        &mut self,
        id: Arc<str>,
        live: bool,
        hook: impl FnOnce(Context<S>) -> F + Send + 'static,
    ) {
        self.finally.push(Finalizer::new(
            id,
            live,
            Box::new(move |(), c| hook(c).boxed()),
        ));
    }
}

impl<I: Data, O: Data, E: Domain, S: State> Plan<I, O, E, S> {
    pub(crate) fn leased<R: crate::ownership::Resource, F>(
        id: impl Into<Arc<str>>,
        pool: Arc<crate::ownership::Pool<R>>,
        borrows: bool,
        f: impl FnOnce(Payload<I>, Context<S>, Result<Arc<R>, crate::ownership::OwnerError>) -> F
        + Send
        + 'static,
    ) -> Self
    where
        F: Future<Output = Result<O, E>> + Send + 'static,
    {
        use crate::{
            context::lock,
            ownership::{Lease, OwnerError},
        };
        let lease = Arc::new(std::sync::Mutex::new(None::<Result<Lease<R>, OwnerError>>));
        let (entry, exit) = (lease.clone(), lease.clone());
        let mut p = Self::transport(id, borrows, move |i, c| {
            let resource = lock(&lease)
                .as_ref()
                .expect("admission checked")
                .as_ref()
                .map(Lease::resource)
                .map_err(Clone::clone);
            f(i, c, resource)
        });
        p.enter = Some(Box::new(move |ctx| {
            *lock(&entry) = Some(pool.enter(ctx.runtime().ok()))
        }));
        p.release = Some(Box::new(move |(), ctx| {
            async move {
                if let Some(Ok(ticket)) = lock(&exit).take() {
                    ticket
                        .finish()
                        .map_err(|e| Diagnostic::new("RT_RELEASE", e, ctx.frame))?;
                }
                Ok(())
            }
            .boxed()
        }));
        p
    }
}

impl<I: Data, O: Data, E: Domain, S: State, G: Gates> Plan<I, O, E, S, G> {
    /// Request an independent task to drain this entire lifecycle on caller cancellation.
    ///
    /// Returns this plan with supervision enabled. The first poll requests an executor
    /// unless a structural parent already owns the drain. An unavailable executor reports
    /// `RT_EXECUTOR`.
    pub fn supervised(mut self) -> Self {
        self.supervised = true;
        self
    }

    /// Invoke a new root. A context may be a clone obtained from a callback.
    /// Its previous executor cannot guarantee a separate future will be polled.
    ///
    /// The returned future owns the input and shares state with the parent. It resolves
    /// after cleanup. Domain, gate and runtime failures carry the corresponding invocation
    /// trace.
    pub fn execute(
        self,
        parent: Context<S>,
        input: I,
    ) -> BoxFuture<'static, Outcome<O, G::Combined<E>>> {
        self.drive::<Return>(parent, Payload::Owned(input), Entry::Root)
    }

    // Only structural children inherit the parent's supervision guarantee.
    fn drive<R: Delivery<O>>(
        self,
        mut parent: Context<S>,
        input: Payload<I>,
        entry: Entry,
    ) -> BoxFuture<'static, Outcome<R::Output, G::Combined<E>>> {
        let linked = matches!(entry, Entry::Child);
        let fresh = matches!(entry, Entry::Fresh);
        parent.supervised = crate::core::inherits_drain(linked, parent.supervised);
        if crate::core::needs_task(self.supervised, parent.supervised) {
            return crate::runtime::supervise(parent, move |ctx| {
                self.execute_inner::<R>(ctx, input, fresh)
            })
            .boxed();
        }
        self.execute_inner::<R>(parent, input, fresh)
    }

    fn execute_inner<R: Delivery<O>>(
        self,
        parent: Context<S>,
        input: Payload<I>,
        fresh: bool,
    ) -> BoxFuture<'static, Outcome<R::Output, G::Combined<E>>> {
        let inputs = self.inputs.len();
        let outputs = self.outputs.len();
        let finalizers = self.finally.len();
        // A context-free gate cannot inspect a live view. Its frame still
        // records the versions requested by the caller's capture policy.
        let (read, write, history) = crate::core::snapshot_needs(
            parent.capture() as u8,
            self.access,
            fresh,
            usize::from(self.inputs.iter().any(|hook| hook.live)),
            usize::from(self.outputs.iter().any(|hook| hook.live)),
            usize::from(self.finally.iter().any(|hook| hook.live)),
        );
        if crate::core::direct_call(
            inputs,
            outputs,
            finalizers,
            self.invalid.is_some(),
            self.enter.is_some(),
            self.release.is_some(),
        ) {
            // Select before boxing. A hook-free future never reserves space for a
            // suspended plugin, a finalizer loop or a release callback.
            return async move {
                let ctx = parent.enter(self.id, self.kind);
                let _scope = ctx.scope();
                let task = async {
                    let input = input.record(&ctx, Phase::Input, exposure(read, self.borrows));
                    let output = (self.body)(input, &ctx)
                        .await
                        .map_err(|e| e.map(|v| G::combine(Ok(v))))?;
                    let value = output.record(&ctx, Phase::Output, exposure(write, R::BORROWS));
                    Ok(R::finish(value))
                };
                let result = outcome(&ctx, guarded(&ctx, task).await);
                finish(&ctx, history, result)
            }
            .boxed();
        }
        async move {
            let ctx = parent.enter(self.id, self.kind);
            if let Some(id) = self.invalid {
                return Err(ConveeError::fault(Diagnostic::new(
                    "PIP_DUPLICATE",
                    id,
                    ctx.frame,
                )));
            }
            let _scope = ctx.scope();
            let lifecycle = async {
                if let Some(enter) = self.enter {
                    enter(&ctx)
                }
                let view = &ctx;
                crate::core::run_gates(
                    transform::<_, _, E, _>(
                        view,
                        Phase::Input,
                        input,
                        self.inputs,
                        read,
                        self.borrows,
                        history,
                    ),
                    |input| async move {
                        (self.body)(input, view)
                            .await
                            .map_err(|e| e.map(|v| G::combine(Ok(v))))
                    },
                    |output| {
                        transform::<_, _, E, _>(
                            view,
                            Phase::Output,
                            output,
                            self.outputs,
                            write,
                            R::BORROWS,
                            history,
                        )
                    },
                )
                .await
                .map(R::finish)
            };
            let result = outcome(&ctx, guarded(&ctx, lifecycle).await);
            let mut failures = vec![];
            let view = &ctx;
            crate::core::finalize(
                self.finally,
                |Finalizer { id, hook, .. }| async move {
                    let frame = view.hook(&id, Phase::Finally);
                    let _guard = frame.scope();
                    let task = async { hook((), frame.clone()).await };
                    let result = guarded(&frame, task).await.and_then(|r| r);
                    let failure = result.as_ref().err().map(ToString::to_string);
                    frame.finish(failure);
                    result
                },
                |error| failures.push(error),
            )
            .await;
            if let Some(release) = self.release {
                let mut end = ctx.clone();
                end.frame.phase = Phase::Finally;
                let task = async { release((), end.clone()).await };
                if let Err(error) = guarded(&end, task).await.and_then(|r| r) {
                    failures.push(error)
                }
            }
            let result = crate::core::completed(result, failures, |earlier, failures| {
                let mut error = earlier.unwrap_or_else(|| ConveeError {
                    cause: None,
                    trace: vec![ctx.frame.clone()],
                    cleanup: vec![],
                });
                error.cleanup.extend(failures);
                ctx.record_error(crate::error::bounded(format_args!("{}", error)));
                error
            });
            finish(&ctx, history, result)
        }
        .boxed()
    }
}

fn finish<S, T>(ctx: &Context<S>, history: bool, result: T) -> T {
    if history {
        ctx.finish(None);
    }
    result
}

fn outcome<S: State, O, E: Domain>(
    ctx: &Context<S>,
    lifecycle: Result<Outcome<O, E>, Diagnostic>,
) -> Outcome<O, E> {
    let mut result = lifecycle.unwrap_or_else(|d| Err(ConveeError::fault(d)));
    if let Err(e) = &mut result {
        if e.trace
            .last()
            .is_none_or(|frame| frame.invocation_id != ctx.frame.invocation_id)
        {
            e.trace.push(ctx.frame.clone());
        }
        ctx.record_error(crate::error::bounded(format_args!("{}", e)));
    }
    result
}

fn save_hook<S, T, E: Domain>(ctx: &Context<S>, frame: crate::Frame, result: &Outcome<T, E>) {
    let failure = result
        .as_ref()
        .err()
        .map(|e| crate::error::bounded(format_args!("{}", e)));
    ctx.finish_frame(frame, failure);
}

async fn transform<T: Data, S: State, E: Domain, G: Gates>(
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
