//! Cooperative cancellation and runtime-independent execution services.
use std::sync::{Arc, atomic::{AtomicBool, Ordering}};
use event_listener::Event;

/// Cooperative cancellation signal. Clones share the same request.
#[derive(Clone, Default)]
pub struct Cancellation(Arc<Signal>);

#[derive(Default)]
struct Signal {
    cancelled: AtomicBool,
    event: Event,
}

/// Returned by a cooperative cancellation checkpoint.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Cancelled;

impl Cancellation {
    /// Mark the invocation cancelled. Repeated requests are harmless.
    pub fn cancel(&self) {
        self.0.cancelled.store(true, Ordering::Release);
        self.0.event.notify(usize::MAX);
    }

    /// Return the current cancellation status.
    pub fn check(&self) -> Result<(), Cancelled> {
        if self.0.cancelled.load(Ordering::Acquire) { Err(Cancelled) } else { Ok(()) }
    }

    /// Wait for a request from any owner without missing an early signal.
    pub async fn cancelled(&self) {
        let event = self.0.event.listen();
        if self.check().is_ok() {
            event.await;
        }
    }
}
