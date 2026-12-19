//! Choose what to remember
//!
//! Inspect a child step after its pipeline finishes and compare a fork with history disabled.
//! From the examples directory run `cargo run --locked --quiet --bin capture-history`.

use convee::prelude::*;

fn main() {
    // Keep a clone of this definition so we can ask for its typed output
    // after another child has already converted that output into a string.
    let words = step_ref(|text: &String| text.split_whitespace().count()).named("words");
    let label = pipe(words.clone()).then(step(|n: usize| format!("{n} tokens")));

    // Full capture retains both the source document and the intermediate
    // count. A type mismatch in a dynamic lookup returns None.
    let audit = Context::with_capture((), Capture::All);
    let title = label.run_with(&audit, "small blue boat".into()).unwrap();
    let frame = audit.get("words").unwrap();
    assert_eq!(frame.input::<String>().unwrap(), "small blue boat");
    assert!(frame.output::<String>().is_none());
    assert_eq!(audit.output_of(&words).as_deref(), Some(&3));

    // A fork keeps the root identity but starts separate history. Turning
    // capture off still returns a usable result to the immediate caller.
    let private = audit.fork((), Capture::None);
    let other = label.run_with(&private, "two more".into()).unwrap();
    assert_eq!(private.root_run_id(), audit.run_id());
    assert!(private.output_of(&words).is_none());
    assert_eq!(audit.output_of(&words).as_deref(), Some(&3));
    println!("Recorded {title}. Private call returned {other} with no retained count.");
}
