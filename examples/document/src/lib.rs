//! One source of truth for native and component consumers.
use convee::prelude::*;
use std::sync::atomic::{AtomicU32, Ordering};

#[step]
pub fn normalize(text: &str) -> String {
    text.trim().to_lowercase()
}

#[step]
pub fn count_words(text: &str) -> u32 {
    text.split_whitespace().count() as u32
}

#[pipe]
pub fn summary() {
    pipe(normalize).then(count_words)
}

#[step]
pub fn divide(total: u32, count: u32) -> Result<u32, String> {
    total.checked_div(count).ok_or_else(|| "zero".into())
}

#[step]
pub fn reverse(mut bytes: Vec<u8>) -> Vec<u8> {
    bytes.reverse();
    bytes
}

#[step]
pub fn increment() -> u32 {
    static CALLS: AtomicU32 = AtomicU32::new(0);
    CALLS.fetch_add(1, Ordering::Relaxed).wrapping_add(1)
}

#[step]
fn fail() -> u32 {
    panic!("intentional guest fault")
}

#[cfg(target_arch = "wasm32")]
mod component {
    use super::*;

    wit_bindgen::generate!();
    struct Document;

    impl Guest for Document {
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
