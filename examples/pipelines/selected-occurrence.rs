//! Edit one use of a repeated step
//!
//! Apply a correction after the second of three identical increments, then undo it.
//! From the examples directory run `cargo run --locked --quiet --bin selected-occurrence`.

use convee::prelude::*;

// Reuse the same definition three times. Its repeated occurrences can be
// selected separately even though each one has the same input and output.
#[step]
fn advance(position: u32) -> u32 {
    position + 1
}

#[pipe]
fn walk() {
    advance;
    advance;
    advance;
}

fn main() {
    // Only the second stop gets the multiplier. The third advance consumes
    // that adjusted value, so the route from zero is 1, 2, 20, 21.
    let bonus = plugin().named("bonus").on_output(|n: u32| n * 10);
    let adjusted = walk.steps().advance_2().with_plugin(bonus);

    // Undo the correction on the same occurrence without mutating the route
    // another caller might still hold. All three versions remain callable.
    let restored = adjusted.steps().advance_2().without_plugin("bonus");
    let stops = (walk(0).unwrap(), adjusted(0).unwrap(), restored(0).unwrap());
    assert_eq!(stops, (3, 21, 3));
    println!("Original / adjusted / restored = {stops:?}");
}
