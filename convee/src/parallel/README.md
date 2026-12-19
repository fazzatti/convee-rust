# Native worker threads

Enable `parallel` and an adapter such as `tokio`. A worker group has one typed operation and a count of independent execution slots. A job runs once on one available slot. A single document with one count job and one title job uses at most two slots, even with seven configured.

```rust
use convee::prelude::*;

async fn run() {
    let counts = worker(step(|s: String| s.split_whitespace().count()))
        .named("words").count(3);
    let titles = worker(step(|s: String| s.lines().next().unwrap_or_default().to_owned()))
        .named("title").count(4);
    let analyze = parallel((counts, titles))
        .split(|(count, title), input: Vec<String>| {
            input.into_iter().map(|text| {
                (count.job(text.clone()), title.job(text))
            }).collect::<Vec<_>>()
        })
        .join_values();

    let docs = vec!["Red\nGreen".into(), "Blue".into()];
    assert_eq!(analyze(docs).await.unwrap(), vec![(2, "Red".into()), (1, "Blue".into())]);
}

#[cfg(feature = "tokio")]
tokio::runtime::Builder::new_multi_thread().enable_time().build().unwrap()
    .block_on(run());
```

With twenty documents the split produces forty jobs. Up to three counts and four titles can run at once. Counts can finish before any title. Join receives rows in document order after all admitted work drains.

A dedicated worker drives its inner process through the runtime's `block_on`. If that process is a pipeline containing a `concurrent` step, the tasks in the step run on the same worker thread. The thread drains the inner lifecycle even when the caller stops waiting. A nested `parallel` step with its own groups starts separate threads for those groups.

## Three plugin scopes

| Attach to | Runs where | Runs how often |
| --- | --- | --- |
| `parallel(...).split(...).join(...).with_plugin(p)` | Caller, around split and join | Once per batch |
| `worker(unit).with_plugin(p)` | Caller, around dispatch and reply | Once per job |
| `worker(unit.with_plugin(p))` | Worker, around its step or pipeline | Once per remote execution |

The caller-side job error is `WorkerError<E>`. `task_error()` exposes the original typed error and cleanup failures for a failed inner step. `.collect()` gives join individual job outcomes. The default aggregates failures into `BatchError` and skips join.

## Per-job context and per-thread data

Each job starts with a fresh inner run. `worker(unit)` uses empty state and `Capture::None`. For a typed seed, use `worker_in` and `.with_context`. The history stays inside the worker. Inputs are native Rust values sent across a thread boundary. Shared `Arc` values keep their usual sharing semantics.

```rust
use convee::prelude::*;

let prefix = step_with(|s: String, c: &Context<String>| format!("{}{s}", c.state()));
let tagged = parallel(worker_in::<String, _>(prefix))
    .split(|w, s: String| w.job(s).with_context("id-".to_owned(), Capture::None))
    .join(|s| s);
assert!(!tagged.is_sync());
```

Use `worker_with` to build a fallible initializer per thread. The returned `FnMut` can keep thread-local state, including values that cannot be sent between threads.

```rust
use convee::prelude::*;

let counter = worker_with(|| {
    let mut calls = 0u32;
    Ok::<_, ()>(move |(): (), _: &Context| {
        calls += 1;
        Ok::<_, ()>(calls)
    })
});
let counts = parallel(counter).split(|w, _: ()| [w.job(()), w.job(())]).join(|v| v);
assert!(!counts.is_sync());
```

Use `worker_with_slot` when setup needs a slot index or a launch ID. An optional `ThreadFactory::start_slot` sees the same information before it creates the thread. Slot indices start at zero and survive replacements. Each new thread gets a fresh ID. `restart` counts replacement attempts across the group and resets when a new generation opens. A blank group name fails before launch.

```rust
use convee::prelude::*;

let group = worker_with_slot(|slot| {
    let partition = slot.index;
    Ok::<_, ()>(move |row: String, _: &Context| Ok::<_, ()>((partition, row)))
}).named("parse").count(3);
let parse = parallel(group).split(|w, s: String| w.job(s)).join(|v| v);
assert!(!parse.is_sync());
```

## Lifetime and failure

Workers start on demand and belong to one invocation by default. No manual close is needed. For reuse, call `.persistent(policy)` after join and keep the returned owner alive. Attach batch plugins to `owner.step()`. `ready()` checks the entire configuration before starting any threads, then warms all slots. An invalid group's count or deadline rejects warmup even when the other groups are valid. A runtime startup failure can still leave healthy groups available. `close()` rejects new calls and batches still splitting with `WRK_CLOSED`. A batch that reserved capacity before close finishes its queued and running jobs, join and outer finalizers. The owner waits for those finalizers and any in-progress split to settle. `dispose()` permanently closes, and `terminate()` also requests cooperative cancellation of active workers.

Choose 1 to 1,024 slots per group. Each group defaults to one thread, ten seconds for startup, thirty seconds for execution and two replacement attempts per generation. Customize `count`, `startup_timeout`, `timeout`, `max_restarts` or `thread_factory`. The job deadline excludes queue wait and caller plugins. A timeout requests cancellation and drains the running operation before replacement. A running task that ignores cancellation can delay shutdown indefinitely. Rust cannot forcibly stop a native thread.

For expensive initialization use `worker_with_signal(|cancel| { ... })` and check `cancel.check()` between units of work. The signal covers shutdown and startup timeout. A custom thread factory must return a handle promptly. If initialization exceeds its deadline or the timer fails during startup, Convee disconnects the worker, disables the group and reports unconfirmed cleanup. The initializer can still finish on its thread, but it can never receive a job. Closing an owner with unconfirmed cleanup fails permanently, even with automatic restart enabled. Shutdown attempts every slot and reports the affected groups together.

`WRK_STARTUP` covers initialization errors and startup deadlines. Match `WorkerError::StartupTimeout` for the precise case. Initial startup failure disables that group. A crash or timeout may permit a replacement for later work. A failed replacement consumes budget. The failed job is never replayed. Application errors leave healthy workers available. The common `max_pending` bound covers all jobs through caller-side cleanup.

## Run a complete example

- [Assign different capacities to independent workers](https://github.com/fazzatti/convee-rust/blob/64a76e766e91014df271d1ea0c2b50dcd5fe960c/examples/workers/independent-groups.rs) — Distribute three tile counts and three names across worker groups and rebuild the input rows.
- [Place plugins on the caller or the worker](https://github.com/fazzatti/convee-rust/blob/64a76e766e91014df271d1ea0c2b50dcd5fe960c/examples/workers/plugin-scopes.rs) — Follow a batch through a whole-batch hook, caller-side dispatch and worker-side transformation.
- [Reuse a worker and reopen it deliberately](https://github.com/fazzatti/convee-rust/blob/64a76e766e91014df271d1ea0c2b50dcd5fe960c/examples/workers/persistent-owner.rs) — Keep worker-local state across calls, release idle resources and permanently dispose of the owner.

See the [commands and expected results](https://github.com/fazzatti/convee-rust/tree/64a76e766e91014df271d1ea0c2b50dcd5fe960c/examples/workers) or the [complete lesson index](https://github.com/fazzatti/convee-rust/tree/64a76e766e91014df271d1ea0c2b50dcd5fe960c/examples).
