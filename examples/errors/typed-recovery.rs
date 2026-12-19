//! Tell input rejection from a body failure
//!
//! Map reservations to two typed errors, then recover only an eligible body failure.
//! From the examples directory run `cargo run --locked --quiet --bin typed-recovery`.

use convee::prelude::*;

fn main() {
    // Refuse zero at admission. For a valid request the body can separately
    // report insufficient seats, which callers may handle as a waitlist.
    let reserve = try_step(|n: u16| if n > 3 { Err("full") } else { Ok(n) });
    let positive = plugin().try_input(|n: u16| if n == 0 { Err(0u8) } else { Ok(n) });

    // Map the body error to an application status. Zero never reaches this
    // handler because an input rejection skips recovery at the same level.
    let strict = reserve
        .with_plugin(positive.clone())
        .with_plugin(plugin().on_error(|_: &str| Err::<u16, _>(409u16)));
    let invalid: Outcome<u16, Either<u8, u16>> = strict(0);
    assert_eq!(invalid.unwrap_err().domain(), Some(&Either::Left(0)));
    assert_eq!(strict(4).unwrap_err().domain(), Some(&Either::Right(409)));

    // Another policy accepts a waitlist entry and confirms zero seats.
    // The same invalid input must still fail, even with recovery attached.
    let waiting = reserve
        .with_plugin(positive)
        .with_plugin(plugin().recover(|_: &str| 0u16));
    assert!(waiting(0).is_err());
    let seats = waiting(4).unwrap();
    assert_eq!(seats, 0);
    assert_eq!(waiting(2).unwrap(), 2);
    println!("Zero rejected. Full maps to 409. Waitlist confirms {seats} seats.");
}
