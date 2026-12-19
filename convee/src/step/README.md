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
| `step_ref`, `try_step_ref` | `&I -> O` or `&I -> Result<O, E>` | `unit(input)` |
| `step_mut`, `try_step_mut` | `&mut I -> ()` or `&mut I -> Result<(), E>` | `unit(input)` returns the edited input on success |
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

## Read, edit or forward

Use `&T` to read the current version. A single `&mut T` with no return annotation forwards the edited value. **Migration note** — older definitions with this signature discarded the value. Write `-> ()` explicitly to keep that behavior. A typed return such as `-> usize` always supplies the next value.

Use `#[step(pass)]` to forward a borrowed input after validation or a fallible edit. It accepts `()` or `Result<(), E>`. A failure skips the next step. Recovery receives the effective input from before the edit.

```rust
#[cfg(feature = "macros")]
mod document {
    use convee::prelude::*;

    #[step(pass)]
    pub fn validate(text: &str) -> Result<(), &'static str> {
        if text.is_empty() { Err("empty document") } else { Ok(()) }
    }

    #[step]
    pub fn normalize(text: &mut String) { text.make_ascii_lowercase(); }

    #[step]
    pub fn words(text: &str) -> usize { text.split_whitespace().count() }

    #[pipe]
    pub fn analyze() {
        validate;
        normalize;
        words;
    }
}
#[cfg(feature = "macros")]
assert_eq!(document::analyze("Read Me".into()).unwrap(), 2);
```

With macros disabled, the same borrowed and edited parameters work in closures.

```rust
use convee::prelude::*;

let normalize = step_mut(|text: &mut String| text.make_ascii_lowercase());
let check = try_step_ref(|text: &String| text.parse::<u32>());
let parse = pipe(normalize).then(check);
assert_eq!(parse("42".into()).unwrap(), 42);
```

The caller still supplies owned inputs. Convee borrows the entire tuple if all data parameters are references. A parameter taken by value requires an owned tuple. Context injection is independent of this decision. See [shared results and capture](https://github.com/fazzatti/convee-rust/blob/64a76e766e91014df271d1ea0c2b50dcd5fe960c/convee/src/context/README.md#share-versions-of-a-large-value) when retaining large values.

Inputs and outputs satisfy `Clone + Send + Sync + 'static` for snapshots and cross-thread use. State and domain errors can be non-cloneable. The context type is checked before execution.

```compile_fail
use convee::prelude::*;
let tagged = step_with(|v: u8, _: &Context<String>| v);
tagged.run_with(&Context::new(42u32), 1);
```

## Custom processes

Implement `Unit` for the signature and `Process<S>` for plan creation. Calling a step captures its plan immediately, even when the call returns a future. Keep `plan()` free of resource acquisition. If it panics, Convee returns `RT_PANIC` with the failing step's identity. No hooks have started on that step. An enclosing pipeline can handle the failure and runs its own finalizers. A native worker retires its slot after a panic. An ordinary `Err` preserves the healthy slot.

For a supervised call, `start(&ctx, input)` immediately submits work and returns a `Running` handle. `supervised(&ctx, input)` starts on the first poll. Dropping the handle requests cancellation while the executor finishes cleanup.

## Run a complete example

- [Wrap an existing function](https://github.com/fazzatti/convee-rust/blob/64a76e766e91014df271d1ea0c2b50dcd5fe960c/examples/steps/first-step.rs) — Convert a page count to sheets while keeping the function usable on its own.
- [Check a tuple and handle a domain error](https://github.com/fazzatti/convee-rust/blob/64a76e766e91014df271d1ea0c2b50dcd5fe960c/examples/steps/typed-input.rs) — One typed input can carry several arguments, including values that make the operation fail.
- [Validate, edit and borrow a document](https://github.com/fazzatti/convee-rust/blob/64a76e766e91014df271d1ea0c2b50dcd5fe960c/examples/steps/borrow-edit.rs) — Keep a single owned String across three steps without making callers work with references.

See the [commands and expected results](https://github.com/fazzatti/convee-rust/tree/64a76e766e91014df271d1ea0c2b50dcd5fe960c/examples/steps) or the [complete lesson index](https://github.com/fazzatti/convee-rust/tree/64a76e766e91014df271d1ea0c2b50dcd5fe960c/examples).
