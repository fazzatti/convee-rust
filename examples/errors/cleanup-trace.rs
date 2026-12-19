//! Preserve a primary failure and a cleanup failure
//!
//! Inspect a write error and the separate release diagnostic after a transaction fails.
//! From the examples directory run `cargo run --locked --quiet --bin cleanup-trace`.

use convee::prelude::*;

fn main() {
    // Simulate a write rejected by storage. Naming the child makes the first
    // trace frame actionable even when this work is nested inside a pipe.
    let write = try_step(|(): ()| Err::<(), _>("write refused")).named("write");

    // An independent failure occurs while releasing the lease. A later
    // finalizer still runs, so it can flush the diagnostic trail.
    let guarded = write
        .with_plugin(plugin().named("lease").try_finally(|_: Context| Err(17u16)))
        .with_plugin(plugin().on_finally(|| println!("audit flushed")));
    let save = pipe(guarded).named("save");

    // The top-level code flags a cleanup problem. Preserve the typed cause
    // and inspect the failing hook separately before choosing a retry policy.
    let failure = save(()).unwrap_err();
    assert_eq!(failure.code(), "RT_000");
    assert_eq!(failure.domain(), Some(&"write refused"));
    assert_eq!(failure.cleanup[0].cause::<u16>(), Some(&17));
    assert_eq!(failure.trace[0].step.as_ref(), "write");
    let report = failure.report();
    let hook = report.cleanup[0].frame.plugin.as_deref().unwrap();
    assert_eq!(hook, "lease");
    println!("Write refused. Cleanup failed in {hook} with code 17.");
}
