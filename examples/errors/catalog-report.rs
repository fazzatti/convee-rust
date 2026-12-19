//! Identify an error and serialize a report
//!
//! Match a known failure by catalog identity and log a small, explicit summary.
//! From the examples directory run `cargo run --locked --quiet --features reports --bin catalog-report`.

use convee::error::{ErrorCatalog, ErrorKind};
use convee::prelude::*;

// Catalog identity stays stable when messages evolve. A second service can
// reuse the same short code without claiming this application's error.
const ORDERS: ErrorCatalog = ErrorCatalog::new("order", "shop/checkout");
const MISSING: ErrorKind<u64> = ORDERS.define("MISSING", "Order unavailable");

fn main() {
    // Keep structured metadata for the caller. A support screen can change
    // the wording without forcing callers to parse that wording.
    let read = try_step(|id: u64| {
        Err::<String, _>(MISSING.create(id).with_message("Order expired"))
    });
    let error = read(42).unwrap_err();
    let cause = error.domain().unwrap();
    assert!(MISSING.matches(cause));
    assert_eq!(cause.meta, 42);

    // The serde feature projects diagnostics into JSON. Verify serialization
    // locally, then print only fields selected for this public example.
    let json = serde_json::to_value(error.report()).unwrap();
    assert!(json.is_object());
    println!("{} / {}", cause.kind().code, cause.message());
}
