//! Send per-job context and collect failures
//!
//! Let the same worker apply different naming rules and report exactly which row failed.
//! From the examples directory run `cargo run --locked --quiet --features threads --bin worker-context`.

use convee::prelude::*;

#[tokio::main(flavor = "current_thread")]
async fn main() {
    // The worker needs a prefix for this job. Passing the prefix through
    // typed context keeps the actual input signature focused on the name.
    let render = try_step_with(|name: String, ctx: &Context<String>| {
        if name.is_empty() {
            return Err("missing name");
        }
        Ok(format!("{}{}", ctx.state(), name))
    });

    // One worker receives independent seeds, so a previous job's prefix
    // cannot leak into the next. Only owned results return to the caller.
    let labels = parallel(worker_in::<String, _>(render))
        .collect()
        .split(|h, names: Vec<String>| {
            names
                .into_iter()
                .enumerate()
                .map(|(i, s)| h.job(s).with_context(format!("{i}/"), Capture::None))
                .collect::<Vec<_>>()
        })
        .join(|rows| {
            // Pull the task's domain failure out of the transport wrapper.
            // Record its input position and keep the other successful labels.
            rows.into_iter()
                .map(|row| match row {
                    Ok(label) => label,
                    Err(problem) => {
                        let task = problem.error.domain().unwrap().task_error().unwrap();
                        assert_eq!(task.domain(), Some(&"missing name"));
                        format!("repair row {}", problem.path[0])
                    }
                })
                .collect::<Vec<_>>()
        });

    let result = labels(vec!["Ada".into(), String::new(), "Lin".into()])
        .await
        .unwrap();
    assert_eq!(result, ["0/Ada", "repair row 1", "2/Lin"]);
    println!("{}", result.join(" / "));
}
