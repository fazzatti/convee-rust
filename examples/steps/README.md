# Callable steps

[Lesson index](../README.md) · [SDK guide](../../convee/src/step/README.md)

Start with a function you could test on its own. Wrap it once, add a failure type, then let borrowed parameters express how a document moves through a process.

Run these commands from `examples/` with Rust 1.88 or later. Each program is independent. The checks stop execution if a result differs from the explanation.

<a id="first-step"></a>

## Wrap an existing function

Convert a page count to sheets while keeping the function usable on its own. Follow [`first-step.rs`](first-step.rs).

```sh
cargo run --locked --quiet --bin first-step
```

1. Start with a pure Rust function so the arithmetic stays independent of the framework.
2. Pass the function itself to `step` and call the resulting definition twice. The assertions compare the unwrapped result with the original calculation.

Expected output

```text
7 pages need 4 sheets. Empty job needs 0.
```

**Try it yourself** — Pass six pages. Predict the result for an even job and update the matching assertion.

<a id="typed-input"></a>

## Check a tuple and handle a domain error

One typed input can carry several arguments, including values that make the operation fail. Follow [`typed-input.rs`](typed-input.rs).

```sh
cargo run --locked --quiet --bin typed-input
```

1. The attribute generates a callable step. Supply both dimensions in a tuple.
2. Check a normal calculation, then choose a pair that would overflow. `domain()` exposes the original application error.

Expected output

```text
307200 pixels. Oversize request rejected with image too large.
```

**Try it yourself** — Change the second height to 1. Replace the failure assertion with a successful call returning `u32::MAX`.

<a id="borrow-edit"></a>

## Validate, edit and borrow a document

Keep a single owned String across three steps without making callers work with references. Follow [`borrow-edit.rs`](borrow-edit.rs).

```sh
cargo run --locked --quiet --bin borrow-edit
```

1. Read `nonempty` first. A successful validator passes its input to the next step through `#[step(pass)]`.
2. An editor forwards the modified string. The final reader converts that string to a boolean. The owned call syntax does not change.
3. The input consisting of spaces fails validation before normalization.

Expected output

```text
Rush accepted = true. Blank label rejected.
```

**Try it yourself** — Remove the whitespace filter. The successful first input now becomes a different label. Check which assumption the assertion catches.

<a id="custom-process"></a>

## Implement a process definition

Give an application type a stable identity and a fresh, ready-to-run plan for every invocation. Follow [`custom-process.rs`](custom-process.rs).

```sh
cargo run --locked --quiet --bin custom-process
```

1. Implement `Unit` to describe the public signature and `Process` to prepare a plan for this invocation.
2. Keep resource acquisition out of planning. Immediate mode requires the future to finish on its first poll.
3. Call the custom definition twice. The second request remains usable after the first rejects.

Expected output

```text
Rejected 51. Accepted 25 on the next invocation.
```

**Try it yourself** — Change the limit to 100 and add a zero-size request to check the lower bound.
