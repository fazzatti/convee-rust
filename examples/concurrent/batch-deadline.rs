//! Drain a cancelled batch after its deadline
//!
//! Give a job the batch signal so it can cooperate with a deadline and finish cleanup.
//! From the examples directory run `cargo run --locked --quiet --features async --bin batch-deadline`.

use convee::prelude::*;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

#[tokio::main(flavor = "current_thread")]
async fn main() {
    // Waiting on the batch's signal models an operation that cannot finish
    // normally. A deadline must interrupt the wait through that signal.
    let watch = async_step(|signal: Cancellation| async move {
        signal.cancelled().await;
        Ok::<_, ()>(())
    });

    // Outer cleanup runs once even when the join never produces a result.
    let done = Arc::new(AtomicBool::new(false));
    let released = Arc::clone(&done);
    let bounded = concurrent(watch)
        .timeout(Duration::from_millis(25))
        .split(|task, (): ()| task.job(task.signal()))
        .join_values()
        .with_plugin(plugin().on_finally(move || {
            released.store(true, Ordering::Release);
        }));

    // The child observed cancellation. Its successful return does not
    // override the batch deadline. Never assert an exact wall-clock duration.
    let failure = bounded(()).await.unwrap_err();
    let code = failure.domain().unwrap().code;
    assert_eq!(code, "CNC_TIMEOUT");
    assert!(done.load(Ordering::Acquire));
    println!("{code} after cooperative cancellation and cleanup.");
}
