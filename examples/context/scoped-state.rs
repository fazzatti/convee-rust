//! Separate invocation data from plugin state
//!
//! Keep a value across two hooks and deliberately retain only its length after cleanup.
//! From the examples directory run `cargo run --locked --quiet --bin scoped-state`.

use convee::prelude::*;

fn main() {
    // Each invocation gets an independent scratch store. Save the source
    // length before trimming so a later hook can account for discarded bytes.
    let measure = plugin()
        .named("measure")
        .on_input_with(|line: String, ctx: &Context| {
            assert!(!ctx.invocation().contains_key::<usize>("before"));
            ctx.invocation().set("before", line.len());
            line.trim().to_owned()
        })
        .on_finally_with(|ctx: &Context| {
            // Inside a plugin, local() names the plugin's longer-lived store.
            // Only the explicitly chosen statistic survives the call.
            let size = ctx.invocation().remove::<usize>("before").unwrap();
            ctx.local().set("last-size", *size);
        });
    let format = step(std::convert::identity::<String>).with_plugin(measure);
    let ctx = Context::with_capture((), Capture::None);

    // Reuse the context to keep the statistic. Holding the old handle also
    // demonstrates that replacement leaves an earlier observation intact.
    assert_eq!(format.run_with(&ctx, "  pear ".into()).unwrap(), "pear");
    let stats = ctx.plugin_state("measure");
    let first = stats.get::<usize>("last-size").unwrap();
    assert_eq!(format.run_with(&ctx, "fig".into()).unwrap(), "fig");
    let next = stats.get::<usize>("last-size").unwrap();
    assert_eq!((*first, *next), (7, 3));
    println!("Original byte counts {first} then {next}. History disabled.");
}
