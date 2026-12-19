//! Choose a runtime explicitly
//!
//! Run a supervised batch with the Smol adapter while the caller uses a small local executor.
//! From the examples directory run `cargo run --locked --quiet --features alternate --bin smol-adapter`.

use convee::prelude::*;
use convee::runtime::Smol;
use futures::executor::block_on;

fn main() {
    // The task can be reused with another executor because it accepts only
    // a value and returns a future. No Tokio runtime is constructed here.
    let convert = async_step(|n: u16| async move { Ok::<_, ()>(u32::from(n) * 1000) });
    let distances = concurrent(convert)
        .split(|jobs, km: Vec<u16>| jobs.jobs(km))
        .join_values();

    // block_on drives the caller. The explicit adapter supplies the executor
    // services Convee needs for supervision of the batch.
    let ctx = Context::new(()).with_runtime(Smol);
    let metres = block_on(distances.run_with(&ctx, vec![3, 1, 4])).unwrap();
    assert_eq!(metres, [3000, 1000, 4000]);
    println!("Metres in request order = {metres:?}");
}
