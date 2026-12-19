//! Retry only an explicitly transient failure
//!
//! Keep a typed retry policy outside a single read attempt and stop immediately on permanent rejection.
//! From the examples directory run `cargo run --locked --quiet --features async --bin bounded-retry`.

use convee::prelude::*;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

// The domain identifies the one error it is safe to retry. A real remote
// write would need an idempotency guarantee before it could use this policy.
#[derive(Debug, PartialEq)]
enum Lookup {
    Busy,
    Unknown,
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    // A deterministic fixture reports Busy on the first valid read. Count
    // body entries so we can check how often the retry policy actually ran.
    let calls = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&calls);
    let read = try_step(move |key: u8| {
        let index = seen.fetch_add(1, Ordering::SeqCst);
        match (key, index) {
            (7, 0) => Err(Lookup::Busy),
            (7, _) => Ok("ready"),
            _ => Err(Lookup::Unknown),
        }
    });

    // Capture the undecorated step. Calling the derived definition from
    // its own recovery hook would re-enter the policy and lose the bound.
    let once = read.clone();
    let retry = plugin().async_error(
        move |error: ConveeError<Lookup>, input: Arc<u8>| {
            let once = once.clone();
            async move {
                // Preserve runtime and cleanup diagnostics. Repeating the
                // operation makes sense here only for a clean Busy failure.
                if error.domain() != Some(&Lookup::Busy) || !error.cleanup.is_empty() {
                    return Err(error);
                }
                tokio::task::yield_now().await;
                once(*input)
            }
        },
    );

    // A transient read takes two attempts. The permanent failure consumes
    // just one more call, so the final counter should be exactly three.
    let reliable = read.as_async().with_plugin(retry);
    assert_eq!(reliable(7).await.unwrap(), "ready");
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    let unknown = reliable(9).await.unwrap_err();
    assert_eq!(unknown.domain(), Some(&Lookup::Unknown));
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    println!("Busy recovered in two reads. Unknown stopped after one.");
}
