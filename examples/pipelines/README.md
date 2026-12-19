# Building and editing pipelines

[Lesson index](../README.md) · [SDK guide](../../convee/src/pipe/README.md)

Choose a builder for closures or named declarations for selectors. Each example compares an original call with a derived one so the scope of a change is visible.

Run these commands from `examples/` with Rust 1.88 or later. Each program is independent. The checks stop execution if a result differs from the explanation.

<a id="compose"></a>

## Build a pipeline from closures

Turn a line of inventory data into a label, then nest the same conversion in an export. Follow [`compose.rs`](compose.rs).

```sh
cargo run --locked --quiet --bin compose
```

1. Wrap parsing in `try_step` so every downstream child receives a number.
2. Count groups of six with ceiling division, then format the result. A nested `chain!` adds the export tag.
3. A malformed line stops before formatting and propagates through both levels.

Expected output

```text
3 cartons / OUT,3 cartons
```

**Try it yourself** — Change the carton size from six to four. Compute the new carton count before adjusting the checks.

<a id="named-child"></a>

## Customize one child of a named pipeline

Add a channel-specific prefix before counting words, then decorate the completed receipt. Follow [`named-child.rs`](named-child.rs).

```sh
cargo run --locked --quiet --bin named-child
```

1. The named declaration exposes a selector for each child. Call `.steps().clean()` on the derived pipeline.
2. Count after inserting the channel prefix. The extra word is included because the hook runs on the first child.
3. Brackets come from the outer hook and only surround the final receipt.

Expected output

```text
Plain 2 words / news [3 words]
```

**Try it yourself** — Move the prefix hook from `clean` to `receipt`. What stays the same about the count?

<a id="selected-occurrence"></a>

## Edit one use of a repeated step

Apply a correction after the second of three identical increments, then undo it. Follow [`selected-occurrence.rs`](selected-occurrence.rs).

```sh
cargo run --locked --quiet --bin selected-occurrence
```

1. Repeated child names receive numbered selectors. The second occurrence is `advance_2()`.
2. A multiplier after the second increment changes the third input. Apply the inverse configuration change to the same child with `without_plugin`.

Expected output

```text
Original / adjusted / restored = (3, 21, 3)
```

**Try it yourself** — Move both selectors to `advance_3()`. The multiplier now runs after the last increment.
