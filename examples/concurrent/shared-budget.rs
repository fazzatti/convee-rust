//! Share an admission limit between requests
//!
//! Keep a slot occupied through asynchronous cleanup, reject an overlapping batch and retry after release.
//! From the examples directory run `cargo run --locked --quiet --features async --bin shared-budget`.

use convee::prelude::*;
use std::sync::Arc;
use tokio::sync::{Notify, Semaphore};

#[tokio::main(flavor = "current_thread")]
async fn main() {
    // Hold the first job at a precise lifecycle boundary. A semaphore lets
    // the caller decide when release completes, without guessing a delay.
    let entered = Arc::new(Notify::new());
    let releases = Arc::new(Semaphore::new(0));
    let notify = Arc::clone(&entered);
    let gate = Arc::clone(&releases);
    let cleanup = plugin().async_finally(move |_: Context| {
        let notify = Arc::clone(&notify);
        let gate = Arc::clone(&gate);
        async move {
            notify.notify_one();
            gate.acquire().await.unwrap().forget();
            Ok::<_, ()>(())
        }
    });
    let read = step(|id: u32| id).as_async().with_plugin(cleanup);

    // A shared limit applies to all calls through this definition. The first
    // job still counts against max_pending while its finalizer is running.
    let pool = concurrent(read)
        .capacity_scope(CapacityScope::Shared)
        .max_pending(1)
        .concurrency(1)
        .split(|h, id| h.job(id))
        .join_values();
    let first = pool.start(&Context::new(()), 1);
    entered.notified().await;
    let busy = pool(2).await.unwrap_err();
    assert_eq!(busy.domain().unwrap().code, "CNC_CAPACITY");

    // Give one permit to the first cleanup and one to the retry. Rejection
    // did not queue a duplicate job, so the caller owns the retry decision.
    releases.add_permits(2);
    assert_eq!(first.await.unwrap(), 1);
    assert_eq!(pool(2).await.unwrap(), 2);
    println!("Busy during cleanup. Retry admitted after release.");
}
