//! Wrap an existing function
//!
//! Convert a page count to sheets while keeping the function usable on its own.
//! From the examples directory run `cargo run --locked --quiet --bin first-step`.

use convee::prelude::*;

// A duplex printer uses both sides. Rounding up gives the last odd page a sheet.
fn sheets(pages: u32) -> u32 {
    pages.div_ceil(2)
}

fn main() {
    // Wrap the function once. A stable name lets a pipeline identify this operation.
    let duplex = step(sheets).named("duplex");

    // Call the step like the original function. Even an infallible body returns
    // an Outcome, so adding hooks later keeps the same calling convention.
    let pages = 7;
    let needed = duplex(pages).expect("the printer calculation should succeed");
    assert_eq!(needed, 4);
    assert_eq!(needed, sheets(pages));

    // Reusing a definition starts another invocation with its own input.
    let empty = duplex(0).unwrap();
    assert_eq!(empty, 0);
    println!("{pages} pages need {needed} sheets. Empty job needs {empty}.");
}
