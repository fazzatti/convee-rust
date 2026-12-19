//! Attach a one-off input policy
//!
//! Reuse a badge printer and trim stray whitespace for just one caller.
//! From the examples directory run `cargo run --locked --quiet --bin one-plugin`.

use convee::prelude::*;

fn main() {
    // Preserve the source behavior for callers who need the original spacing.
    let badge = step(|name: String| format!("[{name}]"));

    // Attach the rule at the input boundary. The body still receives a String,
    // and the stable plugin ID lets us remove only this policy later.
    let clean = plugin()
        .named("trim")
        .on_input(|name: String| name.trim().to_owned());
    let kiosk = badge.with_plugin(clean);

    // Compare both definitions, then remove the policy from a third one.
    // Nothing changes globally when the kiosk is configured.
    let label = kiosk(" Ada ".into()).unwrap();
    let original = badge(" Ada ".into()).unwrap();
    let restored = kiosk.without_plugin("trim");
    assert_eq!(label, "[Ada]");
    assert_eq!(original, "[ Ada ]");
    assert_eq!(restored(" Ada ".into()).unwrap(), original);
    println!("Kiosk {label} / original {original}");
}
