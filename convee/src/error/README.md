# Typed errors

`Outcome<T, E>` is a `Result<T, ConveeError<E>>`. A domain failure keeps its original Rust type. A framework failure keeps a code, bounded message, location and original diagnostic value. Cleanup failures are recorded separately.

```rust
use convee::prelude::*;

let reserve = try_step(|n: u16| if n > 3 { Err("sold out") } else { Ok(n) });
let guarded = reserve
    .with_plugin(plugin().try_input(|n: u16| if n == 0 { Err(0u8) } else { Ok(n) }))
    .with_plugin(plugin().on_error(|_: &str| Err::<u16, _>(409u16)));

let rejected: Outcome<u16, Either<u8, u16>> = guarded(0);
assert_eq!(rejected.unwrap_err().domain(), Some(&Either::Left(0)));
assert_eq!(guarded(4).unwrap_err().domain(), Some(&Either::Right(409)));
assert_eq!(guarded(2).unwrap(), 2);
```

`on_error` can replace the body error with a different type. `recover` eliminates the domain error of the body by returning a value. Each fallible gate adds `Either<GateError, PreviousError>` around the visible result. Each `then` adds `Either<PrefixError, NextError>`. The type system rejects a recovery producing the wrong output.

```compile_fail
use convee::prelude::*;
let parse = try_step(|s: String| s.parse::<u16>());
let _ = parse.with_plugin(plugin().recover(|_| "wrong type"));
```

## Define reusable errors

Use an ordinary Rust error as the domain value, or define an `ErrorCatalog` for stable codes across services. The metadata type belongs to each definition. A message override applies only to that occurrence.

```rust
use convee::{error::{ErrorCatalog, ErrorKind}, prelude::*};

const ORDERS: ErrorCatalog = ErrorCatalog::new("order", "shop/checkout");
const MISSING: ErrorKind<u64> = ORDERS.define("MISSING", "Order unavailable");

let read = try_step(|id: u64| {
    Err::<String, _>(MISSING.create(id).with_message("Order expired"))
});
let failed = read(42).unwrap_err();
let cause = failed.domain().unwrap();
assert!(MISSING.matches(cause));
assert_eq!(cause.meta, 42);
assert_eq!(cause.kind().code, "MISSING");
assert_eq!(cause.message(), "Order expired");
assert_eq!(failed.code(), "DOMAIN");
```

A definition checks the exact code, domain and source. The Rust compiler checks metadata. `CatalogError::unexpected(value)` accepts arbitrary domain values. `CatalogError::from_error(error)` preserves a native error as a source. `with_cause` attaches a native error, while `with_value` stores another typed cause. Use `cause::<T>()` to borrow it. The default logging view omits raw metadata, guidance and causes. Redact any message containing private values.

## Preserve the original failure

```rust
use convee::prelude::*;

let operation = try_step(|_: ()| Err::<(), _>("body")).named("write")
    .with_plugin(plugin().named("lease").try_finally(|_: Context| Err(17u16)));
let error = pipe(operation).named("save")(()).unwrap_err();

assert_eq!(error.code(), "RT_000");
assert_eq!(error.domain(), Some(&"body"));
assert_eq!(error.cleanup[0].cause::<u16>(), Some(&17));
assert_eq!(error.trace[0].step.as_ref(), "write");
assert_eq!(error.report().cleanup[0].frame.plugin.as_deref(), Some("lease"));
```

`RT_000` means at least one cleanup operation failed. A finalizer returning `Err` contributes a `PLG_FINALLY` diagnostic, whether defined with a macro or a builder. In a cleanup-only failure, `cause` is absent. Inspect `domain()` and `runtime_cause()` independently of the overall code. `map` converts a typed domain cause while keeping cleanup and trace details. An unwinding panic during a hook or body is reported as `RT_PANIC`. Process termination, aborting panics and a stopped executor cannot guarantee cleanup.

Convee errors implement `std::error::Error`, so you can use `?` in a function returning `Result<T, Box<dyn std::error::Error>>`. The source chain exposes the primary runtime diagnostic or the first cleanup failure. Domain payloads stay typed even when they only implement `Debug`. Inspect them with `domain()`. Worker errors link to their task error and component faults link to their first cause. The collections keep every additional failure.

Every frame keeps `root_run_id` across child contexts and native worker calls. Use `run_id` for one context and `invocation_id` for one call. `FrameKind` distinguishes a root, step, pipe or plugin. A plugin frame includes both the plugin ID and the ID of the unit it wraps.

`report()` produces a logging projection. It caps each list at 100 entries and limits diagnostic strings to 1,024 characters. `omitted` counts additional entries. The `serde` feature makes reports serializable. Debug output can contain sensitive data, so redact application values before forwarding reports.

## Run a complete example

- [Tell input rejection from a body failure](https://github.com/fazzatti/convee-rust/blob/64a76e766e91014df271d1ea0c2b50dcd5fe960c/examples/errors/typed-recovery.rs) — Map reservations to two typed errors, then recover only an eligible body failure.
- [Preserve a primary failure and a cleanup failure](https://github.com/fazzatti/convee-rust/blob/64a76e766e91014df271d1ea0c2b50dcd5fe960c/examples/errors/cleanup-trace.rs) — Inspect a write error and the separate release diagnostic after a transaction fails.
- [Identify an error and serialize a report](https://github.com/fazzatti/convee-rust/blob/64a76e766e91014df271d1ea0c2b50dcd5fe960c/examples/errors/catalog-report.rs) — Match a known failure by catalog identity and log a small, explicit summary.

See the [commands and expected results](https://github.com/fazzatti/convee-rust/tree/64a76e766e91014df271d1ea0c2b50dcd5fe960c/examples/errors) or the [complete lesson index](https://github.com/fazzatti/convee-rust/tree/64a76e766e91014df271d1ea0c2b50dcd5fe960c/examples).
