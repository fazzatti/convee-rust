//! Retain a version without copying it twice
//!
//! Use a shared result when the application and its audit context both need the edited document.
//! From the examples directory run `cargo run --locked --quiet --bin shared-snapshot`.

use convee::prelude::*;
use std::sync::Arc;

fn main() {
    // Keep an independent handle to the submitted document. The editor must
    // preserve it because another reader can still see this version.
    let original = Arc::new(String::from("DRAFT"));
    let normalize = step_mut(|s: &mut String| s.make_ascii_lowercase());
    let audit = Context::with_capture((), Capture::All);
    let edited = normalize
        .run_shared_with(&audit, Arc::clone(&original))
        .unwrap();

    // Compare allocation identity, not just equality of the bytes. The input
    // stays intact and the retained output shares storage with the caller.
    let saved = audit.output_of(&normalize).unwrap();
    assert_eq!(original.as_str(), "DRAFT");
    assert_eq!(edited.as_str(), "draft");
    assert!(!Arc::ptr_eq(&original, &edited));
    assert!(Arc::ptr_eq(&edited, &saved));

    // A reader borrows the edited version. Dropping the audit context
    // releases its handles without invalidating the caller's result.
    drop(audit);
    let size = step_ref(String::len);
    assert_eq!(*size.run_shared(saved).unwrap(), 5);
    println!("{original} became {edited}. The audit shared the output.");
}
