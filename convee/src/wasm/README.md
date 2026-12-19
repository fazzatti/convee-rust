# WebAssembly steps

Use `wasm` for an engine-neutral adapter or `wasmtime` for the bundled Component Model host. Prepare one module, bind each export separately, and compose the resulting steps in Rust. This keeps hooks, error recovery and history between guest calls.

```rust
#[cfg(feature = "wasmtime")]
{
    use convee::{prelude::*, wasm::component::Component};

    let source = r#"
        (component
            (core module $m
                (func (export "double") (param i32) (result i32)
                    local.get 0 i32.const 2 i32.mul))
            (core instance $i (instantiate $m))
            (func (export "double") (param "x" u32) (result u32)
                (canon lift (core func $i "double"))))
    "#;

    let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
    rt.block_on(async {
        let math = wasm(Component::bytes(source.as_bytes()));
        math.preload().await.unwrap();
        let exports = math.fresh();
        let times_two = exports.unary::<u32, u32>("double");
        let adjusted = times_two.clone().named("subtotal")
            .with_plugin(plugin().on_output(|n: u32| n + 1));
        let pipeline = pipe(adjusted).then(times_two.named("invoice"));
        assert_eq!(pipeline(10).await.unwrap(), 42);
    });
}
```

Both steps call `double`. The IDs `subtotal` and `invoice` give each call its own hooks and history. Renaming a binding leaves its guest lookup and shared module unchanged.

## Choose what to reuse

| Operation | Code | Guest state |
| --- | --- | --- |
| `wasm(bindings)` | Deferred until needed | None |
| `module.preload().await` | Prepare now, share concurrent requests, retry a failed load on the next request | None |
| `wasm(bindings).eager().await` | Prepare before returning the module | None |
| `module.fresh()` | Shared with the module and its clones | New instance for every invocation, released after user finalizers |
| `module.persistent(policy)` | Shared with the module and its clones | One reusable session, serialized during guest access |
| `owner.ready().await` | Prepare if needed | Warm the persistent session |

A compiled `.wasm` file still needs host preparation. Reusing the module avoids repeated preparation. A live instance can retain linear memory, globals and host resources. Use fresh instances for isolation. A persistent owner supports `status`, `close`, optional `reopen_on_use`, optional `idle_timeout`, and terminal `dispose`. Reopening resets guest state.

`max_pending` defaults to 1,024 across the exports of one resource, including hooks and cleanup. A persistent owner permits two extra starts per generation by default. Set `max_restarts(0)` to disable replacement. An initial startup failure disables the generation. After a trap, the next call may spend the remaining replacement attempts to start a healthy session. A failed start or trap never replays work. Declared application errors preserve the current session. Faults retire it before caller recovery. A rollback or disposal failure makes reuse unsafe. A combined `WASM_CLEANUP` fault keeps the triggering fault and the disposal fault in `causes`. Reentry from the same synchronous guest callback is rejected.

## Bind component functions

| Method | Use |
| --- | --- |
| `unary::<I, O>("name")` | One parameter and one output, with the tuple wrapper removed |
| `function::<(A, B), (O,)>("name")` | General tuple parameters and tuple results. Use `()` for an empty list |
| `fallible::<(A, B), O, E>("name")` | Top-level WIT `result<O, E>` lifted into `WasmError::Application(E)` on failure |
| `step("name", callback)` | Custom typed binding, including generated WIT functions using `Guest::parts` |

An empty or whitespace-only export name returns `WASM_CONFIG` on use before guest preparation. Other names and signatures are checked against the loaded component on use. Use generated WIT types for records, variants, flags and other structured values. Each call returns owned data. The host reports `WasmError::Fault` for binding errors, traps, startup or resource failures. The source must be a component when using `Component`. See the repository's document example for conversion from a Rust core module.

## Resource controls and adapters

Load bytes, a local file or a custom source with `Component::bytes`, `file` or `loader`. Use `max_source_bytes` for a size limit. Pin the source with `sha256([u8; 32])` or `sha256_hex(&text)?` for a 64-character lowercase digest. Compute the digest over the exact component bytes supplied to Wasmtime. A Jco manifest describes different core assets. No WASI imports are granted implicitly. `host` creates per-instance state and explicitly links imports. `configure_store` installs limits before instantiation. `on_dispose` releases imported resources.

For fuel limits, provide an `Engine` configured with `Config::consume_fuel(true)` and call `fuel_per_call`. The host replenishes the budget before each call. Size and fuel limits are opt-in. Host imports need separate safeguards. Loading, compilation and guest code are synchronous while polled. Use a dedicated worker to isolate expensive calls from latency-sensitive executor tasks.

A custom engine implements `Bindings::prepare`, `Bindings::instantiate` and `Session`. Clean up partial initialization in the adapter. Implement `begin_call` to reset budgets and `dispose` to release resources. Report only declared, recoverable application failures as `WasmError::Application`.

## Run a complete example

- [Keep a hook between two guest functions](https://github.com/fazzatti/convee-rust/blob/64a76e766e91014df271d1ea0c2b50dcd5fe960c/examples/wasm/between-exports.rs) — Prepare a component once and bind its arithmetic exports to two independent steps.
- [Distinguish compiled code from guest memory](https://github.com/fazzatti/convee-rust/blob/64a76e766e91014df271d1ea0c2b50dcd5fe960c/examples/wasm/instance-lifetime.rs) — Compare fresh and persistent counters and observe the state after a trap and a close.
- [Reject oversized input and bound guest execution](https://github.com/fazzatti/convee-rust/blob/64a76e766e91014df271d1ea0c2b50dcd5fe960c/examples/wasm/component-limits.rs) — Configure source limits and a fuel budget, then exercise success and rejection independently.

See the [commands and expected results](https://github.com/fazzatti/convee-rust/tree/64a76e766e91014df271d1ea0c2b50dcd5fe960c/examples/wasm) or the [complete lesson index](https://github.com/fazzatti/convee-rust/tree/64a76e766e91014df271d1ea0c2b50dcd5fe960c/examples).
