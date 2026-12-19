//! Check a tuple and handle a domain error
//!
//! One typed input can carry several arguments, including values that make the operation fail.
//! From the examples directory run `cargo run --locked --quiet --bin typed-input`.

use convee::prelude::*;

// The two arguments form one (u32, u32) input at the call site. Checked
// multiplication gives us the same failure in debug and release builds.
#[step(id = "pixels")]
fn area(width: u32, height: u32) -> Result<u32, &'static str> {
    width.checked_mul(height).ok_or("image too large")
}

fn main() {
    // A small image fits. A successful call yields just the number of pixels.
    let pixels = area((640, 480)).unwrap();
    assert_eq!(pixels, 307_200);

    // A bad size is an expected domain outcome. Inspect it without parsing
    // a display message or trying to allocate an image of that size.
    let failure = area((u32::MAX, 2)).unwrap_err();
    let reason = failure
        .domain()
        .expect("the checked multiply rejected this");
    assert_eq!(*reason, "image too large");
    println!("{pixels} pixels. Oversize request rejected with {reason}.");
}
