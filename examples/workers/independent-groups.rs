//! Assign different capacities to independent workers
//!
//! Distribute three tile counts and three names across worker groups and rebuild the input rows.
//! From the examples directory run `cargo run --locked --quiet --features threads --bin independent-groups`.

use convee::prelude::*;

#[tokio::main(flavor = "current_thread")]
async fn main() {
    // Two kinds of work need different inputs and outputs. Each numerical
    // worker counts nonzero pixels. A single label worker formats the name.
    let pixels = step(|tile: Vec<u8>| tile.into_iter().filter(|b| *b != 0).count());
    let label = step(|name: String| name.to_uppercase());
    let counts = worker(pixels).named("count").count(2);
    let labels = worker(label).named("label").count(1);

    // Each row requests one job per group. Counts and labels can advance
    // independently. The number of slots limits active jobs within a group.
    let index = parallel((counts, labels))
        .split(|(count, tag), tiles: Vec<(String, Vec<u8>)>| {
            tiles
                .into_iter()
                .map(|(name, data)| (tag.job(name), count.job(data)))
                .collect::<Vec<_>>()
        })
        .join_values();

    // Vector order and tuple shape come from split, regardless of which
    // thread finishes first. This per-call pool closes before the result.
    let tiles = vec![
        ("oak".into(), vec![0, 2, 3]),
        ("ash".into(), vec![0, 0]),
        ("elm".into(), vec![1]),
    ];
    let rows: Vec<(String, usize)> = index(tiles).await.unwrap();
    assert_eq!(
        rows,
        [("OAK".into(), 2), ("ASH".into(), 0), ("ELM".into(), 1)]
    );
    for (name, n) in rows {
        println!("{name} / {n}");
    }
}
