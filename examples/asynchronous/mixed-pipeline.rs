//! Add an async step to a synchronous pipeline
//!
//! Fetch local fixture data between two synchronous transformations and await the composed call once.
//! From the examples directory run `cargo run --locked --quiet --features async --bin mixed-pipeline`.

use convee::prelude::*;

// A typed key prevents accidental whitespace from reaching the lookup.
#[step]
fn key(text: &str) -> String {
    text.trim().to_ascii_lowercase()
}

// Yield to the executor before reading a fixture. This gives a real await
// boundary without needing a remote server or a network credential.
#[step]
async fn lookup(id: &str) -> Result<u32, &'static str> {
    tokio::task::yield_now().await;
    match id {
        "fern" => Ok(12),
        "ivy" => Ok(4),
        _ => Err("unknown plant"),
    }
}

#[step]
fn label(quantity: u32) -> String {
    format!("{quantity} in stock")
}

// The generated call is asynchronous because lookup can suspend.
#[pipe]
fn inventory() {
    key;
    lookup;
    label;
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    // The call site owns the input and awaits the entire operation. Failure
    // prevents the formatter from turning a missing item into a stock count.
    assert!(!inventory.is_sync());
    let found = inventory(" FERN ".into()).await.unwrap();
    assert_eq!(found, "12 in stock");
    assert!(inventory("pine".into()).await.is_err());
    println!("Fern has {found}. Pine is unknown.");
}
