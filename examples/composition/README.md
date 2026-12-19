# Complete applications

[Lesson index](../README.md) · [SDK guide](../../convee/src/batch/README.md)

Put the pieces together in a process with realistic input and an explicit decision about partial failure. Each application checks its own final result.

Run these commands from `examples/` with Rust 1.95 or later for component examples. Each program is independent. The checks stop execution if a result differs from the explanation.

<a id="import-review"></a>

## Build a partial import with an audit trail

Turn raw inventory rows into a typed report using validation, per-row recovery rules and a final summary. Follow [`import-review.rs`](import-review.rs).

```sh
cargo run --locked --quiet --features async --bin import-review
```

1. A reusable parse step receives a trimming policy. Split keeps all four positions, even the two invalid ones.
2. Join folds collected results into a typed review and converts zero-based positions to human file line numbers.
3. A final synchronous formatter and an outer output plugin render the receipt. Verify both the displayed receipt and the stored review.

Expected output

```text
Receipt / 18 units. Repair lines [2, 3].
```

**Try it yourself** — Change the zero to a positive quantity. Check the new sum and which line still needs repair.

<a id="dispatch-report"></a>

## Combine async lookups with CPU workers

Resolve document IDs in order, then distribute their text to two kinds of worker and render one report. Follow [`dispatch-report.rs`](dispatch-report.rs).

```sh
cargo run --locked --quiet --features threads --bin dispatch-report
```

1. Start with two asynchronous lookups. The deliberately missing ID in the first run stops the chain before worker startup.
2. Use ordinary split for distinct documents and shared job handles for multiple readers of the same document.
3. Return a vector of pairs from split. Formatting inside join retains the original order of IDs.

Expected output

```text
Ash=2, Oak=3
```

**Try it yourself** — Supply the same ID three times. Each input still gets a distinct result, regardless of worker count.

<a id="processing-line"></a>

## Run three execution models in one pipeline

Gather measurements concurrently, reuse a native worker and call an isolated component before applying a final policy. Follow [`processing-line.rs`](processing-line.rs).

```sh
cargo run --locked --quiet --features threads,components --bin processing-line
```

1. The gather step adds two readings. The persistent worker removes one unit, then a fresh [guest](../wasm/counters.wat) doubles the value.
2. Check both samples before and after capping. A retained child output records 28 while the final pipeline returns 20.
3. Use this example to study boundaries and resource ownership. Tiny arithmetic alone would seldom justify thread dispatch or a guest call.

Expected output

```text
First 12. Second capped at 20. Guest returned 28.
```

**Try it yourself** — Reduce the cap to 15. Verify that the retained guest value is unchanged even though the caller receives a different output.

<a id="bounded-retry"></a>

## Retry only an explicitly transient failure

Keep a typed retry policy outside a single read attempt and stop immediately on permanent rejection. Follow [`bounded-retry.rs`](bounded-retry.rs).

```sh
cargo run --locked --quiet --features async --bin bounded-retry
```

1. The application decides which domain error permits another read. The fixture records how many attempts actually ran.
2. The recovery hook captures the original read step. Calling it directly gives the policy one retry without recursion.
3. Return other failures unchanged. A cleanup failure also prevents a retry. This policy is specifically for a repeatable read.

Expected output

```text
Busy recovered in two reads. Unknown stopped after one.
```

**Try it yourself** — Make the second attempt busy as well. Check that the failure propagates after exactly two calls.
