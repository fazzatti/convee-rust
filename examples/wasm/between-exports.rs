//! Keep a hook between two guest functions
//!
//! Prepare a component once and bind its arithmetic exports to two independent steps.
//! From the examples directory run `cargo run --locked --quiet --features components --bin between-exports`.

use convee::{prelude::*, wasm::component::Component};

#[tokio::main(flavor = "current_thread")]
async fn main() {
    // Include a small, readable component in the binary. The same API can
    // load component bytes from disk. Preparation is lazy until preload.
    let source = include_str!("counters.wat");
    let module = wasm(Component::bytes(source.as_bytes()));
    module.preload().await.unwrap();

    // Bind separate exports so host rules can still inspect and change
    // values between calls. Input 3 becomes 6, then 7 at the output hook.
    let exports = module.fresh();
    let double = exports
        .unary::<u32, u32>("double")
        .with_plugin(plugin().on_output(|v: u32| v + 1));
    let square = exports.unary::<u32, u32>("square");

    // The next export receives 7. A retained intermediate proves that the
    // host saw the adjusted result even though both bodies ran in WASM.
    let total = pipe(double.clone()).then(square);
    let ctx = Context::with_capture((), Capture::Outputs);
    let answer = total.run_with(&ctx, 3).await.unwrap();
    let middle = ctx.output_of(&double).unwrap();
    assert_eq!((*middle, answer), (7, 49));
    println!("Double 3, add one in Rust, square {middle} in WASM = {answer}.");
}
