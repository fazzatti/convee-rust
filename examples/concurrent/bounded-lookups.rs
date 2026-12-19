//! Overlap I/O and preserve request order
//!
//! Run four lookups through two slots and prove that join receives request order even when the second finishes first.
//! From the examples directory run `cargo run --locked --quiet --features async --bin bounded-lookups`.

use convee::prelude::*;
use std::sync::Arc;
use tokio::sync::Notify;

#[tokio::main(flavor = "current_thread")]
async fn main() {
    // A signal makes the example deterministic. The first lookup waits for
    // the second. A single slot could never make progress on this fixture.
    let ready = Arc::new(Notify::new());
    let lookup = async_step(move |id: u32| {
        let ready = Arc::clone(&ready);
        async move {
            match id {
                1 => ready.notified().await,
                2 => ready.notify_one(),
                _ => tokio::task::yield_now().await,
            }
            Ok::<_, ()>(format!("record-{id}"))
        }
    });

    // Up to two jobs from this group can run at once. Four pending slots
    // admit the complete batch including work waiting for a running slot.
    let fetch = concurrent(task(lookup).named("lookup").concurrency(2))
        .max_pending(4)
        .split(|jobs, ids: Vec<u32>| jobs.jobs(ids))
        .join_values();

    // Bound this demonstration too. If the fixture loses its second job,
    // fail with a clear message instead of leaving a waiter behind forever.
    let rows = tokio::time::timeout(std::time::Duration::from_secs(5), fetch(vec![1, 2, 4, 3]))
        .await
        .expect("the pair must be able to overlap")
        .unwrap();
    assert_eq!(rows, ["record-1", "record-2", "record-4", "record-3"]);
    println!("{}", rows.join(" / "));
}
