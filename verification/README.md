# Verification

The [workflow](../.github/workflows/ci.yml) tests the workspace, the packaged crates and real hosts. It runs the original [TypeScript suite at a fixed revision](https://github.com/fazzatti/convee/tree/8309494b229c7e74bc932cfe20e8bf6e3bc59e59) alongside Rust. The tables below describe what a passing run establishes.

## SDK parity

Start with the `sdk-parity` workflow artifact. Its `target/parity/overview.md` links every public name to the original source and the corresponding Rust implementation or host boundary. `report.json` contains the counts and `reference.json` contains the declarations read by the TypeScript parser. The [audit](parity/surface.py) accounts for all 282 files in TypeScript 2.4.1. A missing, extra or duplicate entry fails the check.

| Review question | Inventory |
| --- | --- |
| What can a consumer import? | [Six entry points](parity/surface.tsv), 34 values, 276 type exports and a worker bootstrap |
| What happens to a method, field or capability? | [411 directly declared member names](parity/members.tsv) and [57 capabilities](parity/capabilities.tsv) with implementation anchors, semantics and test evidence |
| What happens to a failure? | [36 error codes](parity/errors.tsv) mapped to runtime errors, compiler diagnostics or JavaScript transport checks |
| How does each implementation map? | [77 production modules](parity/modules.tsv), [tooling and fixtures](parity/tools.tsv) and [support files](parity/support.tsv) |
| Which jobs enforce the contract? | [33 tasks, 14 workflow jobs and three coverage policies](parity/checks.tsv) |
| What is the WASM boundary? | [56 ABI groups](parity/abi.tsv) covering 59 WIT exports. Rust checks 54 groups. The original host checks invalid JavaScript inputs and coercions. |

The [parser](parity/surface.ts) follows re-exports with the reference SDK's own resolver. Direct members count a name once within a declaration, including alternatives of a union. They exclude inherited members and private implementation details. An overload can have several signatures under one name. The type tests and execution checks cover behavior separately.

For example, Rust rejects an invalid named child selection at compile time. A panic reaches the runtime failure channel. Native worker threads exchange typed values. Vite rewriting, worker module URLs and structured cloning stay in the JavaScript tests. The [negative controls](parity/surface_unit_test.py) exercise missing entries, stale links, changed declarations, wrong diagnostics and misclassified host behavior.

Both CI package checks run without publishing. The Rust workflow enforces complete instrumented coverage, including changed code, and retains local reports. Codecov uploads and PR comments are disabled.

## Publish on merge

Merge a pull request into `main` to introduce the workspace or increase its version. Keep both crates on the workspace version, pin `convee-macros` to that exact version in `convee/Cargo.toml` and put the matching release notes first in `CHANGELOG.md`. The [release workflow](../.github/workflows/release.yml) derives the tag from the manifest. Leave tag creation to the workflow.

Every push to `main` runs the full CI suite. The release job requires a merged pull request whose merge commit matches the new tip. Direct pushes and merges that keep the same version skip publication.

1. **First release.** Set `CARGO_REGISTRY_TOKEN` in the GitHub `release` environment, restricted to `main`. The token needs permission to publish new crates. Cargo creates `convee-macros` first and then `convee`.
2. **After the first release.** Configure Trusted Publishing for each crate using `fazzatti/convee-rust`, workflow `release.yml` and environment `release`. Revoke the initial token and delete the secret. Updates use GitHub OIDC.
3. **Verification and recovery.** The workflow checks the published archives, installs a public consumer and checks both docs.rs builds before creating the GitHub release and tag. Keep `main` at the release commit until this finishes. If a step fails, fix the external issue and rerun the failed jobs at that commit. A partial upload resumes only when the published files and revision match.

## Run a release rehearsal

The [lessons check](examples.py) pairs each executable with its source, topic guide and index entry. It builds each program with the flags readers see and runs it offline after that build. Cargo shows build progress on stderr while the check compares the program’s stdout with the expected output in the guide. The compiler matrix checks the 36 portable lessons with Rust 1.88 and all 40 with Rust 1.95, including the four that use Wasmtime. The [cross-language guest](../examples/document/README.md) has a separate build.

To test installation from a checkout, run these commands in order from the repository root with Python 3.11 or newer and a current stable Rust toolchain.

```sh
python3 -B verification/consumer.py
python3 -B verification/registry_consumer.py
cargo publish --workspace --locked --registry crates-io --dry-run
```

The first command packages the workspace and checks an independent application against its files. The second checks the recorded commit and compares every author-written file in both archives with the checkout. It rejects missing, duplicate and unexpected entries. This is the same check used before resuming a partial release. It then serves Cargo’s archives on a temporary loopback registry. A new application installs them by version with no path overrides. It runs both README programs and checks that a renamed dependency works when the consumer supplies the canonical name. Third-party dependencies still come from crates.io. The final command asks Cargo to verify the intended uploads and stop before sending them.

The rehearsal checks local packages. The [release workflow](../.github/workflows/release.yml) checks public installation and docs.rs after publication.

## Test parity

[Cases](parity/cases.tsv) records the file, line, title and multiplicity of each declaration in 68 TypeScript test files. [Routes](parity/routes.tsv) links those declarations to Rust tests and tools. A parameterized test can exercise many inputs. The counts below refer to the 1,032 individual BDD cases registered by 495 declarations.

| Cases | Route | Example |
| ---: | --- | --- |
| 415 | Native | Check that an output failure skips downstream work and preserves cleanup |
| 586 | Adapted | Exercise native worker slots and typed replies for a JavaScript worker transport contract |
| 31 | Reference only | Check Vite source rewriting, JavaScript object behavior or Deno-specific tools in the original suite |

[Replay](parity/reference.py) requires every original case to pass with the expected multiplicity, including the resource, architecture and tooling suites. It also runs type checking, external consumers, depth, stress and documentation examples. [Evidence](parity/evidence.py) requires each linked Rust test to pass exactly once in its suite. The classification is a reviewed mapping. A link alone cannot prove two implementations equivalent. The [cross-language checks](#cross-language-checks) also compare actual executions.

The remaining declarations cover seven type-only entry points, 147 expected TypeScript errors and 118 exact WIT signatures. The [compiler checks](parity/compiler.py) first compile a valid baseline, then require the expected Rust diagnostic on each [paired expression](parity/reject.tsv) and [41 Rust-specific cases](parity/rust-reject.tsv). The WIT assertions cover both ownership modes for every export.

## Run the SDK tests

From the repository root, use a stable Rust version compatible with Wasmtime for the full suite.

```sh
cargo fmt --all -- --check
set -o pipefail
mkdir -p target
cargo test --locked --workspace --all-features --color never | tee target/sdk.log
python3 -B verification/parity/evidence.py sdk target/sdk.log
cargo test --locked --workspace --no-default-features
cargo test --locked --workspace
cargo test --locked --workspace --no-default-features --features parallel,smol,wasm,serde
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc --locked --workspace --all-features --no-deps
python3 -B verification/architecture_unit_test.py
python3 -B verification/architecture.py
python3 -B verification/consumer.py
python3 -B verification/registry_consumer.py
python3 -B verification/examples.py
python3 -B verification/release_unit_test.py
cargo publish --workspace --locked --registry crates-io --dry-run
python3 -B verification/runtime_mutations_unit_test.py
python3 -B verification/runtime_mutations.py
python3 -B verification/parity/faults.py rust
```

The [architecture check](architecture.py) compares the [public exports](parity/exports.tsv), the prelude, cross-module imports and the dependency graph of the core and each isolated feature. The scheduler owns a control interface, so it can run without linking a worker or WASM host. The syntax check reads crate paths before macro expansion. Rustc checks the expanded code. The [consumer checks](consumer.py) package both crates without publishing, verify the archive contents and metadata and run two README examples and a [mixed pipeline](package_integration.rs) in an independent application. The pipeline combines macros, async fan-out, a native pool and a Wasmtime export. Rust sources include private `cfg(test)` modules, which stay out of consumer builds. Proofs, integration tests and benchmarks are excluded from the archives. Sixteen additional consumer graphs exercise flat and nested pipelines through depth 100 with sync and async steps. Negative examples must fail for their expected compiler code or precise macro diagnostic. The checks include state capabilities, incompatible steps, type-changing recovery, invalid child edits, hook signatures, non-thread-safe payloads, and split and join types. Run after the full build to populate Cargo's offline cache. The stable matrix exercises all features including native threads and Wasmtime on Linux, macOS and Windows. The Linux Rust 1.88 minimum toolchain check exercises each portable feature and omits Wasmtime.

The [runtime mutation test](runtime_mutations.py) first runs each selected test against a working baseline. It then activates one of [158 faults](runtime-mutants.tsv) at a time in a separate process. Only a failure of the intended test counts. A timeout, build error, process abort or unrelated failure fails the check. CI separately requires detection of all 80 original TypeScript runtime mutations.

The [fault map](parity/faults.tsv) links the 47 named faults and 33 inverted conditions to their evidence. Of these, 52 have corresponding Rust mutations, 11 become compiler checks, 12 use behavioral tests and five are JavaScript-specific. Related faults can exercise one Rust mechanism. [Validation](parity/faults.py) compares each result's ID, file, origin or targeted test and outcome with its inventory. For example, resetting the entire group's active count when one job finishes must fail the [capacity test](../convee/src/batch/scheduler/unit_tests.rs) even if the other groups are idle.

## Measure coverage

The two workspace members are the coverage scope. The normal Cargo test targets exercise the SDK and procedural macros. Cargo's integration test crates, external dependencies, proof harnesses and separate example workspaces are outside the production denominator. Rustdoc examples, package consumers and the native component suite have independent checks.

```sh
rustup component add llvm-tools-preview
cargo install --locked --version 0.9.4 cargo-llvm-cov
cargo llvm-cov --workspace --all-features --no-report
cargo llvm-cov report --show-missing-lines --fail-under-regions 100 --fail-under-lines 100 --fail-uncovered-lines 0 --fail-uncovered-functions 0
cargo llvm-cov report --json --summary-only --output-path target/stable-report.json
python3 verification/inventory.py target/stable-report.json
```

The separate branch gate uses the toolchain below. Run it in a clean checkout or clear prior coverage profiles first.

```sh
rustup toolchain install nightly-2026-08-21 --profile minimal --component llvm-tools-preview
export RUSTUP_TOOLCHAIN=nightly-2026-08-21
cargo llvm-cov --workspace --all-features --branch --no-report
cargo llvm-cov report --branch --fail-under-regions 100 --fail-under-lines 100 --fail-uncovered-functions 0
cargo llvm-cov report --branch --json --output-path target/branches.json
python3 verification/branches.py target/branches.json
python3 verification/inventory.py target/branches.json
cargo llvm-cov report --branch --lcov --output-path target/branches.lcov
cargo test --locked --manifest-path verification/quality/Cargo.toml
python3 -B verification/quality_unit_test.py
python3 -B verification/quality.py target/branches.json target/branches.lcov target/quality.json
python3 -B verification/patch_coverage_unit_test.py
python3 -B verification/patch_coverage.py target/branches.lcov target/patch-coverage.json
unset RUSTUP_TOOLCHAIN
```

Both reports pass a [source inventory check](inventory.py). Each production file must have function, line and region counters. Their sums must match the workspace totals. Unit tests live in separate files so running a test cannot inflate the production counts. The `convee` root only declares and re-exports modules and types. Adding definitions there requires reviewing the inventory.

The [branch gate](branches.py) requires a nonempty branch count and every reported outcome covered. LLVM coverage measures compiler-instrumented locations. It cannot establish correctness for every input, execution path or thread schedule.

The [patch check](patch_coverage.py) compares the tested commit with the merge base of the target branch. On pushes to the default branch it uses the previous commit from the event. Locally it uses `origin/main` unless you set `PATCH_BASE`. Run it with the relevant history available and clean production sources. Every changed line with an LLVM counter must have a hit. The report lists source lines outside instrumentation separately. A change with no measured lines is marked inapplicable. The `complexity-and-branch-coverage` artifact includes `patch-coverage.json`.

## Complexity and CRAP

The [quality check](quality.py) requires 100% instrumented line, function, region and branch coverage. It rejects functions or closures with complexity above 20, even at full coverage. Both SDKs report a Change Risk Anti-Patterns (CRAP) score using executed lines as a proxy. For complexity `C` and the fraction `L` of instrumented lines executed in the source span, the score is `C + C² × (1 − L)³`. A fully covered function scores its complexity. A function of complexity 4 at half coverage scores 6.

The [Rust parser](quality/src/main.rs) scores functions, implemented methods and closures separately before macro expansion. It counts Rust decisions such as `?`, short-circuit operators, guards and extra match arms. Nested spans can share instrumented lines. The source count therefore differs from LLVM's function count. The check compares LCOV coordinates and hits against LLVM segments and rejects missing measurements. Use the score to choose code to review. A score alone says little about thread interleavings or untested paths.

The [cross-check](quality_reference.py) recomputes every entry in the original quality report. It also runs both tools over 261 paired functions, including partial hit rates from 0% through 100% and complexities on each side of the budget. It checks the scores and the reason each tool fails. These synthetic measurements live in temporary directories outside the production reports.

CI saves `target/quality.json` and the branch LCOV in `complexity-and-branch-coverage`, the stable HTML and LCOV in `stable-coverage`, and the original Deno quality report in `typescript-quality`.

## Benchmarks

With the reference checkout from [Cross-language checks](#cross-language-checks), run the [Rust harness](../convee/benches/runtime.rs) and its TypeScript counterpart from the repository root.

```sh
cargo bench --locked -p convee --bench runtime
(cd examples/document/reference && deno task bench)
cp examples/document/reference/.artifacts/bench.json target/typescript-bench.json
python3 -B verification/benchmarks.py
```

The [comparison](benchmarks.py) requires valid timings for the same 16 workload names. The `benchmark-trends` artifact contains both raw samples and `trends.json`. Compare Rust medians or Deno means over time on comparable machines. The sampling procedures differ, so their ratio cannot establish a speedup.

For a same-machine Rust comparison, run `python3 -B verification/profile.py /path/to/baseline` with a trusted, clean checkout. CI uses [the SDK before automatic sharing](https://github.com/fazzatti/convee-rust/commit/18d581c76eb70d608af5fb04a85eb1f19d167b33). The [consumer](profile/src/main.rs) compiles against each tree with the same lockfile. Three rounds in ABBA order give six adjacent pairs with both starting orders. Times use the median of six process medians per revision, with nine samples per process. The report counts pairs where the candidate took less time, and retains each paired change in the JSON. Each operation is warmed up and its result checked. Separate builds use [stats_alloc](https://docs.rs/stats_alloc/0.1.10/stats_alloc/) over 64 iterations. Bytes describe heap allocation traffic, including positive resizes. They do not measure peak memory or retained memory. The 64 KiB cases reuse a caller-owned vector through a single step or three repeated uses of one step. A matching `Arc<[u8]>` case measures sharing immutable bytes with full history. The **isolated** rows run in separate processes to limit allocator effects from earlier cases. These include the three-step vector case at 16, 64 and 256 KiB, plus 64 KiB readers, editors, fallible validators, error-only recovery with cleanup and nested readers under each capture policy. The reader and editor rows include one source copy on both revisions.

**Adoption** rows measure explicit API changes. The return case requests an `Arc` with output history. The baseline wraps the returned value and the candidate calls `run_shared_with`. The eight-reader cases replace seven extra vector clones with `split_shared` and `job_shared`. **Manual Arc** rows use the same hand-written sharing on both revisions for comparison. Each fan-out starts with the same 64 KiB source copy and disables history. Async readers run on one thread without supervision. Native readers use two warmed workers with default supervision.

The batch runs ready futures on one thread with supervision disabled. A separate worker case warms two native threads before dispatching eight jobs with default supervision. The binding case measures the SDK adapter with an in-process stand-in and excludes engine work. Inspect raw samples in `target/profile.json` alongside the existing trends. Timing differences are diagnostic only.

## Formal scope

[Kani harnesses](../convee/src/proofs) compile [the production decision functions and lifecycle drivers](../convee/src/core.rs) as their verification target. They use nondeterministic inputs, immediate futures for callback outcomes and explicit bounds for finite collections. [Dafny specifications](models) cover corresponding mathematical properties across sequences and state transitions. The sharing proofs cover version exposure and eligibility for direct execution. The [integration tests](../convee/tests/sharing_integration.rs) separately measure payload clones, pointer identity, release, recovery and sibling isolation. These checks assume Rust's standard ownership and `Arc` contracts.

| Area | Properties | Dafny model |
| --- | --- | --- |
| Invocation | Input and output barriers, typed recovery with pending cleanup, finalizer order and error precedence | [Lifecycle](models/lifecycle.dfy) |
| Composition | Chaining, short-circuiting, first conflicting child identity, derivation and stable filtering | [Composition](models/composition.dfy) |
| Run history | Capture policy, private calls, copy versus share decisions, per-hook failures, independent IDs and last completion | [Context](models/context.dfy) |
| Batches | Positions and independent completion order | [Batch](models/batch.dfy) |
| Admission | Warmup validation, both capacity bounds, FIFO eligibility, cancellation and release | [Scheduling](models/scheduling.dfy) |
| Supervision | Independent calls with a shared context, inherited cleanup for structural children, stop precedence and descendant cancellation | [Supervision](models/supervision.dfy) |
| Guest sessions | Source size and integrity policy, typed return versus trap, no export replay, poisoned sessions and replacement budgets | [Guest](models/guest.dfy) |
| Resource ownership | Admission during close, stale timers, terminal disposal and restart budgets | [Ownership](models/ownership.dfy) |
| Diagnostics | Exact catalog identity, message overrides, bounded projections and omitted counts | [Reports](models/diagnostics.dfy) |
| Worker slots | Reply identity, startup failure, replacement budgets, draining and at-most-once dispatch | [Worker](models/worker.dfy) |

```sh
bash verification/verify.sh
cargo install --locked --version 0.68.0 kani-verifier
cargo kani setup
(cd verification && cargo kani --output-format terse)
python3 verification/mutations.py
```

The [structural audit](audit.py) inventories the proof families, checks for disabled verification, and requires negative controls for every Kani harness. The 44 Kani harnesses call 46 production functions. Three assumptions express the preconditions for releasing a live lease or removing a queued job from a valid capacity state. The audit also checks local links and section names in the guides, including the links from packaged Rustdoc to the example sources. It runs at the start of `verify.sh`.

The Dafny runner checks the archive hash before running the solver. CI verifies the Kani bundle digest too. After the clean proof runs, [Kani controls](mutations.py) change one production decision at a time and require counterexamples for 135 changes. [Dafny controls](model_mutations.py) verify the affected properties and their dependencies against [45 altered definitions](model-mutants.tsv) across all ten families. Timeouts and tool failures do not qualify as counterexamples.

[Translated contracts](parity/proofs.tsv) and [composition properties](parity/composition.tsv) list the 40 original contracts and 20 composition declarations, with the applicable Rust harness or model and the shared law where one exists. A dash marks an inapplicable check. For instance, the Rust worker has no Vite source transformation. [The comparison](parity/bridge.py) loads 18 original translations and seven composition suites into separate namespaces. [Agreement proofs](parity/bridge.dfy) compare decisions including recovery traces, the exact stopping prefix of a scalar pipeline, join positions, dispatch and close. The reference job regenerates the translations, checks the original proofs and negative controls and rejects changes to tracked verification files.

Dafny proves the stated model properties. Kani checks Rust code for the modeled inputs and unwind bounds. The mapping from models to the whole SDK, operating-system thread scheduling, third-party runtimes, compiler correctness, Wasmtime internals, digest computation and arbitrary user callbacks remain outside these proofs. Integration tests exercise those boundaries.

## Cross-language checks

Use the checkout path and revision below so the guest, WIT, runtime fixtures and aliases come from the same TypeScript SDK. Run in a clean repository with Deno 2.9.6 and Node 24.

```sh
git clone https://github.com/fazzatti/convee.git examples/document/reference
git -C examples/document/reference checkout --detach 8309494b229c7e74bc932cfe20e8bf6e3bc59e59
python3 -B verification/parity/evidence.py reference
mkdir -p target
(cd examples/document/reference && deno run --config=deno.json --allow-env --allow-read=src,deno.json ../../../verification/parity/surface.ts) > target/surface.json
python3 -B verification/parity/surface.py target/surface.json
python3 -B verification/parity/surface_unit_test.py target/surface.json
(cd examples/document/reference && deno task formal:setup)
python3 -B verification/parity/bridge.py
(cd examples/document/reference && deno task test:formal)
python3 -B verification/parity/reference.py
(cd examples/document/reference && deno task coverage)
python3 -B verification/quality_reference.py
(cd examples/document/reference && deno task test:mutation)
python3 -B verification/parity/faults.py reference
rustup target add wasm32-unknown-unknown
cd examples/document
cargo test --locked
npm ci --ignore-scripts
npm run build
node build-abi.mjs
node reference-imports.mjs
deno test --config=deno.json --allow-read=generated --allow-env=JCO_DEBUG document.integration.test.ts
deno test --config=reference.json --allow-read=generated --allow-env=JCO_DEBUG document.integration.test.ts
cd ../..
deno run --config=examples/document/reference.json verification/abi/catalog.ts > examples/document/generated/catalog.json
deno run --config=examples/document/reference.json verification/abi/traces.ts > examples/document/generated/traces.txt
deno run --config=examples/document/reference.json --allow-read=examples/document/reference/src,examples/document/reference/test/workers --allow-env=JCO_DEBUG verification/abi/batches.ts > examples/document/generated/batches.txt
python3 -B verification/parity/properties.py
set -o pipefail
mkdir -p target
cargo test --locked --manifest-path verification/abi/Cargo.toml --target-dir target --color never | tee target/abi.log
python3 -B verification/parity/evidence.py abi target/abi.log
python3 -B verification/parity/compiler.py
```

- The [document guest](../examples/document/README.md) runs natively and through two real hosts. The [native host test](abi/tests/component_integration.rs) also executes guest steps on separate worker groups, checks plugin scopes, preserves a typed WIT application failure through collect mode, and closes, reopens and disposes the pool.
- The Deno example runs with the packaged JSR imports first and then with the same source tree used for the differential checks.
- The [host consumer](hosts/consumer.mjs) runs the rebuilt Rust guest on Node 22.12 and 24.1, Bun, Chromium, Firefox and WebKit. The browsers exercise Vite development and production bundles. CI runs the original JavaScript runtime suite in each environment and separately rebuilds the original text, host, ABI and component-pair fixtures.
- [Property capture](parity/properties.py) runs a temporary copy of the original six stress properties with their assertions intact. [Rust replay](abi/tests/properties_integration.rs) checks the same 60,000 generated inputs, including plugin registration sequences, tuple transport, concurrent runs and recovery.
- The [catalog driver](abi/catalog.ts) and [Rust checks](abi/tests/catalog_integration.rs) compare message overrides and all eight equality combinations for 144 identities, including empty strings and distinct Unicode normalizations.
- The [lifecycle driver](abi/traces.ts) generates four execution modes times 256 fault masks. [Rust](abi/tests/lifecycle_integration.rs) compares all 1,024 event sequences, result values or failures and checks cleanup precedence.
- The [batch driver](abi/batches.ts) and its [Rust counterpart](abi/tests/batches_integration.rs) exercise both concurrency and native workers. They compare 256 all-or-collect outcomes with nested pairs, repeated descriptors, every subset of six failures and state boundaries on fresh, persistent and reopened workers.
- The [ABI suite](abi/tests/abi_integration.rs) covers all 59 top-level functions of the pinned WIT world, including a host callback, Unicode, integer boundaries, composite types, error payloads and the 16-to-17 parameter transition. [The build script](abi/build.rs) generates the 256-case enum with the required one-byte representation for Wasmtime 48.0.12.

These checks cover the pinned interface and the synchronous owned-value profile. They do not claim every possible guest module or WIT extension.
