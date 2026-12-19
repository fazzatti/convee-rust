# Steps

A step wraps one function and keeps its input, output, error and execution mode in its type. Call it directly for a new run. Use `run_with` to supply application state or keep execution history.

```rust
use convee::prelude::*;

let double = step(|n: u16| u32::from(n) * 2).named("double");
let rounded = double.with_plugin(plugin().on_output(|n: u32| n / 10 * 10));
assert_eq!(double(17).unwrap(), 34);
assert_eq!(rounded(17).unwrap(), 30);

let parse = try_step(|s: String| s.parse::<u16>());
assert!(parse("x".into()).unwrap_err().domain().is_some());
assert_eq!(pipe(parse).then(double)("21".into()).unwrap(), 42);
```

Calling an ordinary function step without hooks moves the result straight to the caller. To retain snapshots, pass an explicit `Context` to `run_with`. If a callback or plugin takes a context, its view of the run stays available.

Keep the returned step when adding a plugin. `with_plugin` derives a local definition, so Rust warns if you discard it. Cloning a definition keeps its identity and starts with a fresh call cache.

## Choose a constructor

| Function | Signature of the body | Call |
| --- | --- | --- |
| `step` | `I -> O` | `unit(input)` |
| `try_step` | `I -> Result<O, E>` | `unit(input)` |
| `async_step` | `I -> Future<Output = Result<O, E>>` | `unit(input).await` |
| `step_with`, `try_step_with` | Also accepts `&Context<S>` | `unit.run_with(&ctx, input)` |
| `async_step_with` | Also accepts an owned `Context<S>` | `unit.run_with(&ctx, input).await` |

All calls yield an `Outcome` once complete. `Infallible` means the body has no domain error. An attached hook or runtime can still fail. `is_sync()` inspects the mode. `as_async()` allows asynchronous hooks on a synchronous definition. It runs the same body on the polling thread.

```rust
use convee::prelude::*;

struct Stock(u32);
let reserve = try_step_with(|qty: u32, c: &Context<Stock>| {
    c.state().0.checked_sub(qty).ok_or("out of stock")
});
let ctx = Context::new(Stock(10));
assert_eq!(reserve.run_with(&ctx, 4).unwrap(), 6);
assert_eq!(reserve.run_with(&ctx, 11).unwrap_err().domain(), Some(&"out of stock"));
```

## Named definitions

With the default `macros` feature, `#[step]` wraps a function at its declaration. The name becomes a callable step. Zero arguments use `()`, one uses the value, and multiple arguments use a tuple. A borrowed `&str` takes a `String` at the call site. A slice takes a `Vec`. References are borrowed from the owned input for the duration of the body.

```rust
#[cfg(feature = "macros")]
mod example {
    use convee::prelude::*;

    #[step(id = "price")]
    pub fn total(price: u32, units: u32) -> Result<u32, &'static str> {
        price.checked_mul(units).ok_or("overflow")
    }
}
#[cfg(feature = "macros")]
assert_eq!(example::total((7, 6)).unwrap(), 42);
```

Inputs and outputs satisfy `Clone + Send + Sync + 'static` for snapshots and cross-thread use. Use `Arc` around large immutable values. State and domain errors can be non-cloneable. The context type is checked before execution.

```compile_fail
use convee::prelude::*;
let tagged = step_with(|v: u8, _: &Context<String>| v);
tagged.run_with(&Context::new(42u32), 1);
```

## Custom processes

Implement `Unit` for the signature and `Process<S>` for plan creation. Calling a step captures its plan immediately, even when the call returns a future. Keep `plan()` free of resource acquisition. If it panics, Convee returns `RT_PANIC` with the failing step's identity. No hooks have started on that step. An enclosing pipeline can handle the failure and runs its own finalizers. A native worker retires its slot after a panic. An ordinary `Err` preserves the healthy slot.

For a supervised call, `start(&ctx, input)` immediately submits work and returns a `Running` handle. `supervised(&ctx, input)` starts on the first poll. Dropping the handle requests cancellation while the executor finishes cleanup.
