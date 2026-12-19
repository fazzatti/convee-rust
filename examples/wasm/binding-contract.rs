//! Implement engine-neutral bindings
//!
//! Exercise the adapter contract with an in-memory session that distinguishes a declared error from a retired session.
//! From the examples directory run `cargo run --locked --quiet --features async,bindings --bin binding-contract`.

use convee::prelude::*;
use convee::wasm::{Bindings, Fault, Session};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

// This lesson isolates the adapter API with a Rust test double. No component
// executes here. See between-exports for a real Wasmtime guest.
struct Library(Arc<AtomicUsize>);

struct Guest {
    remaining: u32,
    released: Arc<AtomicUsize>,
}

impl Bindings for Library {
    type Prepared = u32;
    type Guest = Guest;

    fn prepare(&self) -> Result<u32, Fault> {
        // A real backend loads and prepares a module at this boundary.
        // The fixture uses a fixed starting quota as the reusable artifact.
        Ok(5)
    }

    fn instantiate(&self, prepared: &u32) -> Result<Guest, Fault> {
        // Only the initial value is shared. Each new guest owns its balance.
        Ok(Guest {
            remaining: *prepared,
            released: Arc::clone(&self.0),
        })
    }
}

impl Session for Guest {
    fn dispose(self) -> Result<(), Fault> {
        // Make disposal visible so the caller can verify exactly one release.
        self.released.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let released = Arc::new(AtomicUsize::new(0));
    let module = wasm(Library(Arc::clone(&released)));
    let owner = module.persistent(Policy::default());

    // A declared rejection leaves state intact. Use a Fault for an engine
    // malfunction that makes it unsafe to reuse a session.
    let spend = owner.step("spend", |guest, units: u32| {
        let next = guest
            .remaining
            .checked_sub(units)
            .ok_or(WasmError::Application("over quota"))?;
        guest.remaining = next;
        Ok(next)
    });
    assert_eq!(spend(3).await.unwrap(), 2);
    let rejected = spend(4).await.unwrap_err();
    assert!(matches!(
        rejected.domain(),
        Some(WasmError::Application("over quota"))
    ));

    // The next successful call proves that the same session survived.
    assert_eq!(spend(1).await.unwrap(), 1);
    owner.dispose().await.unwrap();
    assert_eq!(released.load(Ordering::SeqCst), 1);
    println!("Quota 5 to 2. Rejected 4. Remaining 1. One disposal.");
}
