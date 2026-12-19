//! Run three execution models in one pipeline
//!
//! Gather measurements concurrently, reuse a native worker and call an isolated component before applying a final policy.
//! From the examples directory run `cargo run --locked --quiet --features threads,components --bin processing-line`.

use convee::{prelude::*, wasm::component::Component};

#[tokio::main(flavor = "current_thread")]
async fn main() {
    // Each request carries two readings. A local asynchronous calibration
    // simulates separate sensor reads, then the join produces a single total.
    let sample = async_step(|n: u16| async move {
        tokio::task::yield_now().await;
        Ok::<_, ()>(u32::from(n))
    });
    let gather = concurrent(sample)
        .split(|h, inputs: [u16; 2]| inputs.map(|n| h.job(n)))
        .join(|[a, b]| a + b);

    // Move the adjustment to a dedicated worker. A real application could
    // run a CPU-heavy filter here. Keep its owner across two samples.
    let filter = step(|sum: u32| sum.saturating_sub(1));
    let owner = parallel(worker(filter))
        .split(|h, sum| h.job(sum))
        .join_values()
        .persistent(Policy::default());
    owner.ready().await.unwrap();

    // Share prepared component code while giving each request fresh guest
    // state. Name the export so the host can inspect its output later.
    let module = wasm(Component::bytes(
        include_bytes!("../wasm/counters.wat").as_slice(),
    ));
    let scale = module.fresh().unary::<u32, u32>("double").named("scale");
    let process = pipe(gather)
        .then(owner.step())
        .then(scale.clone())
        .with_plugin(plugin().on_output(|n: u32| n.min(20)));

    // First the raw value fits. Then a hook caps the second value. Store
    // outcomes before disposal so cleanup also runs on a failed invocation.
    let ctx = Context::with_capture((), Capture::Outputs);
    let first = process.run_with(&ctx, [3, 4]).await;
    let second = process.run_with(&ctx, [8, 7]).await;
    owner.dispose().await.unwrap();
    let raw = ctx.output_of(&scale).unwrap();
    assert_eq!((first.unwrap(), second.unwrap(), *raw), (12, 20, 28));
    println!("First 12. Second capped at 20. Guest returned {raw}.");
}
