# Convee Rust release notes

Release notes are prepared before publication. An entry is a candidate until the corresponding version is published and tagged.

## 1.0.0

The first Rust SDK pairs `convee` and `convee-macros` at version 1.0.0. Add `convee = "1"` to a Rust application. The SDK re-exports the matching attributes. The core needs Rust 1.88 or newer. The optional Wasmtime component host needs Rust 1.95 or newer.

- Declare callable steps and named pipelines with `#[step]` and `#[pipe]`, or compose closures with `step`, `try_step` and `.then()`.
- Derive a policy for one caller, a complete pipeline or an individual child. Inspect typed domain failures, runtime diagnostics and cleanup errors separately.
- Borrow inputs and share retained outputs. A mutable step protects versions still held by another reader. An editable single argument with no return annotation forwards its value. Write `-> ()` to discard it.
- Run bounded concurrent tasks or dedicated worker threads with one split and a typed join. Choose strict or collected outcomes and opt into persistent resources where useful.
- Use Tokio, Smol or a custom runtime. Supervision depends on a live executor. Native thread cancellation is cooperative.
- Bind separate WebAssembly exports with a hook between calls. Keep prepared code, then choose either fresh instances or persistent guest state.

Explore [40 runnable lessons](https://github.com/fazzatti/convee-rust/tree/v1.0.0/examples), the [Rust and TypeScript guest](https://github.com/fazzatti/convee-rust/tree/v1.0.0/examples/document) and [the 1.0.0 API](https://docs.rs/convee/1.0.0/convee/).
