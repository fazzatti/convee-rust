# Split and join

`concurrent` schedules futures. `parallel` sends work to native threads. Both build a regular asynchronous step with one input and one output. The split defines **what runs**, the group limits define **how much can run at once**, and join computes the final value.

## Typed jobs

```rust
use convee::prelude::*;

async fn summarize() {
    let count = step(|s: String| s.split_whitespace().count());
    let title = step(|s: String| s.lines().next().unwrap_or_default().to_owned());

    let analyze = concurrent((count, title))
        .max_pending(128)
        .split(|(words, heading), documents: Vec<String>| {
            documents.into_iter()
                .map(|s| (words.job(s.clone()), heading.job(s)))
                .collect::<Vec<_>>()
        })
        .join_values();

    let rows: Vec<(usize, String)> = analyze(vec!["One\nTwo".into(), "Three".into()])
        .await.unwrap();
    assert_eq!(rows, vec![(2, "One".into()), (1, "Three".into())]);
}

#[cfg(feature = "tokio")]
tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap()
    .block_on(summarize());
```

Use `group.jobs(inputs)` for one group and a finite iterator of inputs. It builds the same ordered vector as `inputs.into_iter().map(|v| group.job(v)).collect::<Vec<_>>()`. It collects the entire iterator before admission checks `max_pending`. Split large sources into bounded batches first. Use `group.job(input)` for individual positions or custom worker seeds. `join_values()` returns the resolved shape as-is. Use `join(f)` for a reduction or a different output type.

A handle belongs to one split. `.job(input)` builds an inert description. Return a job, a tuple of one to eight elements, a vector, an array or a nested combination. Each occurrence runs once, even when cloned. An empty vector reaches join as an empty vector. A retained job from a previous split is rejected before any task starts.

The result preserves positions regardless of completion order. A pair in the returned value introduces no scheduling barrier. Groups can make progress independently. The type of a job's input and its position in join are checked at compile time.

```compile_fail
use convee::prelude::*;
let _ = concurrent(step(|n: u32| n + 1))
    .split(|inc, _: ()| inc.job("wrong input"));
```

## One input for several jobs

Use `split_shared` when multiple jobs read the same document. The outer step still takes a plain `String`. The split receives a reference to an `Arc<String>`. Each `job_shared` keeps one handle until that job releases it. Readers borrow the same allocation. An editor detaches if a sibling, retained snapshot or caller still owns the input.

```rust
use convee::prelude::*;

async fn summarize() {
    let count = step_ref(|s: &String| s.split_whitespace().count());
    let title = step_ref(|s: &String| s.lines().next().unwrap_or_default().to_owned());
    let analyze = concurrent((count, title))
        .split_shared(|(words, heading), text| {
            (words.job_shared(text), heading.job_shared(text))
        })
        .join_values();

    let result = analyze("First line\nMore".into()).await.unwrap();
    assert_eq!(result, (3, "First line".into()));
}

#[cfg(feature = "tokio")]
tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap()
    .block_on(summarize());
```

For native threads, start with `parallel((worker(count), worker(title)))` and use the same split and join. A job that consumes its input by value may copy it. Distinct job payloads still use `split` and `job`. Mix both descriptor types freely in the same split. Capacity, admission, ordering and error rules stay the same.

## Failure policy

Default mode waits for all admitted work and its finalizers. Any job failure skips join and produces a `BatchError` with ordered `failures`. Each reports a group and zero-based path through the split tree. `failure.downcast::<E>()` retrieves the original child error when its type matches.

Call `.collect()` before split to receive a `Settled<T, E>` at every leaf. A settled error contains `group`, `path` and the typed `ConveeError<E>`. You decide how to combine partial results.

```rust
use convee::prelude::*;

async fn check() {
    let parse = try_step(|s: String| s.parse::<u8>());
    let totals = concurrent(parse)
        .collect()
        .split(|job, values: Vec<String>| {
            values.into_iter().map(|s| job.job(s)).collect::<Vec<_>>()
        })
        .join(|results| results.into_iter().fold((0u64, 0usize), |(sum, errors), r| {
            match r {
                Ok(n) => (sum + u64::from(n), errors),
                Err(_) => (sum, errors + 1),
            }
        }));
    assert_eq!(totals(vec!["7".into(), "x".into()]).await.unwrap(), (7, 1));
}

#[cfg(feature = "tokio")]
tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap()
    .block_on(check());
```

Use `try_split` or `try_join` for application-level `Result<_, BatchError>`. `split_async` and `join_async` accept futures returning that result. Admission, cancellation and deadlines affect the whole batch even in collect mode. A batch failure enters the outer step's recovery hooks.

## Capacity and cancellation

`max_pending` defaults to 1,024 admitted leaves, queued and active combined. Each job belongs to one specific split. Reusing the same descriptor inside its split creates separate occurrences. Returning a descriptor from a prior split fails with `CNC_CONFIG` or `WRK_CONFIG`. Validation and capacity checks apply to the whole batch before the first job hook. The scheduler takes the earliest eligible job and holds its slot through job cleanup. Job slots are released independently as their own lifecycles finish.

A positive `timeout` covers split, queue wait, jobs and join, starting after the outer input hooks. `Context::with_timeout` overrides it. There is no default batch deadline. `handle.signal()` provides the invocation's cancellation signal. Queued work is skipped on cancellation. Started work must cooperate and is drained before the outer failure and finalizers. If a split or join callback is already running and returns its own error, the caller receives that error. A successful callback or a task outcome yields to cancellation. Long-running synchronous code can delay the deadline.

Supervision is on by default and propagates through enclosing pipes. Run inside a configured executor. `.supervision(false)` leaves polling to the caller and can interrupt asynchronous cleanup if the future is abandoned.

## Where the configuration belongs

Set `named`, `max_pending`, `timeout`, `supervision` and `collect` before `split`. Use the split callback to describe jobs. After `join` the result is callable and accepts ordinary lifecycle plugins. The [import application](https://github.com/fazzatti/convee-rust/blob/64a76e766e91014df271d1ea0c2b50dcd5fe960c/examples/composition/import-review.rs) shows all three stages.

## Run a complete example

- [Choose whether a join sees failures](https://github.com/fazzatti/convee-rust/blob/64a76e766e91014df271d1ea0c2b50dcd5fe960c/examples/concurrent/settled-results.rs) — Compare an all-success import with a partial import using the same parser.
- [Suspend while planning and reducing a batch](https://github.com/fazzatti/convee-rust/blob/64a76e766e91014df271d1ea0c2b50dcd5fe960c/examples/concurrent/async-split-join.rs) — Validate an incoming manifest before dispatch and complete aggregation in a fallible async join.

See the [commands and expected results](https://github.com/fazzatti/convee-rust/tree/64a76e766e91014df271d1ea0c2b50dcd5fe960c/examples/concurrent) or the [complete lesson index](https://github.com/fazzatti/convee-rust/tree/64a76e766e91014df271d1ea0c2b50dcd5fe960c/examples).
