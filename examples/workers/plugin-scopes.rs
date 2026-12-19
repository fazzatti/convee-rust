//! Place plugins on the caller or the worker
//!
//! Follow a batch through a whole-batch hook, caller-side dispatch and worker-side transformation.
//! From the examples directory run `cargo run --locked --quiet --features threads --bin plugin-scopes`.

use convee::prelude::*;
use std::thread;

#[tokio::main(flavor = "current_thread")]
async fn main() {
    // Capture the caller's thread ID for a deterministic placement check.
    // A worker-side hook runs on the dedicated thread before doubling.
    let caller = thread::current().id();
    let remote = step(|n: u32| n * 2).with_plugin(plugin().on_input(move |n: u32| {
        assert_ne!(thread::current().id(), caller);
        n + 1
    }));

    // A plugin on the worker definition wraps each dispatch on the caller.
    // It sees replies 4 and 6, and adds ten to each of those values.
    let dispatch = worker(remote)
        .count(2)
        .with_plugin(plugin().on_output(move |n: u32| {
            assert_eq!(thread::current().id(), caller);
            n + 10
        }));

    // The outer plugin sees one aggregate after both replies reach join.
    // Grouping, per-job decoration and batch formatting are distinct policies.
    let score = parallel(dispatch)
        .split(|h, pair: [u32; 2]| pair.map(|n| h.job(n)))
        .join(|[a, b]| a + b)
        .with_plugin(plugin().on_output(|total: u32| total * 3));

    let result = score([1, 2]).await.unwrap();
    assert_eq!(result, 90);
    println!("Worker replies 4 and 6. Dispatch adds 20. Batch result {result}.");
}
