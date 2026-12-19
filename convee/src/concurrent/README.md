# Bounded async concurrency

Use `concurrent` for independent work that can yield on the same executor, such as network requests. A task may be any step or pipe, including an async closure. Wrap a definition in `task` for a group name or a separate limit.

```rust
use convee::prelude::*;

async fn run() {
    let lookup = async_step(|key: u32| async move {
        Ok::<_, ()>(format!("record-{key}"))
    });

    let fetch = concurrent(task(lookup).named("lookup").concurrency(2))
        .concurrency(8)
        .max_pending(64)
        .capacity_scope(CapacityScope::Shared)
        .split(|read, keys: Vec<u32>| read.jobs(keys))
        .join_values();

    let values = fetch(vec![4, 2, 9]).await.unwrap();
    assert_eq!(values, ["record-4", "record-2", "record-9"]);
}

#[cfg(feature = "tokio")]
tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap()
    .block_on(run());
```

The outer concurrency limit defaults to eight. A task limit further restricts that group. This example admits up to 64 leaves and runs at most two lookups at a time across overlapping calls. `CapacityScope::Invocation` (the default) gives each call a separate budget. `CapacityScope::Shared` shares the scheduler across the definition and its clones.

Tasks share the parent context, so leases and application state can stay in process. Use `ctx.invocation()` for per-call state. A blocking body delays sibling futures. Use `parallel` with dedicated threads for CPU-heavy bodies.

`.collect()`, `.timeout(...)`, `.supervision(...)` and the fallible and async split/join methods follow the common batch rules. Concurrency has no persistent owner or close step. Errors such as `CNC_CAPACITY`, `CNC_ABORTED`, `CNC_TIMEOUT` and `CNC_BATCH` are visible through `error.domain().unwrap().code` for batch failures.

## Run a complete example

- [Overlap I/O and preserve request order](https://github.com/fazzatti/convee-rust/blob/64a76e766e91014df271d1ea0c2b50dcd5fe960c/examples/concurrent/bounded-lookups.rs) — Run four lookups through two slots and prove that join receives request order even when the second finishes first.
- [Choose whether a join sees failures](https://github.com/fazzatti/convee-rust/blob/64a76e766e91014df271d1ea0c2b50dcd5fe960c/examples/concurrent/settled-results.rs) — Compare an all-success import with a partial import using the same parser.
- [Share an admission limit between requests](https://github.com/fazzatti/convee-rust/blob/64a76e766e91014df271d1ea0c2b50dcd5fe960c/examples/concurrent/shared-budget.rs) — Keep a slot occupied through asynchronous cleanup, reject an overlapping batch and retry after release.

See the [commands and expected results](https://github.com/fazzatti/convee-rust/tree/64a76e766e91014df271d1ea0c2b50dcd5fe960c/examples/concurrent) or the [complete lesson index](https://github.com/fazzatti/convee-rust/tree/64a76e766e91014df271d1ea0c2b50dcd5fe960c/examples).
