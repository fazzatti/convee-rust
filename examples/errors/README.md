# Failure handling and diagnostics

[Lesson index](../README.md) · [SDK guide](../../convee/src/error/README.md)

Work backwards from the caller’s decision. Distinguish rejection from recovery, preserve two failures from one invocation, then produce a logging projection.

Run these commands from `examples/` with Rust 1.88 or later. Each program is independent. The checks stop execution if a result differs from the explanation.

<a id="typed-recovery"></a>

## Tell input rejection from a body failure

Map reservations to two typed errors, then recover only an eligible body failure. Follow [`typed-recovery.rs`](typed-recovery.rs).

```sh
cargo run --locked --quiet --bin typed-recovery
```

1. The input policy rejects zero. The reservation body can still fail when the request exceeds capacity.
2. The explicit `Outcome` annotation demonstrates the two error types kept by `Either`. The second definition recovers only the body error.
3. A recovered zero is a successful waitlist outcome. An invalid request remains an error.

Expected output

```text
Zero rejected. Full maps to 409. Waitlist confirms 0 seats.
```

**Try it yourself** — Try three seats. Both policies should agree on the confirmed number.

<a id="cleanup-trace"></a>

## Preserve a primary failure and a cleanup failure

Inspect a write error and the separate release diagnostic after a transaction fails. Follow [`cleanup-trace.rs`](cleanup-trace.rs).

```sh
cargo run --locked --quiet --bin cleanup-trace
```

1. The child reports an application error. Its first finalizer fails with a different error type.
2. A second finalizer still flushes the audit. Inspect the original domain value, the typed cleanup entry and the plugin name in the report.
3. The outer code prioritizes cleanup. Retrying blindly could repeat a partially completed operation.

Expected output

```text
audit flushed
Write refused. Cleanup failed in lease with code 17.
```

**Try it yourself** — Make the write succeed while keeping the failing release. Inspect the now absent domain error.

<a id="catalog-report"></a>

## Identify an error and serialize a report

Match a known failure by catalog identity and log a small, explicit summary. Follow [`catalog-report.rs`](catalog-report.rs).

```sh
cargo run --locked --quiet --features reports --bin catalog-report
```

1. Keep the domain, source and stable code in a catalog. Match the catalog entry even when the message changes.
2. Read typed metadata inside the application. Serialize the diagnostic projection with the SDK’s `serde` feature and choose the fields to display.

Expected output

```text
MISSING / Order expired
```

**Try it yourself** — Define a second catalog with another source and the same short code. Check that it does not match.
