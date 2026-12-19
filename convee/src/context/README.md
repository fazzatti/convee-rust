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

For a plain function step without a context or plugins, `unit(input)` and `unit.run(input)` move the values without keeping a private history. Pass a context with `run_with` to inspect results. Its default policy keeps only the output and `Capture::None` retains neither value. A hook-free WASM export follows the same rules. Pipelines and batches also honor the run’s capture policy on direct calls, since a child can retain the shared history. Each child has its own capture decision. Context-aware bodies and hooks still see live values under every policy. Keep `Clone` free of side effects.

With `Capture::All`, a recovered step can have both an output and an error. Its error records the last failure, including a caught panic. A failed hook's snapshot records the hook's own diagnostic. Every finalizer sees the outcome from before cleanup, even if an earlier finalizer failed. Check the returned error's `cleanup` list for every cleanup failure.

## Share versions of a large value

A reader can use the same allocation as a live view, a completed snapshot or another reader. Public types stay the same. An owned call returns `T` and `snapshot.output::<T>()` still borrows `&T`.

| Operation | When a payload copy is needed |
| --- | --- |
| Read via `&T` | No copy to borrow from a shared version |
| Edit via `&mut T` | On taking mutable access if another handle still owns that version |
| Consume or return `T` | When a retained version must coexist with the owned value |
| Return through `run_shared_with` | The caller and retained output use the same `Arc<T>` |

```rust
use convee::prelude::*;
use std::sync::Arc;

let normalize = step_mut(|s: &mut String| s.make_ascii_lowercase());
let ctx = Context::with_capture((), Capture::All);
let original = Arc::new(String::from("ONE"));
let result = normalize.run_shared_with(&ctx, original.clone()).unwrap();
assert_eq!(original.as_str(), "ONE");
assert_eq!(result.as_str(), "one");
assert!(Arc::ptr_eq(&result, &ctx.output_of(&normalize).unwrap()));

let size = step_ref(String::len);
assert_eq!(*size.run_shared(result).unwrap(), 3);
```

Use `run_shared` for a fresh invocation or `run_shared_with` for a caller-supplied context. Each accepts a value or an existing `Arc<T>` and returns an `Outcome<Arc<O>, E>` in the step's normal execution mode. A new shared handle can require an allocation. For an ordinary scalar, use a normal call.

An editor gets exclusive access to its version. With full history, an earlier version can remain live through many steps. `Capture::None` limits retention after completion. A context-aware callback or a recovery handler taking the effective input can still require a live snapshot. An error-only handler or a finalizer without context adds no such requirement. Dropping the last strong handle releases its value. No global payload cache is involved.

Keep values immutable behind shared references. Interior mutation, including through a nested `Arc<Mutex<_>>`, can affect other readers and older snapshots. Use a value with an independent `Clone` for isolated edits. If a step already accepts `Arc<[u8]>`, keep using its normal call to avoid an extra layer of handles.

## Run a complete example

- [Supply a capability through a trait](https://github.com/fazzatti/convee-rust/blob/64a76e766e91014df271d1ea0c2b50dcd5fe960c/examples/context/capability.rs) — Run the same postage rule against two different application states.
- [Choose what to remember](https://github.com/fazzatti/convee-rust/blob/64a76e766e91014df271d1ea0c2b50dcd5fe960c/examples/context/capture-history.rs) — Inspect a child step after its pipeline finishes and compare a fork with history disabled.
- [Separate invocation data from plugin state](https://github.com/fazzatti/convee-rust/blob/64a76e766e91014df271d1ea0c2b50dcd5fe960c/examples/context/scoped-state.rs) — Keep a value across two hooks and deliberately retain only its length after cleanup.

See the [commands and expected results](https://github.com/fazzatti/convee-rust/tree/64a76e766e91014df271d1ea0c2b50dcd5fe960c/examples/context) or the [complete lesson index](https://github.com/fazzatti/convee-rust/tree/64a76e766e91014df271d1ea0c2b50dcd5fe960c/examples).
