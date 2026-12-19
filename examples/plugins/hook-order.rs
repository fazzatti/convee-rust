//! Follow the four hook phases
//!
//! Observe how two policies transform a value, recover a failure and run cleanup.
//! From the examples directory run `cargo run --locked --quiet --bin hook-order`.

use convee::prelude::*;

fn main() {
    // The body accepts a temperature as text. A sensor sometimes sends a
    // placeholder, which becomes a domain error rather than a made-up value.
    let parse = try_step(|s: String| {
        println!("body received {s}");
        s.parse::<i16>().map_err(|_| "missing")
    });

    // The first policy normalizes the reading and supplies a known fallback.
    // Its output hook will also see the recovered value.
    let sensor = plugin()
        .named("sensor")
        .on_input(|s: String| s.trim().to_owned())
        .recover(|reason: &str| {
            println!("recovered {reason} as 20");
            20i16
        })
        .on_output(|n: i16| n + 2)
        .on_finally(|| println!("sensor cleanup"));

    // The second policy sees the effective input and the calibrated output.
    // Finalizers run in registration order, including on the recovery path.
    let log = plugin()
        .named("log")
        .inspect_input(|s: &String| println!("input [{s}]"))
        .inspect_output(|n: &i16| println!("output {n}"))
        .on_finally(|| println!("log cleanup"));

    // The final result proves that recovery rejoined the output phase.
    let reading = parse.with_plugin(sensor).with_plugin(log);
    assert_eq!(reading(" ?? ".into()).unwrap(), 22);
}
