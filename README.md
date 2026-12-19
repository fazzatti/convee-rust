# Convee for Rust

Convee is a Rust SDK for defining reusable, type-checked processes. A process takes one input and returns one outcome. Its plugins can validate or transform the input, recover from a failure, change the output and release resources.

A single function, a pipeline, a batch of jobs and a WebAssembly export all expose the same step API. You can attach a policy to an entire operation or to one stage inside it. Attaching a plugin produces a new definition without changing the original.

[Architecture](#architecture) · [Usage](#usage) · [Execution models](#execution-models) · [Cargo features](#cargo-features) · [Examples](#learn-by-example) · [Verification](#compatibility-and-verification)

## Architecture

Convee separates the **definition** of a process from the **state of a call**. Rust checks the types connecting stages at compile time. Each invocation gets an execution plan with the hooks selected for that definition.

| Component | Responsibility |
| --- | --- |
| [Step](convee/src/step/README.md) | `Unit` declares the input, output, error and execution mode. `Process<S>` builds a plan for a compatible state type. `Step<D>` makes the definition callable. |
| [Pipeline](convee/src/pipe/README.md) | Connects each child’s output to the next input. The whole pipeline can itself be a child. |
| [Plugin](convee/src/plugin/README.md) | Installs hooks at the boundary of a step, a pipeline or a batch. A fallible hook can change the domain error type visible to callers. |
| [Context](convee/src/context/README.md) | Carries application state, cancellation, runtime services and the history of a run. |
| [Batch](convee/src/batch/README.md) | Splits an input into typed jobs, limits active work and joins the results in the shape requested by the split. |

### Invocation lifecycle

```mermaid
flowchart LR
    input[Input hooks] --> body[Body]
    body -->|Success| output[Output hooks]
    body -->|Failure| recovery[Error hooks]
    recovery -->|Recovered| output
    input -->|Rejected| cleanup[Finalizers]
    recovery -->|Unrecovered| cleanup
    output --> cleanup
    cleanup --> result[Outcome]
```

Hooks in each phase run in registration order. Each input or output hook sees the value left by the previous one. Successful recovery supplies a value to the output hooks. An input or output rejection skips recovery at that boundary. An enclosing pipeline can still handle the child’s failure.

An unrecovered child failure stops subsequent stages. Once a call enters its hooks, finalizers run on both success and failure as the call completes. [`Outcome<O, E>`](convee/src/error/README.md) is `Result<O, ConveeError<E>>`. The error keeps the domain cause, runtime diagnostics, trace and cleanup failures separately, so a cleanup failure can be reported alongside the original cause.

## Usage

The core requires Rust 1.88 or newer. For a sibling checkout, add the SDK to your application’s `Cargo.toml`.

```toml
[dependencies]
convee = { path = "../convee-rust/convee" }
```

Once version 1.0.0 is published, use `convee = "1"` for registry installs. The SDK re-exports the [attribute macros](convee-macros/README.md) by default.

```rust
use convee::prelude::*;

#[step]
fn normalize(text: &str) -> String {
    text.trim().to_lowercase()
}

#[step]
fn count(text: &str) -> usize {
    text.split_whitespace().count()
}

#[pipe]
fn analyze() {
    normalize;
    count;
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let headline = analyze
        .steps()
        .normalize()
        .with_plugin(plugin().on_output(|text: String| format!("title {text}")));

    let plain = analyze("  Rust steps ".into())?;
    let news = headline("  Rust steps ".into())?;
    assert_eq!((plain, news), (2, 3));
    println!("Plain {plain} / headline {news}");
    Ok(())
}
```

The plugin runs where `normalize` returns a `String`, before `count` produces a `usize`. The derived pipeline counts the extra word. The original still returns two. A plugin attached directly to `analyze` would see the final count at its output.

For existing functions and closures, use `step(f)`, `try_step(f)` or `async_step(f)`. Compose them with `pipe(first).then(next)` or `chain![first, next]`. Use `#[pipe]` for named child selectors. One async child makes the composed call awaitable.

### State and ownership

Pass owned inputs at the call site. Inputs and outputs implement `Clone + Send + Sync + 'static`. Readers can borrow `&T` and editors can take `&mut T`. An edit copies a shared value when another reader or snapshot still needs the old version. Interior mutability can still expose changes through shared handles. `run_shared` and `run_shared_with` let a caller and history share an output through `Arc`.

Use `unit.run_with(&ctx, input)` when the operation needs application services or retained history. A step can require a capability through a trait bound on `S` in `Context<S>`. Cloning the context shares the run. `fork` creates an independent child history. [Capture policies](convee/src/context/README.md#inspect-live-and-completed-calls) retain metadata alone, outputs by default, or both inputs and outputs.

## Execution models

| API | Where the work runs | Lifetime |
| --- | --- | --- |
| `step`, `pipe` | On the calling thread, or as a future polled by the caller | One invocation |
| [`concurrent`](convee/src/concurrent/README.md) | Bounded futures on an executor for work that can yield | Per-call capacity by default, optionally shared across calls |
| [`parallel`](convee/src/parallel/README.md) | Dedicated native threads for independent CPU work | Per-call workers by default, optionally persistent |
| [`wasm`](convee/src/wasm/README.md) | A typed guest export invoked through host bindings | Shared prepared code with a fresh or persistent instance |

`concurrent` and `parallel` both use `split` and `join`. Capacity limits how many jobs may run at once. The split determines how many jobs exist. Groups progress independently and join receives results in request order. A failed job skips join by default. Use `.collect()` before `.split(...)` to handle individual failures in the join.

<details>
<summary>Async usage with two typed results from one shared input</summary>

Enable the SDK’s `tokio` feature and add `tokio = { version = "1", features = ["macros", "rt", "time"] }` to the application dependencies.

```rust
use convee::prelude::*;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let title = step_ref(|s: &String| s.lines().next().unwrap_or_default().to_owned());
    let words = step_ref(|s: &String| s.split_whitespace().count());
    let report = concurrent((title, words))
        .split_shared(|(title, words), text| {
            (title.job_shared(text), words.job_shared(text))
        })
        .join_values();

    let (title, words): (String, usize) = report("Rust steps\nA guide".into()).await?;
    assert_eq!((title.as_str(), words), ("Rust steps", 4));
    println!("{title} / {words} words");
    Ok(())
}
```

</details>

[Supervision](convee/src/runtime/README.md) is enabled by default for concurrent and parallel batches. It requires a live runtime. Cancellation is cooperative. A blocked worker can delay cleanup. [Persistent owners](convee/src/ownership/README.md) support warmup, idle timeout, graceful `close`, opt-in reopening and permanent `dispose`.

## Cargo features

| Feature | Enables |
| --- | --- |
| `macros` (default) | `#[step]`, `#[pipe]` and `#[plugin]` |
| `tokio`, `smol` | Runtime adapters. Tokio can be detected automatically. Supply Smol or a custom `Runtime` through the context. |
| `parallel` | Native worker groups |
| `wasm` | Engine-independent host bindings, module preparation and instance management |
| `wasmtime` | Component Model host including `wasm`. Requires Rust 1.95 or newer. |
| `serde` | Serializable diagnostic reports |

With `default-features = false`, the function builders, pipelines, plugins, contexts, concurrent scheduler and [`export_steps!` guest macro](convee/src/guest/README.md) remain available. See the [crate guide](convee/README.md) for runtime configuration and dependency aliases.

## Learn by example

Start with [three short programs](examples/README.md#your-first-three-programs) that wrap a function, add a plugin and customize one child of a pipeline. Continue with a [learning path](examples/README.md#choose-a-learning-path) or browse the [examples index](examples/README.md#find-a-lesson). All 40 programs include commented source, a command, expected output and an experiment.

## Compatibility and verification

The [TypeScript SDK](https://github.com/fazzatti/convee) shares the lifecycle and split-and-join model. Rust uses owned values, tuples for multiple arguments, immutable definitions and native threads. WIT connects Rust guests to both hosts. See the [API comparison](examples/README.md#coming-from-typescript) and [TypeScript parity map](verification/README.md#sdk-parity).

The [verification suite](verification/README.md) combines tests against real runtimes with [formal checks](verification/README.md#formal-scope). Kani checks selected Rust functions under explicit bounds. Dafny proves properties of the corresponding models, including hook ordering, job admission and resource ownership.

## License

[MIT](LICENSE)
