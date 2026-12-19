//! Choose whether a join sees failures
//!
//! Compare an all-success import with a partial import using the same parser.
//! From the examples directory run `cargo run --locked --quiet --features async --bin settled-results`.

use convee::prelude::*;

#[tokio::main(flavor = "current_thread")]
async fn main() {
    // Use deliberately invalid rows in known positions. Do not silently
    // replace invalid numbers with zero because that changes the meaning.
    let rows = vec!["7", "bad", "5", "overflow"];
    let parse = try_step(|s: &str| s.parse::<u8>());

    // Default policy drains all admitted jobs and skips join on any failure.
    // Failure paths identify the original input positions, even after joining.
    let strict = concurrent(parse.clone())
        .split(|h, lines: Vec<&'static str>| h.jobs(lines))
        .join_values();
    let rejected = strict(rows.clone()).await.unwrap_err();
    let batch = rejected.domain().unwrap();
    assert_eq!(batch.failures.len(), 2);
    assert_eq!(batch.failures[0].path, [1]);
    assert_eq!(batch.failures[1].path, [3]);

    // Collect mode lets the application define a partial result. Keep row
    // indexes for a repair queue while summing only successful parses.
    let partial = concurrent(parse)
        .collect()
        .split(|h, lines: Vec<&'static str>| h.jobs(lines))
        .join(|outcomes| {
            let mut total = 0u32;
            let mut repair = Vec::new();
            for outcome in outcomes {
                match outcome {
                    Ok(value) => total += u32::from(value),
                    Err(rejection) => repair.push(rejection.path[0]),
                }
            }
            (total, repair)
        });
    let (sum, fixes) = partial(rows).await.unwrap();
    assert_eq!(sum, 12);
    assert_eq!(fixes, [1, 3]);
    println!("Strict rejected 2 rows. Partial sum {sum}. Repair {fixes:?}.");
}
