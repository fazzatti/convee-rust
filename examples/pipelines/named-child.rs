//! Customize one child of a named pipeline
//!
//! Add a channel-specific prefix before counting words, then decorate the completed receipt.
//! From the examples directory run `cargo run --locked --quiet --bin named-child`.

use convee::prelude::*;

// The names become typed selectors. Each function handles one transformation.
#[step]
fn clean(line: &str) -> String {
    line.trim().to_owned()
}

#[step]
fn count(line: &str) -> usize {
    line.split_whitespace().count()
}

#[step]
fn receipt(words: usize) -> String {
    format!("{words} words")
}

// Read this declaration from top to bottom. The input and output types are
// inferred from the first and last steps, including the intermediate usize.
#[pipe]
fn describe() {
    clean;
    count;
    receipt;
}

fn main() {
    // A pipeline plugin sees the final receipt. A child plugin changes the
    // cleaned text before counting. Deriving a child preserves the outer hook.
    let posted = describe
        .with_plugin(plugin().on_output(|s: String| format!("[{s}]")))
        .steps()
        .clean()
        .with_plugin(plugin().on_output(|s: String| format!("NEWS {s}")));

    // Two calls to the same source definition can serve different channels.
    let plain = describe(" red fox ".into()).unwrap();
    let news = posted(" red fox ".into()).unwrap();
    assert_eq!(plain, "2 words");
    assert_eq!(news, "[3 words]");
    println!("Plain {plain} / news {news}");
}
