# Export Rust processes to a WIT guest

Pick individual synchronous steps or whole pipelines for the component interface. Describe their owned values in WIT, generate the guest trait with `wit-bindgen`, then use `export_steps!` inside the trait implementation. A TypeScript or Rust host can bind each function independently.

```wit
world numbers {
    export double: func(x: u32) -> u32;
    export divide: func(n: u32, d: u32) -> result<u32, string>;
}
```

The following example uses a local trait with the same signatures so the guest mapping can also run in native tests.

```rust
use convee::prelude::*;

trait Guest {
    fn double(x: u32) -> u32;
    fn divide(n: u32, d: u32) -> Result<u32, String>;
}
struct Numbers;
impl Guest for Numbers {
    export_steps! {
        fn double(x: u32) -> u32 = step(|x: u32| x.saturating_mul(2));
        try fn divide(n: u32, d: u32) -> Result<u32, String> =
            try_step(|(n, d): (u32, u32)| n.checked_div(d).ok_or_else(|| "zero".to_owned()));
    }
}
assert_eq!(Numbers::double(7), 14);
assert_eq!(Numbers::divide(7, 0), Err("zero".to_owned()));
```

`fn` requires a successful output. `try fn` maps an actual domain error into the error arm of the WIT result. Multiple arguments are assembled into one tuple. A framework failure or failed cleanup traps at an aborting WASM boundary so the host can retire the unsafe session. Use a handwritten guest method for a different error policy.

Build a `cdylib` for `wasm32-unknown-unknown` with the WIT metadata embedded, create a component, and generate host bindings. The repository example exercises the same guest through native Rust, Wasmtime and TypeScript. Keep the host's plugin boundaries where you need to inspect or modify intermediate data.

See the [Rust source, WIT file, build commands and TypeScript host](https://github.com/fazzatti/convee-rust/tree/64a76e766e91014df271d1ea0c2b50dcd5fe960c/examples/document) to build the complete guest and test its lifecycle.

## Run a complete example

- [Keep a hook between two guest functions](https://github.com/fazzatti/convee-rust/blob/64a76e766e91014df271d1ea0c2b50dcd5fe960c/examples/wasm/between-exports.rs) — Prepare a component once and bind its arithmetic exports to two independent steps.
- [Implement engine-neutral bindings](https://github.com/fazzatti/convee-rust/blob/64a76e766e91014df271d1ea0c2b50dcd5fe960c/examples/wasm/binding-contract.rs) — Exercise the adapter contract with an in-memory session that distinguishes a declared error from a retired session.

See the [commands and expected results](https://github.com/fazzatti/convee-rust/tree/64a76e766e91014df271d1ea0c2b50dcd5fe960c/examples/wasm) or the [complete lesson index](https://github.com/fazzatti/convee-rust/tree/64a76e766e91014df271d1ea0c2b50dcd5fe960c/examples).
