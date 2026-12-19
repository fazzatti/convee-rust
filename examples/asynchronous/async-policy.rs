//! Recover asynchronously with context
//!
//! Consult a fallback value only when a failed request is eligible for recovery.
//! From the examples directory run `cargo run --locked --quiet --features async --bin async-policy`.

use convee::prelude::*;
use std::sync::Arc;

#[tokio::main(flavor = "current_thread")]
async fn main() {
    // This synchronous source is offline. Lift it to async because the
    // fallback policy needs to suspend while fetching a cached copy.
    let source = try_step(|id: u32| Err::<String, _>(id)).as_async();
    let cache = plugin().async_error_with(
        |error: ConveeError<u32>, id: Arc<u32>, ctx: Context<String>| async move {
            // The effective input survives the await. A cache miss should
            // propagate the original typed error and its diagnostic trace.
            tokio::task::yield_now().await;
            if *id == 7 {
                Ok(ctx.state().clone())
            } else {
                Err(error)
            }
        },
    );

    // Attach the policy locally. The original source remains independently
    // callable. An output hook also runs after a successful recovery.
    let cached = source
        .with_plugin(cache)
        .with_plugin(plugin().on_output(|s: String| format!("cache/{s}")));
    let ctx = Context::new(String::from("map"));
    let hit = cached.run_with(&ctx, 7).await.unwrap();
    let miss = cached.run_with(&ctx, 8).await.unwrap_err();
    assert_eq!(hit, "cache/map");
    assert_eq!(miss.domain(), Some(&8));
    assert!(source(7).await.is_err());
    println!("{hit} recovered. Request 8 propagated its original error.");
}
