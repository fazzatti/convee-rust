//! A bounded diagnostic projection. Never serializes type-erased sources.

use super::{Cause, ConveeError, Diagnostic, Frame, FrameKind, Phase};
use std::{
    fmt,
    panic::{AssertUnwindSafe, catch_unwind},
};

struct Limited {
    value: String,
    remaining: usize,
}

impl fmt::Write for Limited {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for ch in s.chars() {
            self.remaining = crate::core::next_character(self.remaining)?;
            self.value.push(ch);
        }
        Ok(())
    }
}

// Application formatting can fail or panic. Lifecycle cleanup must still run.
pub(crate) fn bounded(args: fmt::Arguments<'_>) -> String {
    let mut out = Limited {
        value: String::new(),
        remaining: 1024,
    };
    match catch_unwind(AssertUnwindSafe(|| fmt::write(&mut out, args))) {
        Ok(Ok(())) => out.value,
        Ok(Err(_)) if out.remaining == 0 => out.value,
        _ => String::from("diagnostic unavailable"),
    }
}

/// Copy of a trace location, truncating long identifiers.
///
/// Use the run and invocation IDs to correlate records. Names are truncated to 1,024
/// characters and need not be unique after truncation.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct ReportFrame {
    /// Originating run, including across child contexts.
    pub root_run_id: u64,
    /// Root or child run.
    pub run_id: u64,
    /// The execution boundary that created this frame.
    pub kind: FrameKind,
    /// Unique scope for this invocation.
    pub invocation_id: u64,
    /// Step or pipe name.
    pub step: String,
    /// Optional plugin name.
    pub plugin: Option<String>,
    /// Stage of execution.
    pub phase: Phase,
}

impl From<&Frame> for ReportFrame {
    fn from(f: &Frame) -> Self {
        Self {
            root_run_id: f.root_run_id,
            run_id: f.run_id,
            kind: f.kind,
            invocation_id: f.invocation_id,
            step: bounded(format_args!("{}", f.step)),
            plugin: f.plugin.as_ref().map(|id| bounded(format_args!("{id}"))),
            phase: f.phase,
        }
    }
}

/// One cleanup failure in a diagnostic report.
///
/// The projection contains a location, code and bounded message. Access the original typed
/// cause through the source error before projecting.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct ReportFailure {
    /// Stable SDK code.
    pub code: &'static str,
    /// Diagnostic detail with no native payload.
    pub message: String,
    /// Where cleanup failed.
    pub frame: ReportFrame,
}
impl From<&Diagnostic> for ReportFailure {
    fn from(d: &Diagnostic) -> Self {
        Self {
            code: d.code,
            message: bounded(format_args!("{}", d.message)),
            frame: (&d.frame).into(),
        }
    }
}

/// Lossy logging view with bounded strings and at most 100 entries per list.
/// Messages can contain sensitive application data. Enable the `serde` feature
/// to serialize this view. It is deliberately write-only.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct Report {
    /// Overall code, including a cleanup override if applicable.
    pub code: &'static str,
    /// Domain or runtime detail, absent for a cleanup-only failure.
    pub primary: Option<String>,
    /// Original location first, then enclosing steps and pipelines.
    pub trace: Vec<ReportFrame>,
    /// Cleanup diagnostics in invocation order.
    pub cleanup: Vec<ReportFailure>,
    /// Number of trace and cleanup entries beyond the collection limit.
    pub omitted: usize,
}

impl<E: fmt::Debug> ConveeError<E> {
    /// Project this failure to bounded diagnostics. The original remains intact.
    /// Formatting uses the domain error's Debug implementation. Only use
    /// trusted formatters and apply your own logging and redaction policy.
    pub fn report(&self) -> Report {
        let (trace, extra_trace) = crate::core::diagnostic_width(self.trace.len());
        let (cleanup, extra_cleanup) = crate::core::diagnostic_width(self.cleanup.len());
        Report {
            code: self.code(),
            primary: self.cause.as_ref().map(|cause| match cause {
                Cause::Runtime(d) => bounded(format_args!("{} {}", d.code, d.message)),
                Cause::Domain(e) => bounded(format_args!("{e:?}")),
            }),
            trace: self
                .trace
                .iter()
                .take(trace)
                .map(ReportFrame::from)
                .collect(),
            cleanup: self
                .cleanup
                .iter()
                .take(cleanup)
                .map(ReportFailure::from)
                .collect(),
            omitted: extra_trace + extra_cleanup,
        }
    }
}
