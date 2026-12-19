# Convee for Rust

Turn Rust functions into callable steps. Combine steps into a typed pipeline, add policies at specific boundaries, and run the same definition with different inputs or services. Convee keeps application failures, runtime diagnostics and cleanup errors visible to the caller.

[Run a lesson](examples/README.md) · [Crate guide](convee/README.md) · [Attribute reference](convee-macros/README.md) · [TypeScript comparison](#relationship-to-typescript) · [Verification](verification/README.md)

## Start here

Use Rust 1.88 or newer for the core. The bundled Wasmtime host needs Rust 1.95 or newer. The examples in this repository use edition 2024.

**From this repository** run the first lesson without publishing or installing Convee globally.

```sh
cd examples
cargo run --locked --quiet --bin first-step
```

Expected output is `7 pages need 4 sheets. Empty job needs 0.` Choose another program from the [40 runnable lessons](examples/README.md). All the Rust lesson binaries work without service credentials. Cargo needs network access the first time it fetches dependencies.

**From an application** add the SDK to `Cargo.toml`. Use the registry entry once version 1.0.0 is published, or the local path while working with a checkout.

```toml
[dependencies]
convee = "1"
# For a sibling checkout, replace the line above with
# convee = { path = "../convee-rust/convee" }
```

The SDK re-exports its attribute macros. Keep the dependency named `convee` so generated paths resolve. If your manifest gives the dependency another name, for example `my_alias`, put `extern crate my_alias as convee;` at the root of the consuming crate. You do not need a second dependency on `convee-macros`.

## A pipeline you can call

Put this complete program in `src/main.rs` and run `cargo run`. The original counts two words. The newsroom needs to count a prefix too, so it derives its own policy at the exact step where text is still available.

```rust
use convee::prelude::*;

// The caller gives the pipeline an owned String. This function only reads it.
#[step]
fn normalize(text: &str) -> String {
    text.trim().to_lowercase()
}

// Convert the intermediate text into the final output type.
#[step]
fn count(text: &str) -> usize {
    text.split_whitespace().count()
}

// Each adjacent pair is checked by the compiler.
#[pipe]
fn analyze() {
    normalize;
    count;
}

fn main() {
    // Derive a new pipeline. The original still has its own behavior.
    let headline = analyze.steps().normalize()
        .with_plugin(plugin().on_output(|s: String| format!("title {s}")));

    let plain = analyze("  Rust steps ".into()).unwrap();
    let news = headline("  Rust steps ".into()).unwrap();
    assert_eq!((plain, news), (2, 3));
    println!("Plain {plain} / headline {news}");
}
```

Expected output is `Plain 2 / headline 3`. A plugin on `analyze` itself would receive a `usize` at output. The selector `.steps().normalize()` places the plugin one stage earlier, where the result is still a `String`. Keep the value returned by `with_plugin`. The original definition is reusable.

For closures and runtime choices, use `pipe(first).then(next)` or `chain![first, next]`. Use the named form when you want generated child selectors. A tuple is one input, so a function declared with two data arguments is called as `total((price, units))`.

## What runs during a call

1. **Input** — hooks see the most recent effective value in registration order. A failing validator stops the body.
2. **Body** — one function, pipeline, batch or component export runs. A body failure enters recovery. A failed child stops the rest of its pipeline unless a surrounding policy handles it.
3. **Recovery** — handle a domain cause, map it to a new type, or propagate it. Recovery receives the effective input from before the failing body. A successful recovery continues to output.
4. **Output** — hooks transform or inspect the result. Input and output rejections skip recovery at that level. An enclosing pipeline can still handle the failure.
5. **Cleanup** — registered finalizers run in order for a started lifecycle that drains to completion. Multiple cleanup errors are retained alongside the original cause. For work that may outlive a dropped future, use supervision and keep the executor alive.

A call returns `Outcome<O, E>`, which is `Result<O, ConveeError<E>>`. A synchronous call returns it immediately. A single asynchronous step makes the composed pipeline awaitable. The assertions above use `unwrap` for a known input. In an application inspect `domain()`, `runtime_cause()`, `cleanup` and `trace` before deciding whether to retry.

| Decision | Use | Follow the code |
| --- | --- | --- |
| Reject bad input before work | `#[step(pass)]` or a fallible input hook | [Borrow, edit and validate](examples/steps/borrow-edit.rs) |
| Keep the value and add an observation | `inspect_input` or `inspect_output` | [Hook order](examples/plugins/hook-order.rs) |
| Handle a known failure | `recover` or `on_error` | [Typed recovery](examples/errors/typed-recovery.rs) |
| Inspect a failure with cleanup diagnostics | `report()` and typed causes | [Two failures in one call](examples/errors/cleanup-trace.rs) |
| Retry a repeatable read once | Capture the original step in a derived policy | [Bounded retry](examples/composition/bounded-retry.rs) |
| Configure a child after composition | `.steps()` and a named selector | [Repeated children](examples/pipelines/selected-occurrence.rs) |

## Inputs, state and history

Inputs and outputs implement `Clone + Send + Sync + 'static`. Pass owned data at the call site. Use `&T` in a reader and `&mut T` when changing that version. A single mutable argument with no return annotation forwards the edited value. An explicit `-> ()` discards it. For validation or a fallible edit that should keep the input, use `#[step(pass)]`. A step taking `&str` accepts an owned `String`, and a step taking a slice accepts a `Vec`.

Choose `Context<S>` when a step needs application state, a runtime or retained history. A state type can satisfy several traits so each step asks for the smallest capability it needs. Supply the context with `run_with(&ctx, input)`. Clone the context to share one run or use `fork` for an independent child history.

| Retention choice | What remains after completion | Example |
| --- | --- | --- |
| `Capture::None` | Metadata, the caller's return value and deliberately stored state | [Invocation and plugin stores](examples/context/scoped-state.rs) |
| `Capture::Outputs` | Completed outputs without retaining inputs | [Intermediate review](examples/composition/import-review.rs) |
| `Capture::All` | Input and output versions for inspection | [History and forks](examples/context/capture-history.rs) |

For large data, `run_shared` and `run_shared_with` can share the output allocation with history. Edits detach when another handle still owns a version. A consuming step or a full snapshot may still need a copy. Interior mutation through a shared lock can change what earlier readers observe. See [shared versions](examples/context/shared-snapshot.rs).

## Choose how work runs

| Workload | Starting point | Lifetime and trade-off |
| --- | --- | --- |
| Ordered transformations | `pipe(first).then(next)` | One output becomes the next input. A failure skips remaining children |
| Waiting on independent I/O | `concurrent(task)` | Futures share the caller's process. Blocking work can delay siblings |
| CPU-intensive work | `parallel(worker(step).count(3))` | Dedicated native threads owned by each invocation by default |
| Repeated work with costly setup | `.persistent(policy)` | Retain the owner across calls and await shutdown |
| Component-defined calculation | `wasm(component).fresh()` | Share prepared code with an independent guest per call |
| Guest state across calls | `module.persistent(policy)` | Serialize access to a live instance. Traps retire it |

### From one request to many jobs

A batch is itself a step. Configure `named`, capacity, timeouts and failure policy on the builder **before** splitting. The split maps one input to a tree of job descriptors. Join receives the same shape, with values in request order, after work and cleanup finish. Job completion order can differ.

```rust
use convee::prelude::*;

#[tokio::main(flavor = "current_thread")]
async fn main() {
    // Readers return different types but can share the same document.
    let title = step_ref(|s: &String| s.lines().next().unwrap_or_default().to_owned());
    let words = step_ref(|s: &String| s.split_whitespace().count());
    let report = concurrent((title, words))
        .named("report")
        .split_shared(|(title, words), text| {
            (title.job_shared(text), words.job_shared(text))
        })
        .join_values();

    // Tuple positions fix the output types. Only the two requested jobs run.
    let result: (String, usize) = report("Rust steps\nA guide".into()).await.unwrap();
    assert_eq!(result, ("Rust steps".into(), 4));
    println!("{} / {} words", result.0, result.1);
}
```

For this second program, enable `convee = { version = "1", features = ["tokio"] }` and add `tokio = { version = "1", features = ["macros", "rt", "time"] }`. The output is `Rust steps / 4 words`.

- **Capacity** — seven slots and two jobs run at most two jobs at once. Twenty jobs can reuse those seven slots. Different worker groups progress independently. A count never duplicates the input.
- **Admission** — `max_pending` covers active and queued leaves, including cleanup. An oversized batch is rejected as a whole. `CapacityScope::Shared` shares a concurrent definition's budget across calls.
- **Failures** — default mode skips join if a job fails. `.collect()` before split passes one typed result per leaf. A batch deadline or failed admission still affects the whole call.
- **Cancellation** — a deadline signals running work, skips queued work and drains started jobs. A native thread that ignores cancellation can delay shutdown. Use `start` and `cancel_and_wait` to request cancellation and observe the completed lifecycle.
- **Ownership** — `close()` drains and closes. With `reopen_on_use(true)`, successful close permits a fresh generation. `dispose()` is terminal. A configured idle timer needs a working timer adapter. Keep the owner alive as long as derived steps can be called.

### Runtime features

The default feature enables macros. `default-features = false` keeps the function builders, hooks, typed context, pipelines and concurrent scheduler. Ordinary futures use the caller's executor. Supervision is enabled by default for concurrent and parallel work, which needs a runtime. Enable `tokio`, pass the `smol` adapter explicitly, or implement `Runtime`.

Enable `parallel` for worker threads, `wasm` for custom guest bindings, `wasmtime` for the bundled Component Model host, or `serde` for serializable diagnostic projections. A worker plugin can surround the whole batch, each caller-side dispatch, or a step inside a worker. See [three plugin scopes](examples/workers/plugin-scopes.rs) and [all feature combinations](convee/README.md#features).

## Run complete applications

Start in `examples/`. The source files contain the input fixtures, comments above each transition and assertions for the expected outcomes.

| Application | Command | What to inspect |
| --- | --- | --- |
| [Import review](examples/composition/import-review.rs) | `cargo run --locked --features async --bin import-review` | Two invalid lines, one typed review and a formatted receipt |
| [Document dispatch](examples/composition/dispatch-report.rs) | `cargo run --locked --features threads --bin dispatch-report` | A strict lookup stage followed by independent native worker groups |
| [Processing line](examples/composition/processing-line.rs) | `cargo run --locked --features threads,components --bin processing-line` | The component returns 28 and the pipeline policy caps the displayed value at 20 |
| [Document component](examples/document/README.md) | `cargo test --locked --manifest-path document/Cargo.toml` | A Rust guest that TypeScript can also load through generated bindings |

## Choose a capability

| Goal | Guide |
| --- | --- |
| Wrap an existing function or declare a callable | [Steps](convee/src/step/README.md) · [Attribute macros](convee-macros/README.md) |
| Transform values, recover, release resources | [Plugins](convee/src/plugin/README.md) · [Errors](convee/src/error/README.md) |
| Chain steps and customize a named child | [Pipelines](convee/src/pipe/README.md) |
| Pass typed state and inspect completed calls | [Run context](convee/src/context/README.md) |
| Bound asynchronous work in the current process | [Concurrency](convee/src/concurrent/README.md) · [Split and join](convee/src/batch/README.md) |
| Run CPU work on independent native threads | [Parallel workers](convee/src/parallel/README.md) · [Resource ownership](convee/src/ownership/README.md) |
| Select an executor or stop an invocation | [Runtime and cancellation](convee/src/runtime/README.md) |
| Call a component or expose selected Rust functions | [WASM host](convee/src/wasm/README.md) · [WIT guest](convee/src/guest/README.md) · [Rust and TypeScript example](examples/document/README.md) |

## Relationship to TypeScript

The [TypeScript SDK](https://github.com/fazzatti/convee) and this crate share the lifecycle and split-and-join model. Rust uses owned inputs, tuples for multiple parameters, typed `Result` values, immutable derivations, and trait bounds for context requirements. Native workers can move Rust values directly. WIT is the portable boundary for separately compiled components.

| TypeScript use | Rust equivalent |
| --- | --- |
| `await sum(2, 3)` or `sum.run(2, 3)` | `sum((2, 3))?` for an immediate step, `sum((2, 3)).await?` for an async one |
| Attach a plugin with `use` | Keep the derived value from `let configured = unit.with_plugin(policy)` |
| One-off `runWith({ plugins, context }, input)` | `unit.with_plugin(policy).run_with(&ctx, input)` |
| Remove a plugin by ID | `without_plugin(id)` for type-preserving edits, or reuse the original definition |
| Select an inner step by name | `analyze.steps().normalize().with_plugin(policy)` |
| `concurrent` with shared limits | `concurrent(task).capacity_scope(CapacityScope::Shared)` |
| Worker module and count | `parallel(worker(unit).count(3))` with an independent Rust thread per active slot |
| Persistent workers or WASM instances | `.persistent(policy)`, then explicit `close` or `dispose` |
| Generated WIT bindings | `wasm(component).fresh()` with typed exports, or bind a custom engine |

Rust threads can exchange owned values or share an input through `split_shared` and `job_shared`. Readers borrow `&T`. Editors receive `&mut T` and detach when an earlier version is still shared. See [shared inputs](convee/src/batch/README.md#one-input-for-several-jobs) and [snapshot ownership](convee/src/context/README.md#share-versions-of-a-large-value). Worker cancellation requests cooperation from the running code. A task blocked in native code can delay cleanup. See the [runtime guide](convee/src/runtime/README.md) before choosing a deadline.

The [SDK map](verification/README.md#sdk-parity) links TypeScript exports, errors and tests to their Rust counterparts. The [verification guide](verification/README.md) covers [CRAP and coverage](verification/README.md#complexity-and-crap), benchmarks, cross-language tests and the limits of the formal proofs.

## License

[MIT](LICENSE)
