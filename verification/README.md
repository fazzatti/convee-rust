# Verification

The [workflow](../.github/workflows/ci.yml) checks the public SDK from four directions. Rust tests exercise actual implementations, independent consumers check type contracts, a pinned TypeScript guest and driver check interoperability, and two verification tools check selected invariants.

## Run the SDK tests

From the repository root, use a stable Rust version compatible with Wasmtime for the full suite.

```sh
cargo fmt --all -- --check
cargo test --locked --workspace --all-features
cargo test --locked --workspace --no-default-features
cargo test --locked --workspace
cargo test --locked --workspace --no-default-features --features parallel,smol,wasm,serde
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc --locked --workspace --all-features --no-deps
python3 verification/consumer.py
```

The [consumer checks](consumer.py) package both crates without publishing, unpack their archives and run the two README examples in an independent application. Negative examples must fail for their expected compiler code or precise macro diagnostic. The checks include state capabilities, incompatible steps, type-changing recovery, invalid child edits, hook signatures, non-thread-safe payloads, and split and join types. Run after the full build to populate Cargo's offline cache. The stable matrix exercises all features including native threads and Wasmtime on Linux, macOS and Windows. The Linux Rust 1.88 minimum toolchain check exercises each portable feature and omits Wasmtime.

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
unset RUSTUP_TOOLCHAIN
```

Both reports pass a [source inventory check](inventory.py). Each production file must have function, line and region counters. Their sums must match the workspace totals. Unit tests live in separate files so running a test cannot inflate the production counts. The `convee` root only declares and re-exports modules and types. Adding definitions there requires reviewing the inventory.

The [branch gate](branches.py) requires a nonempty branch count and every reported outcome covered. LLVM coverage measures compiler-instrumented locations. It cannot establish correctness for every input, execution path or thread schedule.

## Formal scope

[Kani harnesses](../convee/src/proofs) compile [the production decision functions and lifecycle drivers](../convee/src/core.rs) as their verification target. They use nondeterministic inputs, immediate futures for callback outcomes and explicit bounds for finite collections. [Dafny specifications](models) cover corresponding mathematical properties across sequences and state transitions.

| Area | Properties | Dafny model |
| --- | --- | --- |
| Invocation | Input and output barriers, typed recovery with pending cleanup, finalizer order and error precedence | [Lifecycle](models/lifecycle.dfy) |
| Composition | Chaining, short-circuiting, first conflicting child identity, derivation and stable filtering | [Composition](models/composition.dfy) |
| Run history | Capture policy, per-hook failure history, independent IDs and last completion | [Context](models/context.dfy) |
| Batches | Positions and independent completion order | [Batch](models/batch.dfy) |
| Admission | Warmup validation, both capacity bounds, FIFO eligibility, cancellation and release | [Scheduling](models/scheduling.dfy) |
| Supervision | Independent calls with a shared context, inherited cleanup for structural children, stop precedence and descendant cancellation | [Supervision](models/supervision.dfy) |
| Guest sessions | Source size and integrity policy, typed return versus trap, no export replay, poisoned sessions and replacement budgets | [Guest](models/guest.dfy) |
| Resource ownership | Close, stale timers, terminal disposal and restart budgets | [Ownership](models/ownership.dfy) |

```sh
bash verification/verify.sh
cargo install --locked --version 0.68.0 kani-verifier
cargo kani setup
(cd verification && cargo kani --output-format terse)
python3 verification/mutations.py
```

The [structural audit](audit.py) inventories the proof families, checks for disabled verification, and requires negative controls for every Kani harness. The three Kani assumptions restrict release to nonempty queues and live leases. The audit also checks local links in the guides. It runs at the start of `verify.sh`.

The Dafny runner checks the archive hash before running the solver. CI verifies the Kani bundle digest too. [Mutation checks](mutations.py) change one production decision in an isolated copy, then require a real failed verification with a counterexample. Setup and compiler errors fail the check.

Dafny proves the stated model properties. Kani checks Rust code for the modeled inputs and unwind bounds. The mapping from models to the whole SDK, operating-system thread scheduling, third-party runtimes, compiler correctness, Wasmtime internals, digest computation and arbitrary user callbacks remain outside these proofs. Integration tests exercise those boundaries.

## Cross-language checks

Use the checkout path and revision below so the guest, WIT, runtime fixtures and aliases come from the same TypeScript SDK. Run in a clean repository with Deno 2.9.6 and Node 24.

```sh
git clone https://github.com/fazzatti/convee.git examples/document/reference
git -C examples/document/reference checkout --detach 8309494b229c7e74bc932cfe20e8bf6e3bc59e59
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
deno run --config=examples/document/reference.json verification/abi/traces.ts > examples/document/generated/traces.txt
deno run --config=examples/document/reference.json --allow-read=examples/document/reference/src,examples/document/reference/test/workers --allow-env=JCO_DEBUG verification/abi/batches.ts > examples/document/generated/batches.txt
cargo test --locked --manifest-path verification/abi/Cargo.toml --target-dir target
```

- The [document guest](../examples/document/README.md) runs natively and through two real hosts. The [native host test](abi/tests/component_integration.rs) also executes guest steps on separate worker groups, checks plugin scopes, preserves a typed WIT application failure through collect mode, and closes, reopens and disposes the pool.
- The Deno example runs with the packaged JSR imports first and then with the same source tree used for the differential checks.
- The [lifecycle driver](abi/traces.ts) generates four execution modes times 256 fault masks. [Rust](abi/tests/lifecycle_integration.rs) compares all 1,024 event sequences, result values or failures and checks cleanup precedence.
- The [batch driver](abi/batches.ts) and its [Rust counterpart](abi/tests/batches_integration.rs) exercise both concurrency and native workers. They compare 256 all-or-collect outcomes with nested pairs, repeated descriptors, every subset of six failures and state boundaries on fresh, persistent and reopened workers.
- The [ABI suite](abi/tests/abi_integration.rs) covers all 59 top-level functions of the pinned WIT world, including a host callback, Unicode, integer boundaries, composite types, error payloads and the 16-to-17 parameter transition. [The build script](abi/build.rs) generates the 256-case enum with the required one-byte representation for Wasmtime 48.0.12.

These checks cover the pinned interface and the synchronous owned-value profile. They do not claim every possible guest module or WIT extension.
