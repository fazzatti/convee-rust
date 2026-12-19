//! Suspend while planning and reducing a batch
//!
//! Validate an incoming manifest before dispatch and complete aggregation in a fallible async join.
//! From the examples directory run `cargo run --locked --quiet --features async --bin async-split-join`.

use convee::prelude::*;

#[tokio::main(flavor = "current_thread")]
async fn main() {
    // Jobs receive individual file sizes. The conversion to u64 keeps the
    // aggregate independent of the incoming per-file byte representation.
    let size = step(u64::from as fn(u32) -> u64);
    let total = concurrent(size)
        .split_async(|files, manifest: Vec<u32>| async move {
            // In a service we could await manifest retrieval here. Reject
            // an empty response before any job consumes capacity.
            tokio::task::yield_now().await;
            if manifest.is_empty() {
                return Err(BatchError::new("EMPTY", "no input files"));
            }
            Ok(files.jobs(manifest))
        })
        .join_async(|sizes| async move {
            // This second boundary could await a quota lookup. A failure
            // here belongs to aggregation, after all jobs have completed.
            let bytes = sizes.into_iter().sum::<u64>();
            tokio::task::yield_now().await;
            if bytes > 100 {
                return Err(BatchError::new("QUOTA", "upload too large"));
            }
            Ok(bytes)
        });

    // The distinct codes identify which decision rejected the batch.
    let no_files = total(vec![]).await.unwrap_err();
    let too_big = total(vec![75, 50]).await.unwrap_err();
    assert_eq!(no_files.domain().unwrap().code, "EMPTY");
    assert_eq!(too_big.domain().unwrap().code, "QUOTA");
    assert_eq!(total(vec![40, 60]).await.unwrap(), 100);
    println!("Empty split rejected. Oversize join rejected. Exactly 100 bytes accepted.");
}
