//! Implement a process definition
//!
//! Give an application type a stable identity and a fresh, ready-to-run plan for every invocation.
//! From the examples directory run `cargo run --locked --quiet --bin custom-process`.

use convee::{Immediate, Plan, Process, Step, Unit};
use std::convert::Infallible;
use std::sync::Arc;

// Prefer step or try_step for an ordinary function. A definition is useful
// when an application type already owns the configuration for the operation.
#[derive(Clone)]
struct Window {
    maximum: u32,
}

// This signature declares the payload, body failures and execution mode.
// No input or output gates are installed by this base definition.
impl Unit for Window {
    type Input = u32;
    type Output = u32;
    type BodyError = &'static str;
    type Gates = Infallible;
    type Error = Self::BodyError;
    type Mode = Immediate;

    fn id(&self) -> Arc<str> {
        "page-size".into()
    }
}

impl Process<()> for Window {
    fn plan(&self) -> Plan<u32, u32, &'static str, ()> {
        // Planning takes a small copy of the configuration. Work begins
        // inside the body, which always returns an immediately ready future.
        let maximum = self.maximum;
        Plan::domain(self.id(), move |n, _| {
            let allowed = (1..=maximum).contains(&n);
            std::future::ready(allowed.then_some(n).ok_or("out of range"))
        })
    }
}

fn main() {
    // Step::new provides the same callable experience as a wrapped closure.
    // An invalid invocation leaves the definition reusable by the next call.
    let check = Step::new(Window { maximum: 50 });
    assert_eq!(check(51).unwrap_err().domain(), Some(&"out of range"));
    assert_eq!(check(25).unwrap(), 25);
    println!("Rejected 51. Accepted 25 on the next invocation.");
}
