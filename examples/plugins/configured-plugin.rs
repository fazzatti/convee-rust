//! Compose reusable plugin types
//!
//! Share a normalizer, then choose a different validation policy for each label printer.
//! From the examples directory run `cargo run --locked --quiet --bin configured-plugin`.

use convee::prelude::*;

// A small, reusable input hook edits the current value for every printer.
#[plugin(input)]
fn lowercase(text: &mut String) {
    text.make_ascii_lowercase();
}

// Cloneable configuration keeps this preference local to each definition.
#[derive(Clone)]
struct Printer {
    max_bytes: usize,
    prefix: &'static str,
}

#[plugin]
impl Printer {
    // Check the normalized input before the printer body is allowed to run.
    #[input]
    fn validate(&self, text: &str) -> Result<(), &'static str> {
        if text.len() > self.max_bytes {
            return Err("label too wide");
        }
        Ok(())
    }

    // Decoration happens after the body. The prefix does not count against
    // the number of bytes available for the user-supplied label.
    #[output]
    fn decorate(&self, text: String) -> String {
        format!("{}{}", self.prefix, text)
    }
}

fn main() {
    // Both printers inherit the lowercase hook. Only one has room for Rust.
    let base = step(std::convert::identity::<String>).with_plugin(lowercase);
    let narrow = base.with_plugin(Printer {
        max_bytes: 3,
        prefix: "S/",
    });
    let wide = base.with_plugin(Printer {
        max_bytes: 8,
        prefix: "L/",
    });

    // Show rejection and success side by side, then verify the shared base.
    assert!(narrow("RUST".into()).is_err());
    let label = wide("RUST".into()).unwrap();
    assert_eq!(label, "L/rust");
    assert_eq!(base("RUST".into()).unwrap(), "rust");
    println!("Narrow rejected. Wide printed {label}.");
}
