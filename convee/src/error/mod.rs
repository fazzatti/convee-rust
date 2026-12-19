#![doc = include_str!("README.md")]

use std::{any::Any, fmt, sync::Arc};

mod catalog;
mod report;
pub use catalog::{CatalogError, ErrorCatalog, ErrorKind, Guidance, UNEXPECTED};
pub(crate) use report::bounded;
pub use report::{Report, ReportFailure, ReportFrame};

/// A domain error can travel with its execution without a string conversion.
///
/// A domain error can be non-cloneable and only needs `Debug` for diagnostics. Inspect the
/// original value through [`ConveeError::domain`].
pub trait Domain: fmt::Debug + Send + Sync + 'static {}
impl<T: fmt::Debug + Send + Sync + 'static> Domain for T {}

/// The branch that produced a domain failure in a chain or combined operation.
///
/// A pipeline uses `Left` for the prefix and `Right` for the appended step. A gate uses
/// `Left` for its rejection and `Right` for the previous error type.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Either<A, B> {
    /// An earlier stage failed.
    Left(A),
    /// The added stage failed.
    Right(B),
}

/// Stage at which a failure occurred.
///
/// A frame records the phase that produced a diagnostic. Use it to distinguish
/// transformations, the body, recovery and cleanup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub enum Phase {
    /// Input transformation.
    Input,
    /// Wrapped operation.
    Run,
    /// Error recovery.
    Error,
    /// Output transformation.
    Output,
    /// Cleanup after execution.
    Finally,
}

/// Origin of an execution frame, independent of the active lifecycle phase.
///
/// A plugin frame identifies the registration and its enclosing step or pipe
/// through [`Frame::plugin`] and [`Frame::step`]. A root frame describes a
/// context before entering a definition.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub enum FrameKind {
    /// An idle context or a failure before entering the first unit.
    Root,
    /// A process, including a concurrent, worker or guest operation.
    Step,
    /// An enclosing pipeline.
    Pipe,
    /// A plugin hook attached to a step or pipeline.
    Plugin,
}

/// One nested location in an execution trace.
///
/// The invocation ID separates simultaneous calls with the same step ID. During a hook the
/// plugin ID and phase identify the active registration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    /// Original run, shared by all descendants including isolated workers.
    pub root_run_id: u64,
    /// Context in which this invocation ran.
    pub run_id: u64,
    /// Which kind of definition or hook produced this frame.
    pub kind: FrameKind,
    /// Distinguishes two calls of the same unit in a shared run.
    pub invocation_id: u64,
    /// Step or pipeline identity.
    pub step: Arc<str>,
    /// Present while executing a plugin.
    pub plugin: Option<Arc<str>>,
    /// Active lifecycle phase.
    pub phase: Phase,
}

/// A bounded diagnostic message and its originating frame.
///
/// The frame points to the originating operation. The original payload remains accessible
/// by type even when the message has been truncated.
#[derive(Clone, Debug)]
pub struct Diagnostic {
    /// Stable SDK error code.
    pub code: &'static str,
    /// Human readable detail, truncated to 1024 characters.
    pub message: String,
    /// Origin of the failure.
    pub frame: Frame,
    source: Arc<dyn Any + Send + Sync>,
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.code, self.message)
    }
}
impl std::error::Error for Diagnostic {}

impl Diagnostic {
    pub(crate) fn new<T: Domain>(code: &'static str, cause: T, frame: Frame) -> Self {
        Self {
            code,
            message: bounded(format_args!("{cause:?}")),
            frame,
            source: Arc::new(cause),
        }
    }

    /// Inspect the original hook or framework error without parsing its message.
    ///
    /// Supply the concrete error type as `T`. The method borrows the stored payload or
    /// returns `None` when the type differs.
    pub fn cause<T: Domain>(&self) -> Option<&T> {
        self.source.downcast_ref()
    }
}

/// Primary cause of an execution failure, independent from its cleanup failures.
///
/// The domain branch contains `E`. The runtime branch contains the framework diagnostic and
/// its originating frame. Cleanup-only failures have no primary cause.
#[derive(Clone, Debug)]
pub enum Cause<E> {
    /// A typed domain error.
    Domain(E),
    /// Configuration, hook or runtime failure.
    Runtime(Box<Diagnostic>),
}

/// Unrecovered error with its ordered cleanup failures and nested trace.
///
/// A failure exclusively during cleanup has no primary cause. An enclosing pipeline
/// observes the complete child failure. Use [`Self::domain`] to match domain cases.
#[derive(Clone, Debug)]
pub struct ConveeError<E> {
    /// Original cause, if execution failed before finalization.
    pub cause: Option<Cause<E>>,
    /// Origin first, followed by enclosing execution frames.
    pub trace: Vec<Frame>,
    /// All finalizer failures in registration order.
    pub cleanup: Vec<Diagnostic>,
}

/// A completed call, including all of its finalizers.
///
/// An `Ok` carries the final output. An `Err` retains the primary cause if one exists, the
/// ordered cleanup diagnostics and the trace.
pub type Outcome<T, E> = Result<T, ConveeError<E>>;

impl<E> ConveeError<E> {
    /// Return a typed application failure, including when cleanup also failed.
    ///
    /// Returns `None` for runtime and cleanup-only failures. The value borrows the original
    /// error without cloning or reformatting it.
    pub fn domain(&self) -> Option<&E> {
        match self.cause.as_ref()? {
            Cause::Domain(value) => Some(value),
            Cause::Runtime(_) => None,
        }
    }

    /// Inspect the primary framework failure even when a finalizer also failed.
    ///
    /// Returns `None` for domain and cleanup-only failures. Individual finalizer
    /// diagnostics remain accessible in `cleanup`.
    pub fn runtime_cause(&self) -> Option<&Diagnostic> {
        match &self.cause {
            Some(Cause::Runtime(d)) => Some(d),
            _ => None,
        }
    }

    /// Stable top-level code. Cleanup takes precedence over the original failure.
    ///
    /// Returns `RT_000` if any cleanup failed. Otherwise returns the framework code or
    /// `DOMAIN`. Inspect the typed value separately for a task or guest code.
    pub fn code(&self) -> &'static str {
        crate::core::report_code(
            self.runtime_cause().map(|d| d.code),
            !self.cleanup.is_empty(),
        )
    }

    /// Convert a domain error while preserving trace and cleanup details.
    ///
    /// The supplied function runs only for a primary domain error. Runtime and cleanup-only
    /// failures pass through without calling it.
    pub fn map<F>(self, f: impl FnOnce(E) -> F) -> ConveeError<F> {
        ConveeError {
            cause: self.cause.map(|cause| match cause {
                Cause::Domain(e) => Cause::Domain(f(e)),
                Cause::Runtime(d) => Cause::Runtime(d),
            }),
            trace: self.trace,
            cleanup: self.cleanup,
        }
    }

    pub(crate) fn fault(d: Diagnostic) -> Self {
        Self {
            trace: vec![d.frame.clone()],
            cause: Some(Cause::Runtime(Box::new(d))),
            cleanup: vec![],
        }
    }

    pub(crate) fn application(e: E, frame: Frame) -> Self {
        Self {
            cause: Some(Cause::Domain(e)),
            trace: vec![frame],
            cleanup: vec![],
        }
    }
}

impl<E: fmt::Debug> fmt::Display for ConveeError<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let detail = bounded(format_args!("{:?}", self.cause));
        write!(
            f,
            "{} {} ({} cleanup failures)",
            self.code(),
            detail,
            self.cleanup.len()
        )
    }
}

impl<E: Domain> std::error::Error for ConveeError<E> {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.runtime_cause()
            .or_else(|| self.cleanup.first())
            .map(|e| e as _)
    }
}
