//! Ordered task failures and errors that affect an invocation as a whole.
use super::Engine;
use crate::{ConveeError, Domain};
use std::{any::Any, fmt, sync::Arc};

/// One typed failure in collect mode.
#[derive(Debug)]
pub struct Rejection<E> {
    /// Job group name.
    pub group: Arc<str>,
    /// Zero-based indices through the split's nested tuples and collections.
    pub path: Vec<usize>,
    /// Full child failure including any cleanup failures.
    pub error: ConveeError<E>,
}

/// A fulfilled or rejected leaf in collect mode. Only rejected values require shared ownership.
pub type Settled<T, E> = Result<T, Arc<Rejection<E>>>;

/// Original task failure with type-independent coordinates.
#[derive(Clone, Debug)]
pub struct Failure {
    /// Stable group name or generated group index.
    pub group: Arc<str>,
    /// Position in the split tree.
    pub path: Vec<usize>,
    /// Top-level error code.
    pub code: &'static str,
    source: Arc<dyn Any + Send + Sync>,
}

impl Failure {
    /// Inspect the original failure of a task with error type E.
    pub fn downcast<E: Domain>(&self) -> Option<&ConveeError<E>> {
        self.source.downcast_ref::<Rejection<E>>().map(|r| &r.error)
    }
}

impl<E: Domain> From<Arc<Rejection<E>>> for Failure {
    fn from(r: Arc<Rejection<E>>) -> Self {
        Self {
            group: r.group.clone(),
            path: r.path.clone(),
            code: r.error.code(),
            source: r,
        }
    }
}

/// Failure of batch admission, coordination or execution.
#[derive(Clone, Debug)]
pub struct BatchError {
    /// Stable CNC_* or WRK_* code, or an application code from split/join.
    pub code: &'static str,
    /// Detail about this invocation.
    pub message: Arc<str>,
    /// All failures in split order when the mode requires every job to succeed.
    pub failures: Vec<Failure>,
}

impl BatchError {
    /// Report a user-defined error from a fallible split or join.
    pub fn new(code: &'static str, message: impl Into<Arc<str>>) -> Self {
        Self {
            code,
            message: message.into(),
            failures: vec![],
        }
    }
    pub(crate) fn worker_admission(error: crate::ownership::OwnerError) -> Self {
        use crate::ownership::OwnerError;
        let code = match error {
            OwnerError::Configuration => "WRK_CONFIG",
            OwnerError::Capacity => "WRK_CAPACITY",
            OwnerError::Closed => "WRK_CLOSED",
            OwnerError::Cleanup(_) => "WRK_CLEANUP",
        };
        Self::new(code, format!("{error:?}"))
    }
    pub(super) fn capacity(engine: Engine) -> Self {
        Self::new(
            engine.code("CNC_CAPACITY", "WRK_CAPACITY"),
            "the complete batch exceeds the pending budget",
        )
    }
    pub(super) fn unavailable(group: Arc<str>) -> Self {
        Self::new("WRK_UNAVAILABLE", group)
    }
    pub(super) fn batch(engine: Engine, failures: Vec<Failure>) -> Self {
        Self {
            code: engine.code("CNC_BATCH", "WRK_BATCH"),
            message: "one or more jobs failed".into(),
            failures,
        }
    }
}

impl fmt::Display for BatchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.code, self.message)
    }
}
impl std::error::Error for BatchError {}

#[cfg(test)]
mod unit_tests {
    use super::*;
    use crate::ownership::OwnerError;

    #[test]
    fn worker_admission_keeps_the_actual_failure() {
        for (e, code) in [
            (OwnerError::Configuration, "WRK_CONFIG"),
            (OwnerError::Closed, "WRK_CLOSED"),
            (OwnerError::Capacity, "WRK_CAPACITY"),
            (OwnerError::Cleanup("teardown".into()), "WRK_CLEANUP"),
        ] {
            assert_eq!(BatchError::worker_admission(e).code, code);
        }
    }
}
