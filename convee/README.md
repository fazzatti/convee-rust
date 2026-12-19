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

## Using Convee in an application

For a new application, add `convee = "1"` under `[dependencies]` after publication. A checkout also works with a path to the `convee` workspace member. The SDK supplies its own default macros. Keep the dependency name `convee` or bring a renamed dependency into scope with `extern crate my_alias as convee;` at the crate root.

- Start with [callable functions](https://github.com/fazzatti/convee-rust/tree/64a76e766e91014df271d1ea0c2b50dcd5fe960c/examples/steps). `step` takes ownership. `step_ref` borrows a value for reading and `step_mut` returns the edited input.
- Choose [named children](https://github.com/fazzatti/convee-rust/tree/64a76e766e91014df271d1ea0c2b50dcd5fe960c/examples/pipelines) for policies that change individual stages. A plugin on the pipeline sees the input to the entire pipeline and its final output.
- Use [typed context](https://github.com/fazzatti/convee-rust/tree/64a76e766e91014df271d1ea0c2b50dcd5fe960c/examples/context) when a step needs a service. Keep a new context per request, fork for independent history, and explicitly retain only the data that you need.
- Inspect the [error cases](https://github.com/fazzatti/convee-rust/tree/64a76e766e91014df271d1ea0c2b50dcd5fe960c/examples/errors) before adding recovery. A domain error and a failed cleanup can coexist.
- Study [application examples](https://github.com/fazzatti/convee-rust/tree/64a76e766e91014df271d1ea0c2b50dcd5fe960c/examples/composition) when combining local futures, workers and guest calls.

### Choose an execution model

A plain asynchronous step returns a future polled by its caller. For supervised batches inside a Tokio application enable `features = ["tokio"]`. To run native workers with Tokio, use `features = ["tokio", "parallel"]`. Use `["tokio", "wasmtime"]` for the built-in component host. A compatible runtime adapter can provide task scheduling, worker execution and timers when Tokio is absent.

A batch has one input, any number of jobs and one output. Set a name, concurrency limits and failure policy on the builder before splitting. Join receives a typed structure matching the job descriptors. The following program gives each job an input, bounds the active count and sums the resulting values only after completion.

```rust
#[cfg(feature = "tokio")]
{
    use convee::prelude::*;

    // Start an executor to drive supervision and deadlines for this example.
    let rt = tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap();
    rt.block_on(async {
        let lengths = step_ref(String::len);
        let bytes = concurrent(lengths)
            .named("bytes")
            .concurrency(2)
            .split(|jobs, items: Vec<String>| jobs.jobs(items))
            .join(|sizes| sizes.into_iter().sum::<usize>());
        assert_eq!(bytes(vec!["red".into(), "blue".into()]).await.unwrap(), 7);
    });
}
```

The result is seven UTF-8 bytes. If a job fails in a fallible batch, the default policy skips join. Choose `collect()` before split when the application can use partial results. Use [a shared limit](https://github.com/fazzatti/convee-rust/blob/64a76e766e91014df271d1ea0c2b50dcd5fe960c/examples/concurrent/shared-budget.rs) when overlapping calls must respect the same budget.

### Ownership, cancellation and compatibility

A new worker batch owns its threads through the end of its invocation. A persistent owner starts lazily, can be warmed with `ready` and must live as long as its derived steps. Await `close` to drain accepted calls or `dispose` for permanent shutdown. Configure reopening before construction if the next call should create a new generation. Cancellation requests cooperation. A thread blocked in native code can delay shutdown.

A module caches prepared code. Fresh exports instantiate for each call. Persistent exports share guest state and serialize guest access. Explicitly choose resource limits and grant only required host imports. See [WebAssembly lessons](https://github.com/fazzatti/convee-rust/tree/64a76e766e91014df271d1ea0c2b50dcd5fe960c/examples/wasm).

For Rust 1.x consumers, use the public constructors, documented traits and accessors. The procedural macros are re-exported by the SDK and use the matching version of the macro crate. The Rust and [TypeScript](https://github.com/fazzatti/convee) SDKs have independent release numbers. They share lifecycle behavior and use different host integrations.
