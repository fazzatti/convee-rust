# Convee

A process takes one input, executes a controlled sequence of hooks around a body, and returns a typed outcome. Group processes into a pipe or a batch and apply the same lifecycle to the group.

```rust
use convee::prelude::*;

let read = try_step(|s: String| s.parse::<u32>()).named("read");
let render = step(|n: u32| format!("quantity {n}"));
let label = pipe(read.clone()).then(render).named("label");
let optional = label.with_plugin(plugin().recover(|_| "unknown".to_owned()));

assert_eq!(label("7".into()).unwrap(), "quantity 7");
assert!(label("".into()).is_err());
assert_eq!(optional("".into()).unwrap(), "unknown");

let ctx = Context::new(());
label.run_with(&ctx, "42".into()).unwrap();
assert_eq!(ctx.output_of(&read).as_deref(), Some(&42));
```

`step` wraps a plain return value, `try_step` wraps a `Result`, and `async_step` wraps a future yielding a `Result`. Call the resulting step directly or supply a `Context` with `run_with`. A chain becomes asynchronous as soon as it contains an asynchronous stage.

## Features

| Cargo feature | What it enables |
| --- | --- |
| No features | Functions, typed context, plugins, pipelines, concurrent batches, custom runtimes, guest export macro |
| `macros` (default) | `#[step]`, `#[plugin]`, `#[pipe]` |
| `tokio` | Automatic detection inside a Tokio runtime or explicit `runtime::Tokio(handle)` |
| `smol` | Explicit `runtime::Smol` adapter using the global executor and async-io |
| `parallel` | Dedicated worker threads with invocation or persistent lifetime |
| `wasm` | Engine-neutral host bindings, preparation cache and instance ownership |
| `wasmtime` | Component Model host, including `wasm`. Use Rust 1.95 or newer |
| `serde` | Serialization of bounded error reports |

The core targets Rust 1.88 and edition 2024. `default-features = false` removes the attribute macros. An ordinary async step runs on the executor polling it. Supervision, worker ownership timers and deadlines need runtime services. Enable one adapter or supply your own through `Context::with_runtime`.

## The execution contract

1. Input handlers run in registration order. Each sees the previous effective value.
2. The body sees the final input. A body error can be replaced or recovered.
3. Output handlers receive the successful or recovered value.
4. Finalizers run in registration order, including after gate failures. Cleanup diagnostics are retained together.

A step returns `Outcome<O, E>`, which is `Result<O, ConveeError<E>>`. Inspect `domain()`, `runtime_cause()`, `trace` and `cleanup` independently. Use `.with_plugin(...)` on the definition for local policies. `.steps()` selects a child of a pipeline. `concurrent` and `parallel` use the same `.split(...).join(...)` shape and supervise execution by default.

For a large input, use `step_ref` for readers and `step_mut` for editors. Both keep the usual owned call signature. `run_shared_with` can return the same `Arc` as a retained output. With `split_shared`, multiple tasks or workers can use `job_shared` on one input.

See the [capability guides and examples](https://github.com/fazzatti/convee-rust) for complete workflows.
