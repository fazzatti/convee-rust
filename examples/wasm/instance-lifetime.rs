//! Distinguish compiled code from guest memory
//!
//! Compare fresh and persistent counters and observe the state after a trap and a close.
//! From the examples directory run `cargo run --locked --quiet --features components --bin instance-lifetime`.

use convee::{prelude::*, wasm::component::Component};

#[tokio::main(flavor = "current_thread")]
async fn main() {
    // The counter lives in a mutable guest global. Fresh calls share the
    // prepared module, but each one starts with a new zero-valued counter.
    let source = include_str!("counters.wat");
    let module = wasm(Component::bytes(source.as_bytes()));
    let isolated = module.fresh().function::<(), (u32,)>("increment");
    assert_eq!(isolated(()).await.unwrap(), (1,));
    assert_eq!(isolated(()).await.unwrap(), (1,));

    // These two exports use the same live session. The empty parameter
    // tuple and single-element result tuple match the component signature.
    let owner = module.persistent(Policy::default().reopen_on_use(true));
    owner.ready().await.unwrap();
    let increment = owner.function::<(), (u32,)>("increment");
    let fail = owner.function::<(), ()>("trap");
    assert_eq!(increment(()).await.unwrap(), (1,));
    assert_eq!(increment(()).await.unwrap(), (2,));

    // The trap fails this invocation and retires its guest. A later request
    // gets a replacement. The failed call itself is never replayed.
    let fault = fail(()).await.unwrap_err();
    assert_eq!(fault.domain().unwrap().code(), "WASM_TRAP");
    assert_eq!(increment(()).await.unwrap(), (1,));

    // Closing explicitly also drops the guest. Reopening is opt-in, and a
    // later disposal permanently revokes access through retained steps.
    owner.close().await.unwrap();
    assert_eq!(increment(()).await.unwrap(), (1,));
    owner.dispose().await.unwrap();
    let closed = increment(()).await.unwrap_err();
    assert_eq!(closed.domain().unwrap().code(), "WASM_CLOSED");
    println!("Fresh 1, 1. Persistent 1, 2. After trap 1. After close 1. Disposed.");
}
