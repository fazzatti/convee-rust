//! Split one document into differently typed jobs
//!
//! Borrow one document for both a heading and a reading-time estimate, then join a typed pair.
//! From the examples directory run `cargo run --locked --quiet --features async --bin shared-document`.

use convee::prelude::*;

#[tokio::main(flavor = "current_thread")]
async fn main() {
    // The two readers return different types. Each can borrow the complete
    // input without allocating a separate copy of the original document.
    let heading = step_ref(|s: &String| s.lines().next().unwrap_or_default().to_owned());
    let duration = step_ref(|s: &String| s.split_whitespace().count().div_ceil(200));

    // One outer String becomes a shared allocation. Each job receives a
    // handle. Tuple position fixes each output type at compile time.
    let summary = concurrent((heading, duration))
        .split_shared(|(title, minutes), document| {
            (title.job_shared(document), minutes.job_shared(document))
        })
        .join(|(title, minutes)| format!("{title} / {minutes} min"));

    // Two hundred words plus the heading require a second minute.
    let document = format!("Field notes\n{}", "leaf ".repeat(200));
    let result = summary(document).await.unwrap();
    assert_eq!(result, "Field notes / 2 min");
    println!("{result}");
}
