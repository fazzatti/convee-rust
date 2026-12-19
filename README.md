# Convee for Rust

Build a process once, apply local policies, and compose it into a larger process. A step can run a function, a pipeline, a batch of futures, native workers, or a WebAssembly export. Each uses the same input, recovery, output and cleanup hooks.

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

fn main() {
    let headline = analyze.steps().normalize()
        .with_plugin(plugin().on_output(|s: String| format!("title {s}")));

    assert_eq!(analyze("  Rust steps ".into()).unwrap(), 2);
    assert_eq!(headline("  Rust steps ".into()).unwrap(), 3);
}
```

`#[pipe]` runs the listed steps in order. The compiler checks each connection. `headline` changes only the `normalize` step in a new pipeline. The original `analyze` stays reusable. A failed step skips downstream work. Every completed invocation runs its registered finalizers, including after recovery.

To assemble the same steps in code, use `let analyze = pipe(normalize).then(count);`. Use `#[pipe]` when you want to select a step by name.

## Try it

From this checkout, add a path dependency to your application's `Cargo.toml`. Use the path to the **convee** member of the workspace.

```toml
[dependencies]
convee = { path = "../convee-rust/convee" }
```

The core needs Rust 1.88 or newer. Attribute macros are enabled by default. Enable `tokio` or `smol` for an executor adapter, `parallel` for native worker threads, `wasm` for custom component bindings, `wasmtime` for the built-in host, and `serde` for diagnostic reports. See the [crate guide](convee/README.md) for working combinations.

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
