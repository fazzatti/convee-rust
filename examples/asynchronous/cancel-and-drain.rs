//! Cancel work and wait for cleanup
//!
//! Signal a child invocation, await its finalizer and keep its parent context usable.
//! From the examples directory run `cargo run --locked --quiet --features async --bin cancel-and-drain`.

use convee::prelude::*;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

#[tokio::main(flavor = "current_thread")]
async fn main() {
    // The body cooperates by waiting on its own signal. A real reader might
    // race this signal against a socket read or check it between chunks.
    let listen = async_step_with(|(): (), ctx: Context| async move {
        ctx.cancellation().cancelled().await;
        Err::<(), _>("listener stopped")
    });

    // A shared flag gives the caller a deterministic observation of cleanup.
    // Cloning the handle keeps the caller and finalizer on the same flag.
    let released = Arc::new(AtomicBool::new(false));
    let observed = Arc::clone(&released);
    let managed =
        listen.with_plugin(plugin().on_finally(move || observed.store(true, Ordering::Release)));

    // start submits eagerly. cancel_and_wait returns after the child has
    // finished its actual cleanup, even if cancellation came immediately.
    let context = Context::new(());
    let handle = managed.start(&context, ());
    let error = handle.cancel_and_wait().await.unwrap_err();
    assert_eq!(error.domain(), Some(&"listener stopped"));
    assert!(released.load(Ordering::Acquire));
    assert!(context.check_cancelled().is_ok());
    println!("Child stopped. Lease released. Parent still active.");
}
