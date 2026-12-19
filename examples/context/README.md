# State, history and sharing

[Lesson index](../README.md) · [SDK guide](../../convee/src/context/README.md)

Make a step’s dependencies explicit and choose which values survive its invocation. An application can keep snapshots without forcing every reader to copy a document.

Run these commands from `examples/` with Rust 1.88 or later. Each program is independent. The checks stop execution if a result differs from the explanation.

<a id="capability"></a>

## Supply a capability through a trait

Run the same postage rule against two different application states. Follow [`capability.rs`](capability.rs).

```sh
cargo run --locked --quiet --bin capability
```

1. Read the trait before the implementations. It specifies the one service the step needs.
2. The generated step receives the item count as data. The caller supplies a compatible state through `run_with`.
3. Both calls use the same step without changing the global configuration.

Expected output

```text
Three items cost 45 to ship and 0 to collect.
```

**Try it yourself** — Create a third implementation with a different rate. If you supply a type without the trait, Rust rejects the call.

<a id="capture-history"></a>

## Choose what to remember

Inspect a child step after its pipeline finishes and compare a fork with history disabled. Follow [`capture-history.rs`](capture-history.rs).

```sh
cargo run --locked --quiet --bin capture-history
```

1. Retain a handle to the count definition. A typed lookup returns its intermediate value even after the pipeline returns a string.
2. Fork a second context with capture disabled. Its return value stays usable and the first context still holds its original result.

Expected output

```text
Recorded 3 tokens. Private call returned 2 tokens with no retained count.
```

**Try it yourself** — Use `Capture::Outputs` on the first call. Which of the original input and intermediate output remains available?

<a id="scoped-state"></a>

## Separate invocation data from plugin state

Keep a value across two hooks and deliberately retain only its length after cleanup. Follow [`scoped-state.rs`](scoped-state.rs).

```sh
cargo run --locked --quiet --bin scoped-state
```

1. The input hook saves the raw length in the invocation store. The finalizer removes it and updates a named plugin store.
2. The next call starts with empty scratch space. A previous handle still refers to the first length. History capture and application state are independent.

Expected output

```text
Original byte counts 7 then 3. History disabled.
```

**Try it yourself** — Use a fresh context for the second call. Check which context now owns each length.

<a id="shared-snapshot"></a>

## Retain a version without copying it twice

Use a shared result when the application and its audit context both need the edited document. Follow [`shared-snapshot.rs`](shared-snapshot.rs).

```sh
cargo run --locked --quiet --bin shared-snapshot
```

1. Keep a handle to the original. The mutable step detaches to protect it.
2. Use `Arc::ptr_eq` to distinguish the two versions and prove that the retained output and caller share an allocation.
3. A strong handle keeps its value alive after the context is dropped. Interior mutation can still affect every holder, so prefer ordinary owned data here.

Expected output

```text
DRAFT became draft. The audit shared the output.
```

**Try it yourself** — Switch to `Capture::None`. Keep the original handle and check why the editor must still protect that earlier version.
