# Run context

`Context<S>` owns a run's state, history, cancellation signal and optional runtime services. Use a new context per request. Cloning a context shares the run. Each step gets a new invocation ID, even when two calls use one definition at the same time.

```rust
use convee::prelude::*;

let tax = step_with(|cents: u32, ctx: &Context<u32>| {
    cents + cents * ctx.state() / 100
}).named("tax");
let receipt = pipe(tax.clone()).then(step(|n: u32| format!("{n} cents")));
let ctx = Context::with_capture(5u32, Capture::All);
assert_eq!(receipt.run_with(&ctx, 200).unwrap(), "210 cents");
assert_eq!(ctx.output_of(&tax).as_deref(), Some(&210));
assert_eq!(ctx.get("tax").unwrap().input::<u32>(), Some(&200));
assert_eq!(ctx.previous().unwrap().frame.step, receipt.id());

let child = ctx.fork(10u32, Capture::None);
assert_eq!(child.root_run_id(), ctx.run_id());
assert_ne!(child.run_id(), ctx.run_id());
assert_eq!(tax.run_with(&child, 200).unwrap(), 220);
assert!(child.output_of(&tax).is_none());
```

## Decide which data to share

| Accessor | Scope |
| --- | --- |
| `state()` | Application state for the entire run. Use capability traits to specify requirements |
| `step_state(id)` | Typed store shared by all invocations of a step ID |
| `plugin_state(id)` | Typed store shared by that plugin ID across steps |
| `local()` | The current step store in a body, or the current plugin store inside a hook |
| `invocation()` | Private store shared by one invocation and its hooks. Cleared on exit |

Store entries are keyed by both name and concrete type. `contains_key::<Option<u8>>("total")` distinguishes a stored `None` from absence. `entries::<u8>()` returns a separate ordered map of all values of that type with shared handles. `get` and `get_or_init` return shared `Arc` values. Concurrent initializers may race, so keep them free of side effects. Use atomics or short locks for shared updates. Keep resource handles specific to one call in `invocation()`.

## Require capabilities in the signature

```rust
#[cfg(feature = "macros")]
mod order {
    use convee::prelude::*;

    pub trait Discount { fn discount(&self) -> u32; }
    impl Discount for u32 { fn discount(&self) -> u32 { *self } }

    #[step]
    pub fn net<S: Discount>(price: u32, ctx: &Context<S>) -> u32 {
        price.saturating_sub(ctx.state().discount())
    }
}
#[cfg(feature = "macros")]
assert_eq!(order::net.run_with(&convee::Context::new(3u32), 10).unwrap(), 7);
```

A pipe's context must meet all child and plugin bounds. `fork` starts a new run with new state, history and capture policy, while preserving the originating ID, runtime and parent cancellation link.

## Inspect live and completed calls

`try_current()` is present while a body or hook is active. `current()` supplies frame metadata with the most recent effective values. `previous()` means last completion across that run, so overlapping calls can change it. For data dependencies, pass values through the pipe. `get`, `plugin`, `all` and `plugins` expose one latest snapshot per ID. `output_of` looks up an ID and checks its output type.

`Capture::None` retains metadata. `Capture::Outputs` is the default. `Capture::All` also retains effective inputs and error text. Retained snapshots and caller-held `Arc` values can extend data lifetimes. Choose the least capture needed and avoid sharing a long-lived context across unrelated requests.

For a plain function step without a context or plugins, `unit(input)` and `unit.run(input)` move the values without keeping a private history. Pass a context with `run_with` to inspect results. Its default policy copies only the output and `Capture::None` copies neither value. A hook-free WASM export follows the same rules. Pipelines and batches also honor the run’s capture policy on direct calls, since a child can retain the shared history. Each child has its own capture decision. Context-aware bodies and hooks still see live values under every policy. Keep `Clone` free of side effects.

With `Capture::All`, a recovered step can have both an output and an error. Its error records the last failure, including a caught panic. A failed hook's snapshot records the hook's own diagnostic. Every finalizer sees the outcome from before cleanup, even if an earlier finalizer failed. Check the returned error's `cleanup` list for every cleanup failure.

## Keep full history for large immutable inputs

With `Capture::All`, an owned `Vec<u8>` copies its contents for each input and output snapshot. When several steps read the same bytes, use `Arc<[u8]>` to share one buffer across calls and snapshots.

```rust
use convee::prelude::*;
use std::sync::Arc;

let bytes: Arc<[u8]> = vec![7; 65_536].into();
let check = step(|data: Arc<[u8]>| {
    assert_eq!(data[0], 7);
    data
});
let size = step(|data: Arc<[u8]>| data.len());
let inspect = pipe(check.clone()).then(size);
let ctx = Context::with_capture((), Capture::All);
assert_eq!(inspect.run_with(&ctx, bytes.clone()).unwrap(), 65_536);
let saved = ctx.get(&check.id()).unwrap();
assert!(Arc::ptr_eq(&bytes, saved.output::<Arc<[u8]>>().unwrap()));
```

If one stage needs to edit the buffer, `Arc::make_mut` copies it when other handles still exist. Shared interior mutability can change what earlier snapshots see.
