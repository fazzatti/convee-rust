# Persistent resources

A parallel step normally owns its worker threads for one invocation. A fresh WASM binding creates an instance per invocation. Keep a persistent owner when the work benefits from reusing threads or guest state across calls.

```rust
use convee::Policy;
use std::time::Duration;

let windows = Policy::default()
    .idle_timeout(Duration::from_secs(60))
    .reopen_on_use(true);
assert!(windows.reopen_on_use);
```

## Lifecycle

| Operation | Effect |
| --- | --- |
| Create | Define the resource. Allocation is lazy |
| `ready` or `ready_with` | Warm the generation without calling a user job or export |
| `status` | Inspect phase, active lifecycle count and generation number |
| `close` | Reject new admissions while active calls and finalizers drain, then release resources |
| `dispose` | Close permanently, even with automatic reopening enabled |
| Drop owner | Request permanent shutdown. Retained steps cannot start a new generation |

By default a successful close leaves the owner `Closed`. With `reopen_on_use(true)`, a successful close leaves it `Dormant` and the next admission allocates a new generation. A disposal or cleanup failure is terminal. The owner cannot reopen during `Closing`.

`idle_timeout` is optional. It requires a positive duration and a working timer adapter. The countdown starts after the last admitted call, including its cleanup, or after warmup. New work invalidates the previous timer. Use reopening when idle retirement should be temporary.

```rust
#[cfg(all(feature = "parallel", feature = "tokio"))]
{
    use convee::prelude::*;
    use convee::ownership::Phase;

    let rt = tokio::runtime::Builder::new_multi_thread().enable_time().build().unwrap();
    rt.block_on(async {
        let owner = parallel(worker(step(|n: i32| n + 1)))
            .split(|slot, n| slot.job(n))
            .join(|n| n)
            .persistent(Policy::default().reopen_on_use(true));
        let inc = owner.step();
        owner.ready().await.unwrap();
        assert_eq!(inc(2).await.unwrap(), 3);
        let first = owner.status().generation;
        owner.close().await.unwrap();
        assert_eq!(owner.status().phase, Phase::Dormant);
        assert_eq!(inc(3).await.unwrap(), 4);
        assert!(owner.status().generation > first);
        owner.dispose().await.unwrap();
        assert!(inc(4).await.is_err());
    });
}
```

Prefer explicit shutdown while the executor is alive, so the caller can await completion and inspect any release errors. Never await shutdown of an owner from inside a call that the owner must drain.

## Run a complete example

- [Reuse a worker and reopen it deliberately](https://github.com/fazzatti/convee-rust/blob/64a76e766e91014df271d1ea0c2b50dcd5fe960c/examples/workers/persistent-owner.rs) — Keep worker-local state across calls, release idle resources and permanently dispose of the owner.
- [Distinguish compiled code from guest memory](https://github.com/fazzatti/convee-rust/blob/64a76e766e91014df271d1ea0c2b50dcd5fe960c/examples/wasm/instance-lifetime.rs) — Compare fresh and persistent counters and observe the state after a trap and a close.

See the [worker commands and expected results](https://github.com/fazzatti/convee-rust/tree/64a76e766e91014df271d1ea0c2b50dcd5fe960c/examples/workers) and [guest commands](https://github.com/fazzatti/convee-rust/tree/64a76e766e91014df271d1ea0c2b50dcd5fe960c/examples/wasm) or the [complete lesson index](https://github.com/fazzatti/convee-rust/tree/64a76e766e91014df271d1ea0c2b50dcd5fe960c/examples).
