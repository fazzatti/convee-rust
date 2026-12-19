# Native worker threads

[Lesson index](../README.md) · [SDK guide](../../convee/src/parallel/README.md)

Move work to dedicated threads, decide which hooks run there and compare per-call ownership with an explicitly reusable pool.

Run these commands from `examples/` with Rust 1.88 or later. Each program is independent. The checks stop execution if a result differs from the explanation.

<a id="independent-groups"></a>

## Assign different capacities to independent workers

Distribute three tile counts and three names across worker groups and rebuild the input rows. Follow [`independent-groups.rs`](independent-groups.rs).

```sh
cargo run --locked --quiet --features threads --bin independent-groups
```

1. There are six jobs and three available slots. Counting and labeling have separate budgets. A slot can pick up its next job as soon as it becomes free.
2. Split places the string first in each pair, even though the counting group was registered first. Join follows the split shape.
3. This invocation owns all workers. Returning the result also finishes shutdown.

Expected output

```text
OAK / 2
ASH / 0
ELM / 1
```

**Try it yourself** — Give each group one slot. Observe which parts of the output change when capacity changes.

<a id="plugin-scopes"></a>

## Place plugins on the caller or the worker

Follow a batch through a whole-batch hook, caller-side dispatch and worker-side transformation. Follow [`plugin-scopes.rs`](plugin-scopes.rs).

```sh
cargo run --locked --quiet --features threads --bin plugin-scopes
```

1. The inner plugin adds one before doubling on a dedicated worker thread.
2. The worker definition wraps each reply on the caller’s current-thread runtime. Two replies therefore gain twenty altogether.
3. Join produces thirty. One outer output hook multiplies the sum by three. The thread assertions verify placement without printing unstable thread IDs.

Expected output

```text
Worker replies 4 and 6. Dispatch adds 20. Batch result 90.
```

**Try it yourself** — Move the addition of ten to the outer hook before multiplying. Work out why that adds ten only once.

<a id="persistent-owner"></a>

## Reuse a worker and reopen it deliberately

Keep worker-local state across calls, release idle resources and permanently dispose of the owner. Follow [`persistent-owner.rs`](persistent-owner.rs).

```sh
cargo run --locked --quiet --features threads --bin persistent-owner
```

1. A single worker owns the counter. Its state is specific to one thread in one generation.
2. Warm the pool explicitly, call the reusable step twice and close it. The idle timeout is a fallback for quiet periods.
3. Reopening starts fresh state. After disposal even a retained step cannot start more work.

Expected output

```text
Warm calls 1, 2. After close 1. Disposed permanently.
```

**Try it yourself** — Remove `reopen_on_use(true)`. Expect the call following close to fail and inspect its error.

<a id="worker-context"></a>

## Send per-job context and collect failures

Let the same worker apply different naming rules and report exactly which row failed. Follow [`worker-context.rs`](worker-context.rs).

```sh
cargo run --locked --quiet --features threads --bin worker-context
```

1. The step reads a `String` from its context. Seed each job separately during split.
2. In collect mode a worker failure contains a worker-level error. Use `task_error()` to inspect the typed application cause.
3. The join preserves successful names and emits an explicit repair instruction for the missing one.

Expected output

```text
0/Ada / repair row 1 / 2/Lin
```

**Try it yourself** — Use two workers. The prefix still follows the input position because the context belongs to the job.
