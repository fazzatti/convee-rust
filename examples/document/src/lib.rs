//! One source of truth for native and component consumers.
use convee::prelude::*;
use std::sync::atomic::{AtomicU32, Ordering};

// The host may want to edit normalized text before counting. Keep this
// transformation callable on its own as well as inside the pipeline.
#[step]
pub fn normalize(text: &str) -> String {
    text.trim().to_lowercase()
}

// Count Unicode whitespace-delimited words. Borrowing keeps the input
// available to any other native reader or retained snapshot.
#[step]
pub fn count_words(text: &str) -> u32 {
    text.split_whitespace().count() as u32
}

// A host can also ask for the complete calculation in one component call.
// The host cannot insert its own hook between the two children in this form.
#[pipe]
pub fn summary() {
    normalize;
    count_words;
}

// WIT result carries a recoverable application failure. The host can handle
// a zero divisor and continue using a persistent guest.
#[step]
pub fn divide(total: u32, count: u32) -> Result<u32, String> {
    total.checked_div(count).ok_or_else(|| "zero".into())
}

// Return an owned byte vector. The host checks that a later, larger call
// cannot invalidate this first result when guest memory grows.
#[step]
pub fn reverse(mut bytes: Vec<u8>) -> Vec<u8> {
    bytes.reverse();
    bytes
}

// Every component instance gets a fresh global. Repeated calls distinguish
// isolated instances from one persistent instance without measuring time.
#[step]
pub fn increment() -> u32 {
    static CALLS: AtomicU32 = AtomicU32::new(0);
    CALLS.fetch_add(1, Ordering::Relaxed).wrapping_add(1)
}

// The guest's aborting panic profile turns this deliberate fault into a
// trap. Exercise it only in the host tests that expect replacement.
#[step]
fn fail() -> u32 {
    panic!("intentional guest fault")
}

#[cfg(target_arch = "wasm32")]
mod component {
    use super::*;

    // Generate the Guest trait from wit/world.wit. The native build skips
    // these bindings so the same steps can run under cargo test.
    wit_bindgen::generate!();
    struct Document;

    impl Guest for Document {
        // Map only the declared exports. The try form keeps the domain
        // failure from divide distinct from the framework's trap path.
        export_steps! {
            fn normalize(text: String) -> String = super::normalize;
            fn count_words(text: String) -> u32 = super::count_words;
            fn summary(text: String) -> u32 = super::summary;
            try fn divide(total: u32, count: u32) -> Result<u32, String> = super::divide;
            fn reverse(bytes: Vec<u8>) -> Vec<u8> = super::reverse;
            fn increment() -> u32 = super::increment;
            fn trap() -> u32 = super::fail;
        }
    }
    export!(Document);
}
