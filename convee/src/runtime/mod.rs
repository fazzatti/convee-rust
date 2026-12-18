#![doc = include_str!("README.md")]

use crate::{Context, ConveeError, Diagnostic, Domain, Outcome, State};
use event_listener::Event;
use futures::{
    FutureExt,
    channel::oneshot,
    future::{self, BoxFuture},
};
use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

/// Cooperative cancellation signal. Clones share requests. A child receives
/// parent requests and can be cancelled independently.
///
/// Construct a root with `Cancellation::default()` and pass it to
/// `Context::with_cancellation`. Consult `check()` in CPU loops or await `cancelled()`
/// alongside asynchronous work.
#[derive(Clone, Default)]
pub struct Cancellation(Arc<Signal>);

#[derive(Default)]
struct Signal {
    cancelled: AtomicBool,
    event: Event,
    parent: Option<Cancellation>,
}

/// Returned by a cooperative cancellation checkpoint.
///
/// The value carries no application payload. A step can convert it into a domain error or
/// use the request to stop its own loop.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Cancelled;

impl std::fmt::Display for Cancelled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the invocation was cancelled")
    }
}
impl std::error::Error for Cancelled {}

// A child can outlive its parent. Reclaim an unshared ancestry iteratively
// so a deeply nested fork does not recurse through Arc destructors.
impl Drop for Signal {
    fn drop(&mut self) {
        let mut next = self.parent.take();
        while let Some(Cancellation(parent)) = next {
            next = Arc::into_inner(parent).and_then(|mut owned| owned.parent.take());
        }
    }
}

impl Cancellation {
    fn ancestry(&self) -> impl Iterator<Item = &Signal> {
        std::iter::successors(Some(self.0.as_ref()), |p| {
            p.parent.as_ref().map(|t| t.0.as_ref())
        })
    }

    /// Create a linked one-way scope for an independently stoppable operation.
    ///
    /// Returns a new child. Requests already made on this token or any ancestor are
    /// immediately visible to the child.
    pub fn child(&self) -> Self {
        Self(Arc::new(Signal {
            parent: Some(self.clone()),
            cancelled: AtomicBool::new(false),
            event: Event::new(),
        }))
    }

    /// Mark the invocation cancelled. Repeated requests are harmless.
    ///
    /// The token and its descendants wake pending listeners. The request leaves parents and
    /// siblings unchanged.
    pub fn cancel(&self) {
        self.0.cancelled.store(true, Ordering::Release);
        self.0.event.notify(usize::MAX);
    }

    /// Return the current cancellation status.
    ///
    /// The operation is a nonblocking read of the signal and its ancestors.
    ///
    /// # Errors
    ///
    /// Returns `Cancelled` if this token or any ancestor received a request.
    pub fn check(&self) -> Result<(), Cancelled> {
        if self.ancestry().any(|s| s.cancelled.load(Ordering::Acquire)) {
            Err(Cancelled)
        } else {
            Ok(())
        }
    }

    /// Wait for a local or inherited request without missing an early signal.
    /// The parent chain is walked once, without nested polls or recursion.
    ///
    /// The returned future resolves to `()` on the first observed request. Dropping the
    /// listener leaves the cancellation state unchanged.
    pub fn cancelled(&self) -> BoxFuture<'_, ()> {
        async move {
            let mut listeners = Vec::new();
            for signal in self.ancestry() {
                // Subscribe before reading the flag to cover a concurrent cancel.
                listeners.push(signal.event.listen());
                if signal.cancelled.load(Ordering::Acquire) {
                    return;
                }
            }
            let _ = future::select_all(listeners).await;
        }
        .boxed()
    }
}

/// Owned, movable operation accepted by an executor.
///
/// A runtime adapter takes responsibility for polling it. The SDK transports the typed
/// result separately from this unit-returning future.
pub type Task = BoxFuture<'static, ()>;

/// Failure to acquire runtime services or to complete a supervised task.
///
/// An invocation without a usable executor reports `RT_EXECUTOR`. Inspect the diagnostic
/// payload to distinguish missing services, rejection and shutdown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RuntimeError {
    /// The operation requires an adapter. Supply one through the context.
    Missing,
    /// The executor declined to schedule this task.
    Rejected(Arc<str>),
    /// The executor stopped polling before completion.
    Shutdown,
}

impl std::fmt::Display for RuntimeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Missing => f.write_str("this operation needs a runtime adapter"),
            Self::Rejected(why) => write!(f, "executor rejected the operation ({why})"),
            Self::Shutdown => f.write_str("executor stopped before the operation completed"),
        }
    }
}
impl std::error::Error for RuntimeError {}

/// Minimal interface for optional runtime integration.
///
/// A successful spawn must detach and poll the operation to completion as long
/// as the runtime lives. Timers must wake without blocking their caller.
pub trait Runtime: State {
    /// Take ownership of the operation or reject it before polling.
    ///
    /// A successful submission must keep polling even when the waiter drops. Return a
    /// runtime error on rejection instead of silently discarding the operation.
    fn spawn(&self, task: Task) -> Result<(), RuntimeError>;
    /// Drive a worker-local operation on the calling dedicated thread.
    /// Adapters that require a thread-local runtime can enter it here.
    ///
    /// Implementations must poll to completion on the calling worker. Submitting the task
    /// to a separate executor can move CPU work onto an unrelated thread. The adapter must
    /// keep its reactor available while draining.
    #[cfg(feature = "parallel")]
    fn block_on(&self, task: Task) {
        futures::executor::block_on(task)
    }

    /// Return a future ready after the full duration.
    ///
    /// The returned task must wake its waiter without blocking the executor. Dropping the
    /// future should release the timer's resources.
    fn sleep(&self, duration: Duration) -> Task;
}

/// Tokio adapter for an explicit runtime handle. Requires Tokio time support
/// when using deadlines or idle timers.
///
/// Use `Tokio(handle)` to select a particular executor. Calls made inside an active Tokio
/// runtime can discover that handle automatically.
#[cfg(feature = "tokio")]
#[derive(Clone)]
pub struct Tokio(pub tokio::runtime::Handle);

#[cfg(feature = "tokio")]
impl Runtime for Tokio {
    fn spawn(&self, task: Task) -> Result<(), RuntimeError> {
        drop(self.0.spawn(task));
        Ok(())
    }
    #[cfg(feature = "parallel")]
    fn block_on(&self, task: Task) {
        self.0.block_on(task)
    }

    fn sleep(&self, duration: Duration) -> Task {
        let _guard = self.0.enter();
        tokio::time::sleep(duration).boxed()
    }
}

/// Smol ecosystem adapter using the global executor and async-io reactor.
///
/// Enable the `smol` feature and install this value with `Context::with_runtime`. Explicit
/// installation takes priority over automatic Tokio detection.
#[cfg(feature = "smol")]
#[derive(Clone, Copy, Default)]
pub struct Smol;

#[cfg(feature = "smol")]
impl Runtime for Smol {
    fn spawn(&self, task: Task) -> Result<(), RuntimeError> {
        async_global_executor::spawn(task).detach();
        Ok(())
    }
    fn sleep(&self, duration: Duration) -> Task {
        async move {
            async_io::Timer::after(duration).await;
        }
        .boxed()
    }
}

pub(crate) fn current() -> Option<Arc<dyn Runtime>> {
    #[cfg(feature = "tokio")]
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        return Some(Arc::new(Tokio(handle)));
    }
    None
}

pub(crate) fn spawn(rt: &Arc<dyn Runtime>, task: Task) -> Result<(), RuntimeError> {
    catch_unwind(AssertUnwindSafe(|| rt.spawn(task)))
        .unwrap_or_else(|_| Err(RuntimeError::Rejected("spawn panicked".into())))
}

type Deadline = BoxFuture<'static, Result<(), RuntimeError>>;

// Both halves of a timer adapter can fail. Convert a panic while polling
// into a normal resolution so callers can cancel and drain outstanding work.
pub(crate) fn timer(rt: &Arc<dyn Runtime>, duration: Duration) -> Result<Deadline, RuntimeError> {
    let future = catch_unwind(AssertUnwindSafe(|| rt.sleep(duration)))
        .map_err(|_| RuntimeError::Rejected("timer construction panicked".into()))?;
    Ok(async move {
        AssertUnwindSafe(future)
            .catch_unwind()
            .await
            .map_err(|_| RuntimeError::Rejected("timer polling panicked".into()))
    }
    .boxed())
}

struct CancelOnDrop(Option<Cancellation>);
impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        if let Some(token) = self.0.take() {
            token.cancel()
        }
    }
}

/// A supervised invocation that has already been submitted to an executor.
/// Await it to observe the final result after cleanup. Drop requests cooperative
/// cancellation, while the runtime continues to drain pending lifecycle hooks.
#[must_use = "await the run for its result or explicitly cancel and drain it"]
pub struct Running<T, E> {
    signal: Cancellation,
    result: BoxFuture<'static, Outcome<T, E>>,
}

impl<T, E> Running<T, E> {
    /// Request cancellation without blocking. This never cancels the parent.
    /// Plain step bodies must check the signal if they want to stop early.
    ///
    /// The operation continues until it cooperates or completes. Await this handle to
    /// inspect the actual final outcome.
    pub fn cancel(&self) {
        self.signal.cancel()
    }

    /// A linked signal that other operations can also observe.
    ///
    /// Clones affect this task and its descendants. The calling context's parent token is
    /// independent.
    pub fn cancellation(&self) -> Cancellation {
        self.signal.clone()
    }

    /// Request cancellation and drain this invocation, including all finalizers.
    ///
    /// The returned outcome reflects what the application actually did. A noncooperative
    /// body may finish successfully despite cancellation.
    ///
    /// # Errors
    ///
    /// Propagates task failures, runtime faults and cleanup diagnostics. A batch normally
    /// reports an abort after its jobs drain.
    pub async fn cancel_and_wait(self) -> Outcome<T, E> {
        self.cancel();
        self.await
    }
}

impl<T, E> Future for Running<T, E> {
    type Output = Outcome<T, E>;
    fn poll(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Self::Output> {
        self.result.as_mut().poll(cx)
    }
}

pub(crate) fn start<S: State, T: Send + 'static, E: Domain>(
    mut ctx: Context<S>,
    operation: impl FnOnce(Context<S>) -> BoxFuture<'static, Outcome<T, E>> + Send + 'static,
) -> Running<T, E> {
    let frame = ctx.frame.clone();
    ctx.supervised = true;
    ctx.cancel = ctx.cancel.child();
    let signal = ctx.cancel.clone();
    let mut guard = CancelOnDrop(Some(signal.clone()));
    let (tx, rx) = oneshot::channel();
    let spawned = ctx.runtime().and_then(|rt| {
        spawn(
            &rt,
            async move {
                let value = operation(ctx).await;
                let _ = tx.send(value);
            }
            .boxed(),
        )
    });
    let result = async move {
        let failure = |e| ConveeError::fault(Diagnostic::new("RT_EXECUTOR", e, frame.clone()));
        spawned.map_err(failure)?;
        let result = rx.await.map_err(|_| failure(RuntimeError::Shutdown))?;
        guard.0.take();
        result
    }
    .boxed();
    Running { signal, result }
}

pub(crate) async fn supervise<S: State, T: Send + 'static, E: Domain>(
    ctx: Context<S>,
    operation: impl FnOnce(Context<S>) -> BoxFuture<'static, Outcome<T, E>> + Send + 'static,
) -> Outcome<T, E> {
    start(ctx, operation).await
}
