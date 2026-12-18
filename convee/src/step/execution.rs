//! One driver for synchronous, asynchronous, nested and recovered invocations.
use super::{Data, State};
use crate::{Cause, Context, ConveeError, Diagnostic, Domain, Outcome, Phase};
use futures::{FutureExt, future::BoxFuture};
use std::{panic::AssertUnwindSafe, sync::Arc};

pub(crate) type Hook<I, O, S> = Box<dyn FnOnce(I, Context<S>) -> BoxFuture<'static, O> + Send>;
pub(crate) type Transform<T, S> = (Arc<str>, Hook<T, Result<T, Diagnostic>, S>);
pub(crate) type Finalizer<S> = (Arc<str>, Hook<(), Result<(), Diagnostic>, S>);
type Body<I, O, E, S> = Hook<I, Outcome<O, E>, S>;

/// A single invocation's private lifecycle. The runtime consumes the plan exactly once.
#[doc(hidden)]
pub struct Plan<I, O, E, S> {
    pub(crate) inputs: Vec<Transform<I, S>>,
    pub(crate) outputs: Vec<Transform<O, S>>,
    pub(crate) finally: Vec<Finalizer<S>>,
    enter: Option<Box<dyn FnOnce(&Context<S>) + Send>>,
    release: Option<Finalizer<S>>,
    pub(crate) supervised: bool,
    pub(crate) invalid: Option<Arc<str>>,
    pub(crate) body: Body<I, O, E, S>,
    pub(crate) id: Arc<str>,
}

pub(crate) async fn guarded<T, S>(
    ctx: &Context<S>,
    f: impl Future<Output = T>,
) -> Result<T, Diagnostic> {
    AssertUnwindSafe(f).catch_unwind().await.map_err(|payload| {
        let message = payload
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| payload.downcast_ref::<&str>().map(|s| s.to_string()))
            .unwrap_or_else(|| "non-string panic".into());
        Diagnostic::new("RT_PANIC", message, ctx.frame.clone())
    })
}

impl<I: Data, O: Data, E: Domain, S: State> Plan<I, O, E, S> {
    pub fn domain<F: Future<Output = Result<O, E>> + Send + 'static>(
        id: impl Into<Arc<str>>,
        f: impl FnOnce(I, Context<S>) -> F + Send + 'static,
    ) -> Self {
        Self::new(id, move |input, ctx| async move {
            let frame = ctx.frame.clone();
            f(input, ctx)
                .await
                .map_err(|e| ConveeError::application(e, frame))
        })
    }

    pub fn new<F: Future<Output = Outcome<O, E>> + Send + 'static>(
        id: impl Into<Arc<str>>,
        f: impl FnOnce(I, Context<S>) -> F + Send + 'static,
    ) -> Self {
        Self {
            enter: None,
            release: None,
            supervised: false,
            invalid: None,
            inputs: vec![],
            outputs: vec![],
            finally: vec![],
            id: id.into(),
            body: Box::new(move |v, ctx| {
                async move {
                    let task = async { f(v, ctx.clone()).await };
                    let result = guarded(&ctx, task).await.map_err(ConveeError::fault)?;
                    if let Err(e) = &result {
                        ctx.record_error(e.to_string());
                    }
                    result
                }
                .boxed()
            }),
        }
    }

    /// Wrap only the recovery lane. Preserve earlier phases and do not catch
    /// failures thrown by a sibling error hook in the same invocation.
    pub fn recover<N: Domain>(
        self,
        id: Arc<str>,
        hook: Hook<(ConveeError<E>, Arc<I>), Outcome<O, N>, S>,
    ) -> Plan<I, O, N, S> {
        let Plan {
            enter,
            release,
            supervised,
            invalid,
            inputs,
            outputs,
            finally,
            body,
            id: step,
        } = self;
        Plan {
            enter,
            release,
            supervised,
            invalid,
            inputs,
            outputs,
            finally,
            id: step,
            body: Box::new(move |v, ctx| {
                async move {
                    let input = ctx.current_input::<I>();
                    let result = body(v, ctx.clone()).await;
                    let hook_failed = ctx.recovery_failed();
                    if !crate::core::recoverable(result.is_err(), hook_failed) {
                        return result.map_err(|e| ConveeError {
                            cause: e.runtime_cause().cloned().map(Cause::Runtime),
                            cleanup: e.cleanup,
                            trace: e.trace,
                        });
                    }
                    let error = result.err().expect("checked failure");
                    let frame = ctx.hook(&id, Phase::Error);
                    let call = async { hook((error, input), frame.clone()).await };
                    let recovered = guarded(&frame, call)
                        .await
                        .unwrap_or_else(|d| Err(ConveeError::fault(d)));
                    if let Err(e) = &recovered {
                        if matches!(&e.cause,Some(Cause::Runtime(d)) if d.frame==frame.frame) {
                            ctx.fail_recovery();
                        }
                        ctx.record_error(e.to_string());
                    }
                    frame.finish();
                    recovered
                }
                .boxed()
            }),
        }
    }

    pub fn add_input<F: Future<Output = Result<I, Diagnostic>> + Send + 'static>(
        &mut self,
        id: Arc<str>,
        hook: impl FnOnce(I, Context<S>) -> F + Send + 'static,
    ) {
        self.inputs
            .push((id, Box::new(move |v, c| hook(v, c).boxed())));
    }

    pub fn add_output<F: Future<Output = Result<O, Diagnostic>> + Send + 'static>(
        &mut self,
        id: Arc<str>,
        hook: impl FnOnce(O, Context<S>) -> F + Send + 'static,
    ) {
        self.outputs
            .push((id, Box::new(move |v, c| hook(v, c).boxed())));
    }

    pub fn add_finally<F: Future<Output = Result<(), Diagnostic>> + Send + 'static>(
        &mut self,
        id: Arc<str>,
        hook: impl FnOnce(Context<S>) -> F + Send + 'static,
    ) {
        self.finally
            .push((id, Box::new(move |(), c| hook(c).boxed())));
    }

    pub(crate) fn leased<R: crate::ownership::Resource, F>(
        id: impl Into<Arc<str>>,
        pool: Arc<crate::ownership::Pool<R>>,
        f: impl FnOnce(I, Context<S>, Result<Arc<R>, crate::ownership::OwnerError>) -> F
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
        let mut p = Self::domain(id, move |i, c| {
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
        p.release = Some((
            "@release".into(),
            Box::new(move |(), ctx| {
                async move {
                    if let Some(Ok(ticket)) = lock(&exit).take() {
                        ticket
                            .finish()
                            .map_err(|e| Diagnostic::new("RT_RELEASE", e, ctx.frame))?;
                    }
                    Ok(())
                }
                .boxed()
            }),
        ));
        p
    }

    /// Request an independent task to drain this entire lifecycle on caller cancellation.
    pub fn supervised(mut self) -> Self {
        self.supervised = true;
        self
    }

    pub fn execute(self, parent: Context<S>, input: I) -> BoxFuture<'static, Outcome<O, E>> {
        if self.supervised && !parent.supervised {
            return crate::runtime::supervise(parent, move |ctx| self.execute_inner(ctx, input))
                .boxed();
        }
        self.execute_inner(parent, input)
    }

    fn execute_inner(self, parent: Context<S>, input: I) -> BoxFuture<'static, Outcome<O, E>> {
        async move {
            let ctx = parent.enter(self.id);
            if let Some(id) = self.invalid {
                return Err(ConveeError::fault(Diagnostic::new(
                    "PIP_DUPLICATE",
                    id,
                    ctx.frame,
                )));
            }
            if let Some(enter) = self.enter {
                enter(&ctx)
            }
            let lifecycle = async {
                let input = transform(&ctx, Phase::Input, input, self.inputs).await?;
                let output = (self.body)(input, ctx.clone()).await?;
                transform(&ctx, Phase::Output, output, self.outputs).await
            };
            let mut result = guarded(&ctx, lifecycle)
                .await
                .unwrap_or_else(|d| Err(ConveeError::fault(d)));
            if let Err(e) = &mut result {
                if e.trace
                    .last()
                    .is_none_or(|frame| frame.step != ctx.frame.step)
                {
                    e.trace.push(ctx.frame.clone());
                }
                ctx.record_error(e.to_string());
            }
            let mut failures = vec![];
            for (id, hook) in self.finally.into_iter().chain(self.release) {
                let frame = ctx.hook(&id, Phase::Finally);
                let task = async { hook((), frame.clone()).await };
                if let Err(error) = guarded(&frame, task).await.and_then(|r| r) {
                    failures.push(error);
                }
                frame.finish();
            }
            if crate::core::cleanup_overrides(failures.len()) {
                let mut error = result.err().unwrap_or_else(|| ConveeError {
                    cause: None,
                    trace: vec![ctx.frame.clone()],
                    cleanup: vec![],
                });
                error.cleanup.extend(failures);
                ctx.record_error(error.to_string());
                result = Err(error);
            }
            ctx.finish();
            result
        }
        .boxed()
    }
}

async fn transform<T: Data, S: State, E: Domain>(
    ctx: &Context<S>,
    phase: Phase,
    mut value: T,
    hooks: Vec<Transform<T, S>>,
) -> Outcome<T, E> {
    let record = |v: &T| match phase {
        Phase::Input => ctx.input(Arc::new(v.clone())),
        _ => ctx.output(Arc::new(v.clone())),
    };
    record(&value);
    for (id, hook) in hooks {
        let frame = ctx.hook(&id, phase);
        let call = async { hook(value, frame.clone()).await };
        let result = guarded(&frame, call).await.and_then(|r| r);
        frame.finish();
        value = result.map_err(ConveeError::fault)?;
        record(&value);
    }
    Ok(value)
}
