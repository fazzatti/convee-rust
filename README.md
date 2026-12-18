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
    pipe(normalize).then(count)
}

fn main() {
    let headline = analyze.steps().normalize()
        .with_plugin(plugin().on_output(|s: String| format!("title {s}")));

    assert_eq!(analyze("  Rust steps ".into()).unwrap(), 2);
    assert_eq!(headline("  Rust steps ".into()).unwrap(), 3);
}
```

The compiler checks each connection. `headline` is a new pipeline and the original `analyze` remains reusable. A failed step skips downstream work. Every completed invocation runs its registered finalizers, including after recovery.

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

For the precise scope of the tests, cross-language comparisons, coverage gates and formal proofs, see [verification](verification/README.md).

## License

[MIT](LICENSE)
