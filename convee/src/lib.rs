#![doc = include_str!("../README.md")]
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
pub use parallel::{
    Worker, WorkerError, WorkerSlot, parallel, worker, worker_in, worker_with, worker_with_signal,
    worker_with_slot,
};
pub mod step;
#[cfg(feature = "wasm")]
pub mod wasm;
#[cfg(feature = "wasm")]
pub use wasm::{WasmError, wasm};

pub use batch::{BatchError, CapacityScope, Failure, Job, Rejection, Settled};
pub use concurrent::{concurrent, task};
pub use context::{Capture, Context, RunContext, Snapshot, Store};
pub use error::{Cause, ConveeError, Diagnostic, Domain, Either, Frame, FrameKind, Outcome, Phase};
pub use pipe::{Pipe, pipe};
pub use plugin::{Plugin, Recovery, plugin};
pub use runtime::{Cancellation, Cancelled, Running, Runtime, RuntimeError};
pub use step::{
    Async, Data, Immediate, Merge, Mode, Plan, Process, State, Step, Unit, async_step,
    async_step_with, step, step_mut, step_ref, step_with, try_step, try_step_mut, try_step_ref,
    try_step_with,
};

#[cfg(feature = "macros")]
pub use convee_macros::{pipe, plugin, step};

/// Common constructors, traits and macro names.
pub mod prelude {
    pub use crate::Policy;
    pub use crate::{
        BatchError, Cancellation, CapacityScope, Capture, Cause, Context, ConveeError, Either, Job,
        Outcome, Phase, Recovery, RunContext, Running, Runtime, Settled, Step, async_step,
        async_step_with, chain, concurrent, export_steps, pipe, plugin, step, step_mut, step_ref,
        step_with, task, try_step, try_step_mut, try_step_ref, try_step_with,
    };
    #[cfg(feature = "wasm")]
    pub use crate::{WasmError, wasm};
    #[cfg(feature = "parallel")]
    pub use crate::{
        WorkerError, WorkerSlot, parallel, worker, worker_in, worker_with, worker_with_signal,
        worker_with_slot,
    };
}
