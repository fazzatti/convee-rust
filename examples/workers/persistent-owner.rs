//! Reuse a worker and reopen it deliberately
//!
//! Keep worker-local state across calls, release idle resources and permanently dispose of the owner.
//! From the examples directory run `cargo run --locked --quiet --features threads --bin persistent-owner`.

use convee::prelude::*;
use std::time::Duration;

#[tokio::main(flavor = "current_thread")]
async fn main() {
    // Initialization runs once per slot. One slot makes the counter a
    // deterministic way to observe a worker's lifetime across requests.
    let sequence = worker_with(|| {
        let mut next = 0u32;
        Ok::<_, ()>(move |(): (), _: &Context| {
            next += 1;
            Ok::<_, ()>(next)
        })
    });

    // The optional idle timeout handles long gaps. Close explicitly here
    // so the demonstration never relies on waiting for a wall clock timer.
    let policy = Policy::default()
        .idle_timeout(Duration::from_secs(60))
        .reopen_on_use(true);
    let owner = parallel(sequence)
        .split(|h, (): ()| h.job(()))
        .join_values()
        .persistent(policy);
    owner.ready().await.unwrap();
    let issue = owner.step();

    // Two calls share the slot. Successful close moves this owner to a
    // dormant state because we opted into reopening.
    let first = issue(()).await.unwrap();
    let second = issue(()).await.unwrap();
    let generation = owner.status().generation;
    owner.close().await.unwrap();

    // Calling the same step constructs a fresh generation. Dispose remains
    // terminal even though ordinary close allowed automatic reopening.
    let fresh = issue(()).await.unwrap();
    assert!(owner.status().generation > generation);
    owner.dispose().await.unwrap();
    assert!(issue(()).await.is_err());
    assert_eq!((first, second, fresh), (1, 2, 1));
    println!("Warm calls {first}, {second}. After close {fresh}. Disposed permanently.");
}
