# Learn Convee by running it

Start in this directory, next to [Cargo.toml](Cargo.toml). Each command runs one independent Rust binary. The [document guest](document/README.md) has its own build for Rust and TypeScript. These examples live beside the SDK and use the local source.

```sh
cd examples
cargo run --locked --quiet --bin first-step
```

You should see `7 pages need 4 sheets. Empty job needs 0.` The lesson asserts the result before printing it. The first build may take longer while Cargo fetches dependencies.

## Pick a route

- [Callable steps](steps/README.md) — Start with a function you could test on its own. Wrap it once, add a failure type, then let borrowed parameters express how a document moves through a process.
- [Plugins and hook order](plugins/README.md) — Keep the body reusable. These examples change behavior for one caller, follow a recovery through every hook, and turn configuration into a reusable Rust type.
- [Building and editing pipelines](pipelines/README.md) — Choose a builder for closures or named declarations for selectors. Each example compares an original call with a derived one so the scope of a change is visible.
- [Failure handling and diagnostics](errors/README.md) — Work backwards from the caller’s decision. Distinguish rejection from recovery, preserve two failures from one invocation, then produce a logging projection.
- [Rust guest and TypeScript host](document/README.md) — build a WIT component and exercise the same functions in two languages.

## Find a lesson

| Goal | Source | Command from `examples/` |
| --- | --- | --- |
| [Wrap an existing function](steps/README.md#first-step) | [first-step.rs](steps/first-step.rs) | `cargo run --locked --quiet --bin first-step` |
| [Check a tuple and handle a domain error](steps/README.md#typed-input) | [typed-input.rs](steps/typed-input.rs) | `cargo run --locked --quiet --bin typed-input` |
| [Validate, edit and borrow a document](steps/README.md#borrow-edit) | [borrow-edit.rs](steps/borrow-edit.rs) | `cargo run --locked --quiet --bin borrow-edit` |
| [Attach a one-off input policy](plugins/README.md#one-plugin) | [one-plugin.rs](plugins/one-plugin.rs) | `cargo run --locked --quiet --bin one-plugin` |
| [Follow the four hook phases](plugins/README.md#hook-order) | [hook-order.rs](plugins/hook-order.rs) | `cargo run --locked --quiet --bin hook-order` |
| [Compose reusable plugin types](plugins/README.md#configured-plugin) | [configured-plugin.rs](plugins/configured-plugin.rs) | `cargo run --locked --quiet --bin configured-plugin` |
| [Build a pipeline from closures](pipelines/README.md#compose) | [compose.rs](pipelines/compose.rs) | `cargo run --locked --quiet --bin compose` |
| [Customize one child of a named pipeline](pipelines/README.md#named-child) | [named-child.rs](pipelines/named-child.rs) | `cargo run --locked --quiet --bin named-child` |
| [Edit one use of a repeated step](pipelines/README.md#selected-occurrence) | [selected-occurrence.rs](pipelines/selected-occurrence.rs) | `cargo run --locked --quiet --bin selected-occurrence` |
| [Tell input rejection from a body failure](errors/README.md#typed-recovery) | [typed-recovery.rs](errors/typed-recovery.rs) | `cargo run --locked --quiet --bin typed-recovery` |
| [Preserve a primary failure and a cleanup failure](errors/README.md#cleanup-trace) | [cleanup-trace.rs](errors/cleanup-trace.rs) | `cargo run --locked --quiet --bin cleanup-trace` |
| [Identify an error and serialize a report](errors/README.md#catalog-report) | [catalog-report.rs](errors/catalog-report.rs) | `cargo run --locked --quiet --features reports --bin catalog-report` |

## Toolchains and features

Use Rust 1.88 or later for the core examples. The Wasmtime lessons need Rust 1.95 or later. The commands select features of this **examples package**. When using Convee in your own application, choose the [corresponding SDK features](../convee/README.md#features).

| Example feature | Dependencies selected for that lesson |
| --- | --- |
| Default | Convee with attribute macros |
| `reports` | Convee `serde` and serde_json |
| `async` | Convee `tokio` and a Tokio runtime |
| `alternate` | Convee `smol` and a caller that polls futures |
| `threads` | Tokio with Convee `parallel` |
| `components` | Tokio with Convee `wasmtime` |

Each source file contains all the application logic. Read the comments before each block, run it, then try the change in its topic guide. None of the Rust binaries requires an account, network service or credentials. After Cargo has cached dependencies you can add `--offline`.

## Check every lesson

From this directory on Rust 1.95 or later, run `python3 ../verification/examples.py` with Python 3.11 or later. It checks the commands, runs all 12 binaries and compares their output with the guides. The cross-language guest has a [separate setup](document/README.md).
