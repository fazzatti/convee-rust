//! Supply a capability through a trait
//!
//! Run the same postage rule against two different application states.
//! From the examples directory run `cargo run --locked --quiet --bin capability`.

use convee::prelude::*;

// The step needs a rate, so let it ask for just that capability. A real
// application might have many other services in its state.
trait Postage {
    fn per_item(&self) -> u32;
}

struct Shop {
    rate: u32,
}

impl Postage for Shop {
    fn per_item(&self) -> u32 {
        self.rate
    }
}

// This small substitute gives the same definition a predictable test input.
struct Pickup;

impl Postage for Pickup {
    fn per_item(&self) -> u32 {
        0
    }
}

// Convee injects the context. Only the item count belongs to the data path.
#[step]
fn shipping<S: Postage>(items: u16, ctx: &Context<S>) -> u64 {
    u64::from(items) * u64::from(ctx.state().per_item())
}

fn main() {
    // Two requests own independent state. The caller selects a policy by
    // supplying a compatible state type, with no global service locator.
    let delivery = Context::new(Shop { rate: 15 });
    let pickup = Context::new(Pickup);
    let sent = shipping.run_with(&delivery, 3).unwrap();
    let held = shipping.run_with(&pickup, 3).unwrap();
    assert_eq!((sent, held), (45, 0));
    println!("Three items cost {sent} to ship and {held} to collect.");
}
