//! Validate, edit and borrow a document
//!
//! Keep a single owned String across three steps without making callers work with references.
//! From the examples directory run `cargo run --locked --quiet --bin borrow-edit`.

use convee::prelude::*;

// Validation reads the text. The pass option forwards it unchanged on success.
#[step(pass)]
fn nonempty(text: &str) -> Result<(), &'static str> {
    if text.trim().is_empty() {
        return Err("empty label");
    }
    Ok(())
}

// A single mutable parameter and no explicit return type forward the edit.
// Writing an explicit unit return would end the string pipeline here.
#[step]
fn normalize(text: &mut String) {
    text.make_ascii_lowercase();
    text.retain(|c| !c.is_whitespace());
}

// Read the final version and produce a new output type.
#[step]
fn is_rush(text: &str) -> bool {
    text == "rush"
}

#[pipe]
fn priority() {
    nonempty;
    normalize;
    is_rush;
}

fn main() {
    // The caller owns the input. The step definitions decide which access
    // each operation needs. A rejection stops the chain before classification.
    let urgent = priority(" RU SH ".to_owned()).unwrap();
    assert!(urgent);
    assert!(!priority("standard".to_owned()).unwrap());
    assert!(priority("  ".to_owned()).is_err());
    println!("Rush accepted = {urgent}. Blank label rejected.");
}
