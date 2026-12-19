//! Combine async lookups with CPU workers
//!
//! Resolve document IDs in order, then distribute their text to two kinds of worker and render one report.
//! From the examples directory run `cargo run --locked --quiet --features threads --bin dispatch-report`.

use convee::prelude::*;

// This fixture suspends at a realistic I/O boundary. The CPU worker stage
// should receive documents only if every requested key was resolved.
#[step]
async fn load(id: u8) -> Result<String, &'static str> {
    tokio::task::yield_now().await;
    match id {
        1 => Ok("Oak\nGreen leaves".into()),
        2 => Ok("Ash\nSilver".into()),
        _ => Err("missing document"),
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    // Strict joining keeps a missing document from becoming a partial report.
    let read = concurrent(load)
        .concurrency(2)
        .split(|h, ids: Vec<u8>| h.jobs(ids))
        .join_values();

    // A worker group defines one function and a capacity. Send a shared
    // handle to both readers to avoid duplicating each document's buffer.
    let words = worker(step_ref(|s: &String| s.split_whitespace().count())).count(2);
    let title = worker(step_ref(|s: &String| {
        s.lines().next().unwrap_or_default().to_owned()
    }));
    let index = parallel((title, words))
        .split(|(titles, counts), docs: Vec<String>| {
            docs.into_iter()
                .map(|doc| {
                    let same = std::sync::Arc::new(doc);
                    (titles.job_shared(&same), counts.job_shared(&same))
                })
                .collect::<Vec<_>>()
        })
        .join(|rows| {
            rows.into_iter()
                .map(|(title, count)| format!("{title}={count}"))
                .collect::<Vec<_>>()
                .join(", ")
        });

    // The outer caller sees one async process. Worker ownership lasts only
    // through the second stage of a successful pipeline invocation.
    let report = pipe(read).then(index);
    assert!(report(vec![1, 9]).await.is_err());
    let result = report(vec![2, 1]).await.unwrap();
    assert_eq!(result, "Ash=2, Oak=3");
    println!("{result}");
}
