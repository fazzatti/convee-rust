//! Build a partial import with an audit trail
//!
//! Turn raw inventory rows into a typed report using validation, per-row recovery rules and a final summary.
//! From the examples directory run `cargo run --locked --quiet --features async --bin import-review`.

use convee::prelude::*;

// The import keeps enough information for an operator to repair specific
// inputs. The result can travel through more steps like any owned value.
#[derive(Clone, Debug, PartialEq)]
struct Review {
    units: u32,
    rejected: Vec<usize>,
}

// This policy applies only to row parsing. It preserves the row position
// because no input is filtered out of the batch during splitting.
#[plugin(input)]
fn clean(line: String) -> String {
    line.trim().to_owned()
}

#[step]
fn parse(line: &str) -> Result<u16, &'static str> {
    let n = line.parse::<u16>().map_err(|_| "bad integer")?;
    if n == 0 {
        return Err("empty shipment");
    }
    Ok(n)
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    // Keep the batch definition for a typed lookup later. The screen can
    // format its output without knowing how the individual lines are parsed.
    let lines = step(|file: String| file.lines().map(str::to_owned).collect::<Vec<_>>());
    let row = parse.with_plugin(clean);
    let review = concurrent(task(row).concurrency(2))
        .named("review")
        .collect()
        .split(|h, rows: Vec<String>| h.jobs(rows))
        .join(|values| {
            // Keep only a sum and one-based file locations for the repair
            // queue. The caller can reload the original file when needed.
            let mut result = Review {
                units: 0,
                rejected: Vec::new(),
            };
            for value in values {
                match value {
                    Ok(n) => result.units += u32::from(n),
                    Err(row) => result.rejected.push(row.path[0] + 1),
                }
            }
            result
        });

    // Compose a synchronous parser, an asynchronous batch and a formatter.
    // The outer policy runs just once after the complete report is ready.
    let render = step(|r: Review| format!("{} units. Repair lines {:?}.", r.units, r.rejected));
    let import = pipe(lines)
        .then(review.clone())
        .then(render)
        .with_plugin(plugin().on_output(|s: String| format!("Receipt / {s}")));

    // Validate the presentation and the underlying typed result separately.
    let ctx = Context::with_capture((), Capture::Outputs);
    let result = import
        .run_with(&ctx, " 7\n?\n0\n 11 ".into())
        .await
        .unwrap();
    let recorded = ctx.output_of(&review).unwrap();
    assert_eq!(recorded.units, 18);
    assert_eq!(recorded.rejected, [2, 3]);
    assert_eq!(result, "Receipt / 18 units. Repair lines [2, 3].");
    println!("{result}");
}
