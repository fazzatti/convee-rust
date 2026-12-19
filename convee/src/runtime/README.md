# Runtime and cancellation

Ordinary calls and pipes use the caller's thread or future. A supervised call also needs an executor to keep running after the waiter goes away. Enable `tokio` for automatic detection inside Tokio, pass `runtime::Tokio(handle)` explicitly, or enable `smol` and pass `runtime::Smol`. An explicit adapter takes precedence.

```rust
use convee::prelude::*;

async fn example() {
    let wait = async_step_with(|(): (), ctx: Context| async move {
        ctx.cancellation().cancelled().await;
        Err::<(), _>("cancelled")
    });
    let ctx = Context::new(());
    let run = wait.start(&ctx, ());
    let result = run.cancel_and_wait().await;
    assert_eq!(result.unwrap_err().domain(), Some(&"cancelled"));
    assert!(ctx.check_cancelled().is_ok());
}

#[cfg(feature = "tokio")]
tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap()
    .block_on(example());
```

`start` submits eagerly. `Running::cancel` signals its child token. `cancel_and_wait` also waits through cleanup. Dropping a live handle signals cancellation and leaves draining to the executor. `supervised` starts when polled. Ordinary futures can be interrupted by their caller. Supervised batches also protect the outer pipe lifecycle.

`Cancellation::default()` makes an independent signal. Use `child()` for downward propagation. Attach a token with `Context::with_cancellation`. Check `ctx.check_cancelled()` in CPU loops or await `ctx.cancellation().cancelled()` alongside I/O. A plain body decides how to represent cancellation. Batch coordination returns an aborted or timeout error after draining.

A pipe and the jobs it owns can reuse the same supervising task. Sharing a `Context` with another caller shares state and cancellation. Each independent `run_with` or `supervised` call still establishes its own supervision when requested, including when a hook passes along its current context. This allows one caller to drop its future without interrupting cleanup on a sibling.

## Bring an executor

Implement `Runtime` on a thread-safe, owned type. `spawn` accepts a boxed `Task`, which must keep running without an attached join handle. `sleep` returns a nonblocking timer. With `parallel`, override `block_on` to enter any runtime needed by a dedicated worker thread. The default drives generic futures.

```rust
use convee::{Context, Runtime};

fn request<R: Runtime>(runtime: R) -> Context {
    Context::new(()).with_runtime(runtime)
}

#[cfg(feature = "smol")]
assert!(request(convee::runtime::Smol).runtime().is_ok());
```

Supply a shared adapter with `with_shared_runtime`. Keep the runtime alive through shutdown. Tokio deadlines require time support. If a required executor is missing, rejects the task or shuts down, observe `RT_EXECUTOR`. Timers and cancellation are cooperative. They cannot stop a blocked OS thread or guarantee cleanup after process termination.

## Run a complete example

- [Cancel work and wait for cleanup](https://github.com/fazzatti/convee-rust/blob/64a76e766e91014df271d1ea0c2b50dcd5fe960c/examples/asynchronous/cancel-and-drain.rs) — Signal a child invocation, await its finalizer and keep its parent context usable.
- [Instrument a runtime adapter](https://github.com/fazzatti/convee-rust/blob/64a76e766e91014df271d1ea0c2b50dcd5fe960c/examples/asynchronous/custom-runtime.rs) — Observe supervised work without coupling a reusable application step to a particular executor.

See the [commands and expected results](https://github.com/fazzatti/convee-rust/tree/64a76e766e91014df271d1ea0c2b50dcd5fe960c/examples/asynchronous) or the [complete lesson index](https://github.com/fazzatti/convee-rust/tree/64a76e766e91014df271d1ea0c2b50dcd5fe960c/examples).
