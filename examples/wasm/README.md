# WebAssembly as a step

[Lesson index](../README.md) · [SDK guide](../../convee/src/wasm/README.md)

Compile one small component locally. Observe a hook between exports, compare state lifetimes and handle a trap. No browser or downloaded binary is required.

Run these commands from `examples/` with Rust 1.95 or later for component examples. Each program is independent. The checks stop execution if a result differs from the explanation.

<a id="between-exports"></a>

## Keep a hook between two guest functions

Prepare a component once and bind its arithmetic exports to two independent steps. Follow [`between-exports.rs`](between-exports.rs).

```sh
cargo run --locked --quiet --features components --bin between-exports
```

1. Open [counters.wat](counters.wat) and match each lifted export to a typed Rust binding. Wasmtime accepts this text component directly.
2. Call `preload` to pay preparation cost before the first input. Each fresh invocation uses its own instance.
3. An output hook in Rust changes six to seven. The host saves that intermediate, then calls the second export.

Expected output

```text
Double 3, add one in Rust, square 7 in WASM = 49.
```

**Try it yourself** — Remove the output hook. The intermediate becomes six and the square becomes 36.

<a id="instance-lifetime"></a>

## Distinguish compiled code from guest memory

Compare fresh and persistent counters and observe the state after a trap and a close. Follow [`instance-lifetime.rs`](instance-lifetime.rs).

```sh
cargo run --locked --quiet --features components --bin instance-lifetime
```

1. Read the mutable global in [counters.wat](counters.wat). Every fresh instance initializes it to zero.
2. A persistent owner keeps one live guest. The second call sees the increment made by the first.
3. A deliberate trap retires the guest. The next request uses new state. Closing and reopening also loses state, while disposal is permanent.

Expected output

```text
Fresh 1, 1. Persistent 1, 2. After trap 1. After close 1. Disposed.
```

**Try it yourself** — Set `max_restarts(0)` on the module. Inspect the outcome of the first call after the trap.

<a id="component-limits"></a>

## Reject oversized input and bound guest execution

Configure source limits and a fuel budget, then exercise success and rejection independently. Follow [`component-limits.rs`](component-limits.rs).

```sh
cargo run --locked --quiet --features components --bin component-limits
```

1. Measure bytes of the [component source](counters.wat). A strict size limit rejects it before it can be prepared.
2. Enable Wasmtime fuel consumption and specify the per-call allowance. The two small arithmetic calls each receive their allowance.
3. A source bound, guest execution budget, memory limit and host import policy control different resources. This example configures the first two.

Expected output

```text
Oversize source rejected. Metered squares = 25, 49.
```

**Try it yourself** — Remove engine configuration but leave the fuel request. Check the initialization error and restore the matching engine.

<a id="binding-contract"></a>

## Implement engine-neutral bindings

Exercise the adapter contract with an in-memory session that distinguishes a declared error from a retired session. Follow [`binding-contract.rs`](binding-contract.rs).

```sh
cargo run --locked --quiet --features async,bindings --bin binding-contract
```

1. This is an adapter fixture written in Rust. The [arithmetic lesson](#between-exports) shows a real component.
2. Prepare a reusable starting value and instantiate a guest with independent mutable state. Register a release observation on that session.
3. A declared over-quota error keeps the remaining balance. A subsequent request spends one unit, then explicit disposal releases the fixture.

Expected output

```text
Quota 5 to 2. Rejected 4. Remaining 1. One disposal.
```

**Try it yourself** — Use a fresh binding, remove the owner-specific disposal call and compare the balance after each new instance.
