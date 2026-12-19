# Bounded concurrent work

[Lesson index](../README.md) · [SDK guide](../../convee/src/concurrent/README.md)

Use futures for independent operations that spend time waiting. A split describes the jobs for this call. A join rebuilds one typed result.

Run these commands from `examples/` with Rust 1.88 or later. Each program is independent. The checks stop execution if a result differs from the explanation.

<a id="bounded-lookups"></a>

## Overlap I/O and preserve request order

Run four lookups through two slots and prove that join receives request order even when the second finishes first. Follow [`bounded-lookups.rs`](bounded-lookups.rs).

```sh
cargo run --locked --quiet --features async --bin bounded-lookups
```

1. The first request needs a signal from the second. A stored notification makes the demonstration independent of timing.
2. Set the task limit to two and the admitted count to four. The other jobs wait until a slot opens.
3. Results retain the split order. The outer five-second guard bounds this particular demonstration.

Expected output

```text
record-1 / record-2 / record-4 / record-3
```

**Try it yourself** — Swap IDs 3 and 4 and update the assertion. Keep the two signaling jobs together in the first pair.

<a id="settled-results"></a>

## Choose whether a join sees failures

Compare an all-success import with a partial import using the same parser. Follow [`settled-results.rs`](settled-results.rs).

```sh
cargo run --locked --quiet --features async --bin settled-results
```

1. Inspect both error paths on the strict batch. They point to the original zero-based row positions.
2. Use `.collect()` before split to receive each success or rejection. Retain the positions of errors in a repair list.
3. Partial import is an application policy. Admission and cancellation failures still affect the whole batch.

Expected output

```text
Strict rejected 2 rows. Partial sum 12. Repair [1, 3].
```

**Try it yourself** — Replace the second row with 8. Update the strict count, failure paths, partial total and repair list.

<a id="shared-budget"></a>

## Share an admission limit between requests

Keep a slot occupied through asynchronous cleanup, reject an overlapping batch and retry after release. Follow [`shared-budget.rs`](shared-budget.rs).

```sh
cargo run --locked --quiet --features async --bin shared-budget
```

1. The first job pauses in its finalizer. A notification tells the caller the slot is still occupied.
2. A second call hits the same pending limit. It receives `CNC_CAPACITY` before dispatch.
3. Release the first call and intentionally retry the second. There is no hidden retry.

Expected output

```text
Busy during cleanup. Retry admitted after release.
```

**Try it yourself** — Add a counter at the beginning of the body. Verify that exactly two bodies run across the three attempts.

<a id="shared-document"></a>

## Split one document into differently typed jobs

Borrow one document for both a heading and a reading-time estimate, then join a typed pair. Follow [`shared-document.rs`](shared-document.rs).

```sh
cargo run --locked --quiet --features async --bin shared-document
```

1. A reader can borrow the text even though the outer caller owns a `String`. The returned heading owns only the first line.
2. `split_shared` exposes a handle for the duration of split. Both job descriptors retain it independently.
3. Joining a tuple preserves the order and the distinct output types. The heading counts towards the word total.

Expected output

```text
Field notes / 2 min
```

**Try it yourself** — Reduce the body to 198 words. The two-word heading brings the new total to exactly one minute.
