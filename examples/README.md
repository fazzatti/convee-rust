# Learn Convee by running it

Start in this directory, next to [Cargo.toml](Cargo.toml). Each command runs one independent Rust binary. The [document guest](document/README.md) has its own build for Rust and TypeScript. These examples live beside the SDK and use the local source.

```sh
cd examples
cargo run --locked --quiet --bin first-step
```

You should see `7 pages need 4 sheets. Empty job needs 0.` The lesson asserts the result before printing it. The first build may take longer while Cargo fetches dependencies.

## Three ways to start

1. **Learn the call syntax.** After [first-step](steps/README.md#first-step), add [one plugin](plugins/README.md#one-plugin), then [change a named child](pipelines/README.md#named-child). Compare the original and derived results. The unmodified pipeline still produces `2 words`.
2. **Handle a partial failure.** Follow [hook order](plugins/README.md#hook-order), [typed recovery](errors/README.md#typed-recovery) and [collected results](concurrent/README.md#settled-results). Then run the [inventory import](composition/README.md#import-review). Identify which rows reached the join and which policy made that possible.
3. **Choose an execution model.** Start with a [mixed async pipeline](asynchronous/README.md#mixed-pipeline), limit [concurrent lookups](concurrent/README.md#bounded-lookups) and compare [independent worker groups](workers/README.md#independent-groups). The [processing line](composition/README.md#processing-line) combines those ideas with a WebAssembly component. Look for the point where the guest returns 28 and the caller receives 20.

## Pick a route

- [Callable steps](steps/README.md) — Start with a function you could test on its own. Wrap it once, add a failure type, then let borrowed parameters express how a document moves through a process.
- [Plugins and hook order](plugins/README.md) — Keep the body reusable. These examples change behavior for one caller, follow a recovery through every hook, and turn configuration into a reusable Rust type.
- [Building and editing pipelines](pipelines/README.md) — Choose a builder for closures or named declarations for selectors. Each example compares an original call with a derived one so the scope of a change is visible.
- [Failure handling and diagnostics](errors/README.md) — Work backwards from the caller’s decision. Distinguish rejection from recovery, preserve two failures from one invocation, then produce a logging projection.
- [State, history and sharing](context/README.md) — Make a step’s dependencies explicit and choose which values survive its invocation. An application can keep snapshots without forcing every reader to copy a document.
- [Async steps and runtime services](asynchronous/README.md) — One async child changes how the whole chain is called. These examples cover a mixed pipeline, asynchronous policies, supervised cancellation, and a second executor.
- [Bounded concurrent work](concurrent/README.md) — Use futures for independent operations that spend time waiting. A split describes the jobs for this call. A join rebuilds one typed result.
- [Native worker threads](workers/README.md) — Move work to dedicated threads, decide which hooks run there and compare per-call ownership with an explicitly reusable pool.
- [WebAssembly as a step](wasm/README.md) — Compile one small component locally. Observe a hook between exports, compare state lifetimes and handle a trap. No browser or downloaded binary is required.
- [Complete applications](composition/README.md) — Put the pieces together in a process with realistic input and an explicit decision about partial failure. Each application checks its own final result.
- [Rust guest and TypeScript host](document/README.md) — build a WIT component and exercise the same functions in two languages.

## Find a lesson

| Goal | Source | Command from `examples/` |
| --- | --- | --- |
| [Wrap an existing function](steps/README.md#first-step) | [first-step.rs](steps/first-step.rs) | `cargo run --locked --quiet --bin first-step` |
| [Check a tuple and handle a domain error](steps/README.md#typed-input) | [typed-input.rs](steps/typed-input.rs) | `cargo run --locked --quiet --bin typed-input` |
| [Validate, edit and borrow a document](steps/README.md#borrow-edit) | [borrow-edit.rs](steps/borrow-edit.rs) | `cargo run --locked --quiet --bin borrow-edit` |
| [Implement a process definition](steps/README.md#custom-process) | [custom-process.rs](steps/custom-process.rs) | `cargo run --locked --quiet --bin custom-process` |
| [Attach a one-off input policy](plugins/README.md#one-plugin) | [one-plugin.rs](plugins/one-plugin.rs) | `cargo run --locked --quiet --bin one-plugin` |
| [Follow the four hook phases](plugins/README.md#hook-order) | [hook-order.rs](plugins/hook-order.rs) | `cargo run --locked --quiet --bin hook-order` |
| [Compose reusable plugin types](plugins/README.md#configured-plugin) | [configured-plugin.rs](plugins/configured-plugin.rs) | `cargo run --locked --quiet --bin configured-plugin` |
| [Build a pipeline from closures](pipelines/README.md#compose) | [compose.rs](pipelines/compose.rs) | `cargo run --locked --quiet --bin compose` |
| [Customize one child of a named pipeline](pipelines/README.md#named-child) | [named-child.rs](pipelines/named-child.rs) | `cargo run --locked --quiet --bin named-child` |
| [Edit one use of a repeated step](pipelines/README.md#selected-occurrence) | [selected-occurrence.rs](pipelines/selected-occurrence.rs) | `cargo run --locked --quiet --bin selected-occurrence` |
| [Tell input rejection from a body failure](errors/README.md#typed-recovery) | [typed-recovery.rs](errors/typed-recovery.rs) | `cargo run --locked --quiet --bin typed-recovery` |
| [Preserve a primary failure and a cleanup failure](errors/README.md#cleanup-trace) | [cleanup-trace.rs](errors/cleanup-trace.rs) | `cargo run --locked --quiet --bin cleanup-trace` |
| [Identify an error and serialize a report](errors/README.md#catalog-report) | [catalog-report.rs](errors/catalog-report.rs) | `cargo run --locked --quiet --features reports --bin catalog-report` |
| [Supply a capability through a trait](context/README.md#capability) | [capability.rs](context/capability.rs) | `cargo run --locked --quiet --bin capability` |
| [Choose what to remember](context/README.md#capture-history) | [capture-history.rs](context/capture-history.rs) | `cargo run --locked --quiet --bin capture-history` |
| [Separate invocation data from plugin state](context/README.md#scoped-state) | [scoped-state.rs](context/scoped-state.rs) | `cargo run --locked --quiet --bin scoped-state` |
| [Retain a version without copying it twice](context/README.md#shared-snapshot) | [shared-snapshot.rs](context/shared-snapshot.rs) | `cargo run --locked --quiet --bin shared-snapshot` |
| [Add an async step to a synchronous pipeline](asynchronous/README.md#mixed-pipeline) | [mixed-pipeline.rs](asynchronous/mixed-pipeline.rs) | `cargo run --locked --quiet --features async --bin mixed-pipeline` |
| [Recover asynchronously with context](asynchronous/README.md#async-policy) | [async-policy.rs](asynchronous/async-policy.rs) | `cargo run --locked --quiet --features async --bin async-policy` |
| [Cancel work and wait for cleanup](asynchronous/README.md#cancel-and-drain) | [cancel-and-drain.rs](asynchronous/cancel-and-drain.rs) | `cargo run --locked --quiet --features async --bin cancel-and-drain` |
| [Choose a runtime explicitly](asynchronous/README.md#smol-adapter) | [smol-adapter.rs](asynchronous/smol-adapter.rs) | `cargo run --locked --quiet --features alternate --bin smol-adapter` |
| [Instrument a runtime adapter](asynchronous/README.md#custom-runtime) | [custom-runtime.rs](asynchronous/custom-runtime.rs) | `cargo run --locked --quiet --features async --bin custom-runtime` |
| [Overlap I/O and preserve request order](concurrent/README.md#bounded-lookups) | [bounded-lookups.rs](concurrent/bounded-lookups.rs) | `cargo run --locked --quiet --features async --bin bounded-lookups` |
| [Choose whether a join sees failures](concurrent/README.md#settled-results) | [settled-results.rs](concurrent/settled-results.rs) | `cargo run --locked --quiet --features async --bin settled-results` |
| [Share an admission limit between requests](concurrent/README.md#shared-budget) | [shared-budget.rs](concurrent/shared-budget.rs) | `cargo run --locked --quiet --features async --bin shared-budget` |
| [Split one document into differently typed jobs](concurrent/README.md#shared-document) | [shared-document.rs](concurrent/shared-document.rs) | `cargo run --locked --quiet --features async --bin shared-document` |
| [Drain a cancelled batch after its deadline](concurrent/README.md#batch-deadline) | [batch-deadline.rs](concurrent/batch-deadline.rs) | `cargo run --locked --quiet --features async --bin batch-deadline` |
| [Suspend while planning and reducing a batch](concurrent/README.md#async-split-join) | [async-split-join.rs](concurrent/async-split-join.rs) | `cargo run --locked --quiet --features async --bin async-split-join` |
| [Assign different capacities to independent workers](workers/README.md#independent-groups) | [independent-groups.rs](workers/independent-groups.rs) | `cargo run --locked --quiet --features threads --bin independent-groups` |
| [Place plugins on the caller or the worker](workers/README.md#plugin-scopes) | [plugin-scopes.rs](workers/plugin-scopes.rs) | `cargo run --locked --quiet --features threads --bin plugin-scopes` |
| [Reuse a worker and reopen it deliberately](workers/README.md#persistent-owner) | [persistent-owner.rs](workers/persistent-owner.rs) | `cargo run --locked --quiet --features threads --bin persistent-owner` |
| [Send per-job context and collect failures](workers/README.md#worker-context) | [worker-context.rs](workers/worker-context.rs) | `cargo run --locked --quiet --features threads --bin worker-context` |
| [Keep a hook between two guest functions](wasm/README.md#between-exports) | [between-exports.rs](wasm/between-exports.rs) | `cargo run --locked --quiet --features components --bin between-exports` |
| [Distinguish compiled code from guest memory](wasm/README.md#instance-lifetime) | [instance-lifetime.rs](wasm/instance-lifetime.rs) | `cargo run --locked --quiet --features components --bin instance-lifetime` |
| [Reject oversized input and bound guest execution](wasm/README.md#component-limits) | [component-limits.rs](wasm/component-limits.rs) | `cargo run --locked --quiet --features components --bin component-limits` |
| [Implement engine-neutral bindings](wasm/README.md#binding-contract) | [binding-contract.rs](wasm/binding-contract.rs) | `cargo run --locked --quiet --features async,bindings --bin binding-contract` |
| [Build a partial import with an audit trail](composition/README.md#import-review) | [import-review.rs](composition/import-review.rs) | `cargo run --locked --quiet --features async --bin import-review` |
| [Combine async lookups with CPU workers](composition/README.md#dispatch-report) | [dispatch-report.rs](composition/dispatch-report.rs) | `cargo run --locked --quiet --features threads --bin dispatch-report` |
| [Run three execution models in one pipeline](composition/README.md#processing-line) | [processing-line.rs](composition/processing-line.rs) | `cargo run --locked --quiet --features threads,components --bin processing-line` |
| [Retry only an explicitly transient failure](composition/README.md#bounded-retry) | [bounded-retry.rs](composition/bounded-retry.rs) | `cargo run --locked --quiet --features async --bin bounded-retry` |

## Toolchains and features

Use Rust 1.88 or later for the core examples. The Wasmtime lessons need Rust 1.95 or later. The commands select features of this **examples package**. When using Convee in your own application, choose the [corresponding SDK features](../convee/README.md#features).

| Example feature | Dependencies selected for that lesson |
| --- | --- |
| Default | Convee with attribute macros |
| `reports` | Convee `serde` and serde_json |
| `async` | Convee `tokio` and a Tokio runtime |
| `alternate` | Convee `smol` and a caller that polls futures |
| `threads` | Tokio with Convee `parallel` |
| `bindings` | Convee `wasm` for a custom adapter |
| `components` | Tokio with Convee `wasmtime` |

Each source file contains all the application logic. Read the comments before each block, run it, then try the change in its topic guide. None of the Rust binaries requires an account, network service or credentials. After Cargo has cached dependencies you can add `--offline`.

## If a command fails

- **Cargo cannot find the binary.** The lessons have their own workspace. From the repository root, run `cargo run --manifest-path examples/Cargo.toml --locked --quiet --bin first-step`. Inside `examples/`, omit the manifest path.
- **Cargo says a feature is required.** Copy the full command from the table, including `--features`. For instance, `import-review` needs `async`. To try the ordinary step constructor without attribute macros, use `cargo run --locked --no-default-features --bin first-step`.
- **The first build seems slow.** Remove `--quiet` to see progress. Wasmtime compiles a larger dependency tree. Start with `first-step` or `mixed-pipeline` if you want to explore the API before building the component host.
- **An assertion fails after an experiment.** Compare the new result with the guide. Update the assertion only when you understand which hook, input or resource lifetime changed the result.

## Check every lesson

From this directory on Rust 1.95 or later, run `python3 ../verification/examples.py` with Python 3.11 or later. It checks the commands, runs all 40 binaries and compares their output with the guides. The cross-language guest has a [separate setup](document/README.md).
