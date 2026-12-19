//! Reject oversized input and bound guest execution
//!
//! Configure source limits and a fuel budget, then exercise success and rejection independently.
//! From the examples directory run `cargo run --locked --quiet --features components --bin component-limits`.

use convee::prelude::*;
use convee::wasm::component::{
    Component,
    wasmtime::{Config, Engine},
};

#[tokio::main(flavor = "current_thread")]
async fn main() {
    // Source length is checked before compilation. Make the policy one byte
    // too small to demonstrate a deterministic loading error.
    let source = include_str!("counters.wat");
    let too_small = Component::bytes(source.as_bytes()).max_source_bytes(source.len() - 1);
    let rejected = wasm(too_small).preload().await.unwrap_err();
    assert_eq!(rejected.code, "WASM_LOAD");

    // Guest fuel must be enabled in the engine and replenished by the host
    // for each call. This fixture needs little work and has no host imports.
    let engine = Engine::new(Config::new().consume_fuel(true)).unwrap();
    let bounded = Component::bytes(source.as_bytes())
        .max_source_bytes(source.len())
        .engine(engine)
        .fuel_per_call(1000);

    // Keep a live session so both calls exercise per-call metering. The
    // owner is explicitly disposed before the application exits.
    let owner = wasm(bounded).persistent(Policy::default());
    let square = owner.unary::<u32, u32>("square");
    assert_eq!(square(5).await.unwrap(), 25);
    assert_eq!(square(7).await.unwrap(), 49);
    owner.dispose().await.unwrap();
    println!("Oversize source rejected. Metered squares = 25, 49.");
}
