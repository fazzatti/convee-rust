//! Build a pipeline from closures
//!
//! Turn a line of inventory data into a label, then nest the same conversion in an export.
//! From the examples directory run `cargo run --locked --quiet --bin compose`.

use convee::prelude::*;

fn main() {
    // Keep syntax errors at the boundary. Later steps only accept numbers.
    let quantity = try_step(|line: String| line.trim().parse::<u32>()).named("quantity");

    // Both closures know exactly what the preceding child returns. The compiler
    // will reject a formatter that expects the original String here.
    let packs = step(|units: u32| units.div_ceil(6)).named("packs");
    let label = step(|n: u32| format!("{n} cartons")).named("label");
    let packing = pipe(quantity).then(packs).then(label).named("packing");

    // A complete pipeline is itself a step. Add an export-only operation
    // without changing the label used on the warehouse floor.
    let export = chain![packing.clone(), step(|s: String| format!("OUT,{s}"))];
    let local = packing(" 13 ".into()).unwrap();
    let row = export(" 13 ".into()).unwrap();
    assert_eq!(local, "3 cartons");
    assert_eq!(row, "OUT,3 cartons");

    // The first failure stops both levels. No plausible label is produced.
    assert!(export("?".into()).is_err());
    println!("{local} / {row}");
}
