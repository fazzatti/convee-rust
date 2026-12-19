# Learn Convee by running it

The [SDK overview](../README.md) explains how Convee fits together. Here you can follow a value through a call, see what changes when a plugin runs, and decide where to handle a failure. Each of the 40 programs has its own inputs, assertions and expected terminal output.

[First three programs](#your-first-three-programs) · [Learning paths](#choose-a-learning-path) · [All 40 examples](#find-a-lesson) · [TypeScript comparison](#coming-from-typescript) · [Troubleshooting](#if-a-command-fails)

## Your first three programs

Use Rust 1.88 or newer. Start at the repository root and run `cd examples` once. The [examples workspace](Cargo.toml) uses the local SDK. Cargo downloads dependencies on the first build. The programs need no service credentials.

### 1. Call an ordinary function as a step

Open [first-step.rs](steps/first-step.rs). A duplex printer fits two pages on each sheet. Given seven pages, how many sheets does it need?

```sh
cargo run --locked --quiet --bin first-step
```

```text
7 pages need 4 sheets. Empty job needs 0.
```

The arithmetic lives in `sheets`. The line `let duplex = step(sheets).named("duplex");` gives that function a reusable identity. Compare `sheets(pages)` with `duplex(pages)`. The wrapper returns an `Outcome`. This keeps the same call syntax if a plugin later introduces a possible error. The same definition accepts a second job with zero pages.

**Try it.** In [the first lesson](steps/README.md#first-step), change the job to six pages. Predict the result before changing the assertion. The empty job should still need zero sheets.

### 2. Change the behavior for one caller

In [one-plugin.rs](plugins/one-plugin.rs), both printers receive `" Ada "`. Only the kiosk should remove the extra spaces.

```sh
cargo run --locked --quiet --bin one-plugin
```

```text
Kiosk [Ada] / original [ Ada ]
```

The kiosk derives a definition with `badge.with_plugin(clean)`. The input hook trims the name before the body adds brackets. The original badge printer keeps the spaces. The last assertion checks a third definition with the trim rule removed.

**Try it.** Move trimming to an output hook in [the plugin lesson](plugins/README.md#one-plugin). At that point the first and last characters are brackets. Trimming the outside of the string will leave the inner spaces intact.

### 3. Put a plugin inside a pipeline

Open [named-child.rs](pipelines/named-child.rs). The pipeline cleans a line, counts words and formats a receipt. Predict which hook can change the count and which can only change the receipt.

```sh
cargo run --locked --quiet --bin named-child
```

```text
Plain 2 words / news [3 words]
```

| Stage | Original pipeline | News pipeline |
| --- | --- | --- |
| Input | `" red fox "` | `" red fox "` |
| After `clean` and its hooks | `"red fox"` | `"NEWS red fox"` |
| After `count` | `2` | `3` |
| After `receipt` | `"2 words"` | `"3 words"` |
| After the pipeline output hook, if present | `"2 words"` | `"[3 words]"` |

The selector `.steps().clean()` places the prefix before counting. The outer hook adds brackets after the receipt is ready. This is the same placement decision as in the [SDK usage example](../README.md#usage).

**Try it.** In the [named pipeline lesson](pipelines/README.md#named-child), change `.clean()` to `.receipt()`. Both children return strings, so either can accept the hook. The news result should become `[NEWS 2 words]`. Compare that result with a [pipeline built from closures](pipelines/README.md#compose).

## Choose a learning path

Start with the decision you need to make. Each lesson links to the source file and shows the expected result.

- [Recover from a failure](#which-failures-can-i-recover-from)
- [Pass state and keep history](#where-should-i-keep-application-state)
- [Collect partial results](#how-do-i-process-a-batch-with-bad-rows)
- [Choose between async tasks and workers](#do-i-need-async-tasks-or-workers)
- [Reuse workers or guest instances](#what-survives-the-next-invocation)

### Which failures can I recover from?

1. Trace [two plugins in order](plugins/README.md#hook-order). Parsing `??` fails, recovery supplies `20` and calibration produces `22`. Both cleanup handlers run.
2. Compare [invalid input and a failed reservation](errors/README.md#typed-recovery). A waitlist can handle a full venue. A request for zero seats still fails at the input hook.
3. Inspect [a failed write and a failed cleanup](errors/README.md#cleanup-trace). Find the original reason and the lease error separately before deciding whether the operation is safe to retry.
4. Apply the distinction to [one bounded retry](composition/README.md#bounded-retry). The retry calls the original read, which keeps the retry policy from invoking itself.

### Where should I keep application state?

1. Run [one postage rule with two services](context/README.md#capability). The step requires a trait. A delivery and a pickup supply different implementations.
2. Compare [a retained run and a private fork](context/README.md#capture-history). The final string and the intermediate count have different types. Find the count using `output_of`.
3. Check [a shared snapshot](context/README.md#shared-snapshot). The original stays `DRAFT` after the edit. Look for `Arc::ptr_eq` to see which values actually share storage.

### How do I process a batch with bad rows?

Start with [a pipeline that awaits one lookup](asynchronous/README.md#mixed-pipeline). Then run [four lookups through two slots](concurrent/README.md#bounded-lookups). The second lookup releases the first, but join still returns results in request order. Compare [strict and collected results](concurrent/README.md#settled-results) before running the [inventory import](composition/README.md#import-review).

```sh
cargo run --locked --quiet --features async --bin import-review
```

```text
Receipt / 18 units. Repair lines [2, 3].
```

Follow the four lines in [import-review.rs](composition/import-review.rs). The row plugin trims whitespace. The parser accepts `7` and `11`, rejects `?` as malformed and rejects `0` as an empty shipment. With `.collect()`, join receives all four outcomes. It adds the two valid quantities and converts the failed positions into line numbers. The formatter produces the text and the outer plugin adds `Receipt /` once. Check the assertions against both the typed review and the formatted string.

### Do I need async tasks or workers?

Use [bounded futures](concurrent/README.md#bounded-lookups) for independent waits. Compare [native worker groups](workers/README.md#independent-groups) when the bodies need CPU time. Three images create three count jobs and three label jobs. Two count slots and one label slot limit active work. A group can move on without waiting for its partner in the same row.

- Follow [the three plugin scopes](workers/README.md#plugin-scopes) to see which hooks run on the caller and which run inside a worker.
- Inspect [a shared capacity limit](concurrent/README.md#shared-budget) to see why an operation still occupies a slot during cleanup.
- Run [an async lookup followed by workers](composition/README.md#dispatch-report). A missing ID stops dispatch. A valid request preserves the caller’s document order.

### What survives the next invocation?

Compare the counters in [a persistent worker](workers/README.md#persistent-owner) and [a WebAssembly guest](wasm/README.md#instance-lifetime). A reused instance remembers its counter. A fresh instance starts over, even when it shares prepared code. Closing releases the current resources. Reopening requires an explicit policy. Disposal is permanent.

For a complete application, trace [the processing line](composition/README.md#processing-line) with Rust 1.95 or newer.

```sh
cargo run --locked --quiet --features threads,components --bin processing-line
```

```text
First 12. Second capped at 20. Guest returned 28.
```

For the second sample, `8 + 7` gives `15`. A worker subtracts one, the guest doubles `14` to `28`, and the pipeline caps its output at `20`. History still exposes the guest result. See [processing-line.rs](composition/processing-line.rs) for the exact order of calls and shutdown.

The [Rust and TypeScript guest](document/README.md) is a separate project. Use it to build a real WIT component and compare a hook between two exports with a single call to a guest pipeline.

## Find a lesson

Choose a topic for the full walkthrough. Expand a topic below to copy a command or open a source file directly. Run the commands from `examples/`.

<details>
<summary>Callable steps (4)</summary>

[Open the callable steps guide](steps/README.md)

| Goal | Source | Command from `examples/` |
| --- | --- | --- |
| [Wrap an existing function](steps/README.md#first-step) | [first-step.rs](steps/first-step.rs) | `cargo run --locked --quiet --bin first-step` |
| [Check a tuple and handle a domain error](steps/README.md#typed-input) | [typed-input.rs](steps/typed-input.rs) | `cargo run --locked --quiet --bin typed-input` |
| [Validate, edit and borrow a document](steps/README.md#borrow-edit) | [borrow-edit.rs](steps/borrow-edit.rs) | `cargo run --locked --quiet --bin borrow-edit` |
| [Implement a process definition](steps/README.md#custom-process) | [custom-process.rs](steps/custom-process.rs) | `cargo run --locked --quiet --bin custom-process` |

</details>

<details>
<summary>Plugins and hook order (3)</summary>

[Open the plugins and hook order guide](plugins/README.md)

| Goal | Source | Command from `examples/` |
| --- | --- | --- |
| [Attach a one-off input policy](plugins/README.md#one-plugin) | [one-plugin.rs](plugins/one-plugin.rs) | `cargo run --locked --quiet --bin one-plugin` |
| [Follow the four hook phases](plugins/README.md#hook-order) | [hook-order.rs](plugins/hook-order.rs) | `cargo run --locked --quiet --bin hook-order` |
| [Compose reusable plugin types](plugins/README.md#configured-plugin) | [configured-plugin.rs](plugins/configured-plugin.rs) | `cargo run --locked --quiet --bin configured-plugin` |

</details>

<details>
<summary>Pipeline composition and selectors (3)</summary>

[Open the pipeline composition and selectors guide](pipelines/README.md)

| Goal | Source | Command from `examples/` |
| --- | --- | --- |
| [Build a pipeline from closures](pipelines/README.md#compose) | [compose.rs](pipelines/compose.rs) | `cargo run --locked --quiet --bin compose` |
| [Customize one child of a named pipeline](pipelines/README.md#named-child) | [named-child.rs](pipelines/named-child.rs) | `cargo run --locked --quiet --bin named-child` |
| [Edit one use of a repeated step](pipelines/README.md#selected-occurrence) | [selected-occurrence.rs](pipelines/selected-occurrence.rs) | `cargo run --locked --quiet --bin selected-occurrence` |

</details>

<details>
<summary>Typed errors and diagnostics (3)</summary>

[Open the typed errors and diagnostics guide](errors/README.md)

| Goal | Source | Command from `examples/` |
| --- | --- | --- |
| [Tell input rejection from a body failure](errors/README.md#typed-recovery) | [typed-recovery.rs](errors/typed-recovery.rs) | `cargo run --locked --quiet --bin typed-recovery` |
| [Preserve a primary failure and a cleanup failure](errors/README.md#cleanup-trace) | [cleanup-trace.rs](errors/cleanup-trace.rs) | `cargo run --locked --quiet --bin cleanup-trace` |
| [Identify an error and serialize a report](errors/README.md#catalog-report) | [catalog-report.rs](errors/catalog-report.rs) | `cargo run --locked --quiet --features reports --bin catalog-report` |

</details>

<details>
<summary>Context, history and sharing (4)</summary>

[Open the context, history and sharing guide](context/README.md)

| Goal | Source | Command from `examples/` |
| --- | --- | --- |
| [Supply a capability through a trait](context/README.md#capability) | [capability.rs](context/capability.rs) | `cargo run --locked --quiet --bin capability` |
| [Choose what to remember](context/README.md#capture-history) | [capture-history.rs](context/capture-history.rs) | `cargo run --locked --quiet --bin capture-history` |
| [Separate invocation data from plugin state](context/README.md#scoped-state) | [scoped-state.rs](context/scoped-state.rs) | `cargo run --locked --quiet --bin scoped-state` |
| [Retain a version without copying it twice](context/README.md#shared-snapshot) | [shared-snapshot.rs](context/shared-snapshot.rs) | `cargo run --locked --quiet --bin shared-snapshot` |

</details>

<details>
<summary>Async steps and runtime adapters (5)</summary>

[Open the async steps and runtime adapters guide](asynchronous/README.md)

| Goal | Source | Command from `examples/` |
| --- | --- | --- |
| [Add an async step to a synchronous pipeline](asynchronous/README.md#mixed-pipeline) | [mixed-pipeline.rs](asynchronous/mixed-pipeline.rs) | `cargo run --locked --quiet --features async --bin mixed-pipeline` |
| [Recover asynchronously with context](asynchronous/README.md#async-policy) | [async-policy.rs](asynchronous/async-policy.rs) | `cargo run --locked --quiet --features async --bin async-policy` |
| [Cancel work and wait for cleanup](asynchronous/README.md#cancel-and-drain) | [cancel-and-drain.rs](asynchronous/cancel-and-drain.rs) | `cargo run --locked --quiet --features async --bin cancel-and-drain` |
| [Choose a runtime explicitly](asynchronous/README.md#smol-adapter) | [smol-adapter.rs](asynchronous/smol-adapter.rs) | `cargo run --locked --quiet --features alternate --bin smol-adapter` |
| [Instrument a runtime adapter](asynchronous/README.md#custom-runtime) | [custom-runtime.rs](asynchronous/custom-runtime.rs) | `cargo run --locked --quiet --features async --bin custom-runtime` |

</details>

<details>
<summary>Bounded concurrency (6)</summary>

[Open the bounded concurrency guide](concurrent/README.md)

| Goal | Source | Command from `examples/` |
| --- | --- | --- |
| [Overlap I/O and preserve request order](concurrent/README.md#bounded-lookups) | [bounded-lookups.rs](concurrent/bounded-lookups.rs) | `cargo run --locked --quiet --features async --bin bounded-lookups` |
| [Choose whether a join sees failures](concurrent/README.md#settled-results) | [settled-results.rs](concurrent/settled-results.rs) | `cargo run --locked --quiet --features async --bin settled-results` |
| [Share an admission limit between requests](concurrent/README.md#shared-budget) | [shared-budget.rs](concurrent/shared-budget.rs) | `cargo run --locked --quiet --features async --bin shared-budget` |
| [Split one document into differently typed jobs](concurrent/README.md#shared-document) | [shared-document.rs](concurrent/shared-document.rs) | `cargo run --locked --quiet --features async --bin shared-document` |
| [Drain a cancelled batch after its deadline](concurrent/README.md#batch-deadline) | [batch-deadline.rs](concurrent/batch-deadline.rs) | `cargo run --locked --quiet --features async --bin batch-deadline` |
| [Suspend while planning and reducing a batch](concurrent/README.md#async-split-join) | [async-split-join.rs](concurrent/async-split-join.rs) | `cargo run --locked --quiet --features async --bin async-split-join` |

</details>

<details>
<summary>Native workers (4)</summary>

[Open the native workers guide](workers/README.md)

| Goal | Source | Command from `examples/` |
| --- | --- | --- |
| [Assign different capacities to independent workers](workers/README.md#independent-groups) | [independent-groups.rs](workers/independent-groups.rs) | `cargo run --locked --quiet --features threads --bin independent-groups` |
| [Place plugins on the caller or the worker](workers/README.md#plugin-scopes) | [plugin-scopes.rs](workers/plugin-scopes.rs) | `cargo run --locked --quiet --features threads --bin plugin-scopes` |
| [Reuse a worker and reopen it deliberately](workers/README.md#persistent-owner) | [persistent-owner.rs](workers/persistent-owner.rs) | `cargo run --locked --quiet --features threads --bin persistent-owner` |
| [Send per-job context and collect failures](workers/README.md#worker-context) | [worker-context.rs](workers/worker-context.rs) | `cargo run --locked --quiet --features threads --bin worker-context` |

</details>

<details>
<summary>WebAssembly and bindings (4)</summary>

[Open the WebAssembly and bindings guide](wasm/README.md)

| Goal | Source | Command from `examples/` |
| --- | --- | --- |
| [Keep a hook between two guest functions](wasm/README.md#between-exports) | [between-exports.rs](wasm/between-exports.rs) | `cargo run --locked --quiet --features components --bin between-exports` |
| [Distinguish compiled code from guest memory](wasm/README.md#instance-lifetime) | [instance-lifetime.rs](wasm/instance-lifetime.rs) | `cargo run --locked --quiet --features components --bin instance-lifetime` |
| [Reject oversized input and bound guest execution](wasm/README.md#component-limits) | [component-limits.rs](wasm/component-limits.rs) | `cargo run --locked --quiet --features components --bin component-limits` |
| [Implement engine-neutral bindings](wasm/README.md#binding-contract) | [binding-contract.rs](wasm/binding-contract.rs) | `cargo run --locked --quiet --features async,bindings --bin binding-contract` |

</details>

<details>
<summary>Complete applications (4)</summary>

[Open the complete applications guide](composition/README.md)

| Goal | Source | Command from `examples/` |
| --- | --- | --- |
| [Build a partial import with an audit trail](composition/README.md#import-review) | [import-review.rs](composition/import-review.rs) | `cargo run --locked --quiet --features async --bin import-review` |
| [Combine async lookups with CPU workers](composition/README.md#dispatch-report) | [dispatch-report.rs](composition/dispatch-report.rs) | `cargo run --locked --quiet --features threads --bin dispatch-report` |
| [Run three execution models in one pipeline](composition/README.md#processing-line) | [processing-line.rs](composition/processing-line.rs) | `cargo run --locked --quiet --features threads,components --bin processing-line` |
| [Retry only an explicitly transient failure](composition/README.md#bounded-retry) | [bounded-retry.rs](composition/bounded-retry.rs) | `cargo run --locked --quiet --features async --bin bounded-retry` |

</details>

## Coming from TypeScript

The [TypeScript SDK](https://github.com/fazzatti/convee) and Rust share a process lifecycle. The Rust compiler checks the types at the call site and at every stage boundary.

| In TypeScript | In Rust | Rust source |
| --- | --- | --- |
| Call a step with several arguments | Pass one tuple, such as `area((640, 480))?`. Await only async calls. | [Tuple inputs](steps/typed-input.rs) |
| Attach a plugin with `use` | Keep the value returned by `unit.with_plugin(policy)`. | [Local policies](plugins/one-plugin.rs) |
| Supply plugins and context for one call | Use `unit.with_plugin(policy).run_with(&ctx, input)`. | [Async recovery](asynchronous/async-policy.rs) |
| Modify a step inside a pipeline | Use a named selector such as `describe.steps().clean()`. | [Child selectors](pipelines/named-child.rs) |
| Remove a plugin by ID | Use `without_plugin(id)` for type-preserving edits or keep the original definition. | [Repeated children](pipelines/selected-occurrence.rs) |
| Share an async concurrency limit | Use `.capacity_scope(CapacityScope::Shared)`. | [Shared budgets](concurrent/shared-budget.rs) |
| Configure a worker module and count | Pass a typed operation to `worker(unit).count(3)` inside `parallel`. | [Thread groups](workers/independent-groups.rs) |
| Persist a pool across calls | Keep the owner returned by `.persistent(policy)`. Await `close` or `dispose`. | [Worker lifetime](workers/persistent-owner.rs) |
| Use generated WIT bindings | Bind exports on `wasm(component).fresh()` or a persistent owner. | [Host hooks](wasm/between-exports.rs) |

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

Once Cargo has cached the dependencies for a lesson, add `--offline` to run it without network access.

## If a command fails

- **Cargo cannot find the binary.** The lessons have their own workspace. From the repository root, run `cargo run --manifest-path examples/Cargo.toml --locked --quiet --bin first-step`. Inside `examples/`, omit the manifest path.
- **Cargo says a feature is required.** Copy the full command from the [lesson index](#find-a-lesson), including `--features`. For instance, `import-review` needs `async`. To try the ordinary step constructor without attribute macros, use `cargo run --locked --no-default-features --bin first-step`.
- **The first build seems slow.** Remove `--quiet` to see progress. Wasmtime compiles a larger dependency tree. Start with `first-step` or `mixed-pipeline` if you want to explore the API before building the component host.
- **An assertion fails after an experiment.** Compare the new result with the guide. Update the assertion only when you understand which hook, input or resource lifetime changed the result.

## Check every lesson

From this directory on Rust 1.95 or later, run `python3 ../verification/examples.py` with Python 3.11 or later. It checks the commands, runs all 40 binaries and compares their output with the guides. The cross-language guest has a [separate setup](document/README.md).
