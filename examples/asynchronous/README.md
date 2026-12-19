# Async steps and runtime services

[Lesson index](../README.md) · [SDK guide](../../convee/src/runtime/README.md)

One async child changes how the whole chain is called. These examples cover a mixed pipeline, asynchronous policies, supervised cancellation, and a second executor.

Run these commands from `examples/` with Rust 1.88 or later. Each program is independent. The checks stop execution if a result differs from the explanation.

<a id="mixed-pipeline"></a>

## Add an async step to a synchronous pipeline

Fetch local fixture data between two synchronous transformations and await the composed call once. Follow [`mixed-pipeline.rs`](mixed-pipeline.rs).

```sh
cargo run --locked --quiet --features async --bin mixed-pipeline
```

1. Read the three functions in order. The lookup deliberately suspends and uses a local fixture.
2. The pipeline inherits async execution. Await it once and compare the successful and missing keys.

Expected output

```text
Fern has 12 in stock. Pine is unknown.
```

**Try it yourself** — Add a new fixture with zero units. A successful zero and an unknown item should remain distinguishable.

<a id="async-policy"></a>

## Recover asynchronously with context

Consult a fallback value only when a failed request is eligible for recovery. Follow [`async-policy.rs`](async-policy.rs).

```sh
cargo run --locked --quiet --features async --bin async-policy
```

1. Use `as_async()` before attaching a suspending hook. It keeps the actual source synchronous.
2. The recovery handler sees the original error, effective input and context across an await. It recovers only key 7.
3. An output hook formats the recovered value. Key 8 keeps its original domain cause.

Expected output

```text
cache/map recovered. Request 8 propagated its original error.
```

**Try it yourself** — Add an output hook to the unconfigured source. Check whether a failed result reaches it.

<a id="cancel-and-drain"></a>

## Cancel work and wait for cleanup

Signal a child invocation, await its finalizer and keep its parent context usable. Follow [`cancel-and-drain.rs`](cancel-and-drain.rs).

```sh
cargo run --locked --quiet --features async --bin cancel-and-drain
```

1. The body explicitly observes cancellation. An arbitrary blocking operation can delay shutdown.
2. The cleanup flag belongs to both the caller and the finalizer. Checking after `cancel_and_wait` avoids relying on a sleep.
3. The signal travels down to the invocation. The parent can start another operation.

Expected output

```text
Child stopped. Lease released. Parent still active.
```

**Try it yourself** — Use `handle.cancel()` and then await the handle. Compare the moment you request cancellation with the moment you observe cleanup.

<a id="smol-adapter"></a>

## Choose a runtime explicitly

Run a supervised batch with the Smol adapter while the caller uses a small local executor. Follow [`smol-adapter.rs`](smol-adapter.rs).

```sh
cargo run --locked --quiet --features alternate --bin smol-adapter
```

1. The task body does not depend on an executor. The caller polls its result using `block_on`.
2. Supply the Smol adapter through the context. Supervision can now spawn work even when the caller has no active Tokio runtime.

Expected output

```text
Metres in request order = [3000, 1000, 4000]
```

**Try it yourself** — Run the documented command without `with_runtime(Smol)`. Inspect the missing runtime error, then restore the adapter.

<a id="custom-runtime"></a>

## Instrument a runtime adapter

Observe supervised work without coupling a reusable application step to a particular executor. Follow [`custom-runtime.rs`](custom-runtime.rs).

```sh
cargo run --locked --quiet --features async --bin custom-runtime
```

1. A small adapter delegates spawning and timers to Tokio. The counter records successful submissions.
2. Run the same step directly and under supervision. Only the supervised call needs a task.
3. For dedicated worker threads, an adapter that needs a reactor should also implement the feature-gated `Runtime::block_on`. This example uses only caller-side execution.

Expected output

```text
Direct 25. Supervised 36. One task submitted.
```

**Try it yourself** — Call the supervised step a second time and check the counter. The step itself needs no changes.
