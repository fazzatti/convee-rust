//! Typed Rust processes, lifecycle plugins and composable pipelines.
#![deny(missing_docs)]
extern crate self as convee;

pub mod batch;
pub mod concurrent;
pub mod context;
mod core;
pub mod error;
pub mod guest;
pub mod ownership;
#[cfg(feature = "parallel")]
pub mod parallel;
pub mod pipe;
pub mod plugin;
pub mod runtime;
pub use ownership::Policy;
#[cfg(feature = "parallel")]
pub use parallel::{Worker, WorkerError, parallel, worker, worker_in, worker_with};
pub mod step;
#[cfg(feature="wasm")]
pub mod wasm;
#[cfg(feature="wasm")]
pub use wasm::{wasm,WasmError};

pub use batch::{BatchError, CapacityScope, Failure, Job, Rejection, Settled};
pub use concurrent::{concurrent, task};
pub use context::{Capture, Context, RunContext, Snapshot, Store};
pub use error::{Cause, ConveeError, Diagnostic, Domain, Either, Frame, Outcome, Phase};
pub use pipe::{Pipe, pipe};
pub use plugin::{Plugin, Recovery, plugin};
pub use runtime::{Cancellation, Cancelled, Runtime, RuntimeError, Running};
pub use step::{
    Async, Data, Immediate, Merge, Mode, Plan, Process, State, Step, Unit, async_step, step,
    try_step,step_with,try_step_with,async_step_with,
};

#[cfg(feature = "macros")]
pub use convee_macros::{pipe, plugin, step};

/// Common constructors, traits and macro names.
pub mod prelude {
    #[cfg(feature="wasm")]
    pub use crate::{wasm,WasmError};
    pub use crate::Policy;
    pub use crate::{
        BatchError, Cancellation, CapacityScope, Capture, Cause, Context, ConveeError, Either, Job,
        Outcome, Phase, Recovery, RunContext, Running, export_steps, Runtime, Settled, Step, async_step, chain,
        concurrent, pipe, plugin, step, task, try_step,step_with,try_step_with,async_step_with,
    };
    #[cfg(feature = "parallel")]
    pub use crate::{WorkerError, parallel, worker, worker_in, worker_with};
}
