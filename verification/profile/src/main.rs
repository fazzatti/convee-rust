//! One consumer program for both revisions. Allocation instrumentation is a separate build.
use convee::prelude::*;
use convee::wasm::{Bindings, Fault, Session};
use futures::executor::block_on;
use std::{hint::black_box, sync::Arc};

#[cfg(feature = "allocations")]
#[global_allocator]
static ALLOCATOR: &stats_alloc::StatsAlloc<std::alloc::System> = &stats_alloc::INSTRUMENTED_SYSTEM;

fn run(mut call: impl FnMut() -> u32, count: usize) -> u32 {
    let mut result = 0;
    for _ in 0..count {
        result = black_box(call());
    }
    result
}

#[cfg(feature = "allocations")]
fn measure(label: &str, expected: u32, mut call: impl FnMut() -> u32) {
    assert_eq!(run(&mut call, 3), expected, "{label}");
    let count = 64;
    let region = stats_alloc::Region::new(ALLOCATOR);
    let result = run(call, count);
    let stats = region.change();
    assert_eq!(result, expected, "{label}");
    println!(
        "{label}\t{count}\t{}\t{}\t{}",
        stats.allocations, stats.reallocations, stats.bytes_allocated
    );
}

#[cfg(not(feature = "allocations"))]
fn measure(label: &str, expected: u32, mut call: impl FnMut() -> u32) {
    use std::time::Instant;

    let mut count = 16;
    loop {
        let start = Instant::now();
        let result = run(&mut call, count);
        let elapsed = start.elapsed();
        assert_eq!(result, expected, "{label}");
        if elapsed.as_millis() >= 4 || count >= 1 << 24 {
            break;
        }
        count *= 2;
    }
    let mut samples = [0u128; 9];
    for sample in &mut samples {
        let start = Instant::now();
        let result = run(&mut call, count);
        *sample = start.elapsed().as_nanos();
        assert_eq!(result, expected, "{label}");
    }
    print!("{label}\t{count}");
    for sample in samples {
        print!("\t{sample}");
    }
    println!();
}

fn inc(x: u32) -> u32 {
    x + 1
}

#[step]
fn increment(x: u32) -> u32 {
    inc(x)
}

#[pipe]
fn named_pipeline() {
    increment;
    increment;
    increment;
}

#[plugin(output)]
fn double(x: u32) -> u32 {
    x * 2
}

// These workloads each start in a fresh process, with no allocator history from
// other cases. Retain the original mixed run separately for comparison.
fn isolated_payload(policy: Capture, label: &str, size: usize) {
    let ctx = Context::with_capture((), policy);
    let large = step(std::convert::identity::<Vec<u8>>);
    let flow = pipe(large.clone()).then(large.clone()).then(large);
    let mut bytes = vec![7; size];
    measure(label, 7, || {
        let input = black_box(std::mem::take(&mut bytes));
        bytes = black_box(flow.run_with(&ctx, input).unwrap());
        u32::from(bytes[0])
    });
}

fn payloads() {
    let small = step(inc);
    let large = step(std::convert::identity::<Vec<u8>>);
    let pipeline = pipe(large.clone()).then(large.clone()).then(large.clone());
    for (capture, label) in [
        (Capture::None, "none"),
        (Capture::Outputs, "outputs"),
        (Capture::All, "all"),
    ] {
        let ctx = Context::with_capture((), capture);
        measure(&format!("scalar {label}"), 2, || {
            small.run_with(&ctx, black_box(1)).unwrap()
        });
        // Reuse the caller's allocation. Any copies here come from execution or history.
        let mut bytes = vec![7; 65536];
        measure(&format!("64 KiB {label}"), 7, || {
            let input = black_box(std::mem::take(&mut bytes));
            bytes = black_box(large.run_with(&ctx, input).unwrap());
            u32::from(bytes[0])
        });
        measure(&format!("64 KiB three steps {label}"), 7, || {
            let input = black_box(std::mem::take(&mut bytes));
            bytes = black_box(pipeline.run_with(&ctx, input).unwrap());
            u32::from(bytes[0])
        });
    }
    let mut bytes = vec![7; 65536];
    measure("64 KiB direct call", 7, || {
        let input = black_box(std::mem::take(&mut bytes));
        bytes = black_box(large(input).unwrap());
        u32::from(bytes[0])
    });
    let shared = step(std::convert::identity::<Arc<[u8]>>);
    let pipeline = pipe(shared.clone()).then(shared.clone()).then(shared);
    let ctx = Context::with_capture((), Capture::All);
    let bytes: Arc<[u8]> = vec![7; 65536].into();
    measure("64 KiB shared three steps all", 7, || {
        let result = black_box(pipeline.run_with(&ctx, black_box(bytes.clone())).unwrap());
        u32::from(result[0])
    });
}

#[step]
fn read_first(bytes: &[u8]) -> u32 {
    u32::from(bytes[0])
}

#[plugin(input)]
fn inspect_bytes(bytes: &[u8]) {
    black_box(bytes[0]);
}

#[plugin(input)]
fn check_bytes(bytes: &[u8]) -> Result<(), u8> {
    if black_box(bytes[0]) == 7 {
        Ok(())
    } else {
        Err(1)
    }
}

#[plugin(input)]
fn write_byte(bytes: &mut [u8]) {
    bytes[0] += 1;
}

#[plugin(output)]
fn inspect_result(bytes: &[u8]) {
    black_box(bytes[0]);
}

// Exactly the same public API on both revisions. Include the one caller-side
// allocation in both measurements whenever the terminal step consumes the input.
fn readers_and_editors(label: &str, capture: Capture) {
    let observe = read_first
        .with_plugin(inspect_bytes)
        .with_plugin(inspect_bytes)
        .with_plugin(inspect_bytes);
    let validate = read_first
        .with_plugin(check_bytes)
        .with_plugin(check_bytes)
        .with_plugin(check_bytes);
    let edit = read_first
        .with_plugin(write_byte)
        .with_plugin(write_byte)
        .with_plugin(write_byte);
    let inspect = step(std::convert::identity::<Vec<u8>>)
        .with_plugin(inspect_result)
        .with_plugin(inspect_result);
    let flow = pipe(pipe(inspect)).then(observe.clone());
    let recovered = try_step(
        |bytes: Vec<u8>| {
            if bytes[0] == 7 { Ok(7u32) } else { Err(0u8) }
        },
    )
    .with_plugin(plugin().recover(|_: u8| 1u32))
    .with_plugin(plugin().on_finally(|| {}));
    let source = vec![7; 65536];
    let ctx = Context::with_capture((), capture);
    if label.contains("nested readers") {
        measure(label, 7, || {
            flow.run_with(&ctx, black_box(source.clone())).unwrap()
        });
    } else if label.contains("cleanup") {
        measure(label, 7, || {
            recovered.run_with(&ctx, black_box(source.clone())).unwrap()
        });
    } else if label.contains("validators") {
        measure(label, 7, || {
            validate.run_with(&ctx, black_box(source.clone())).unwrap()
        });
    } else if label.contains("editors") {
        measure(label, 10, || {
            edit.run_with(&ctx, black_box(source.clone())).unwrap()
        });
    } else {
        measure(label, 7, || {
            observe.run_with(&ctx, black_box(source.clone())).unwrap()
        });
    }
}

// The owned version moves the last buffer directly into its job. The candidate
// shares the same buffer among readers. Neither build copies the source for free.
macro_rules! fanout {
    ($builder:expr) => {{
        #[cfg(feature = "baseline")]
        let split = $builder.split(|group, bytes: Vec<u8>| {
            let mut jobs = Vec::with_capacity(8);
            for _ in 1..8 {
                jobs.push(group.job(bytes.clone()));
            }
            jobs.push(group.job(bytes));
            jobs
        });
        #[cfg(not(feature = "baseline"))]
        let split = $builder.split_shared(|group, bytes| {
            (0..8).map(|_| group.job_shared(bytes)).collect::<Vec<_>>()
        });
        split.join(|rows| rows.into_iter().sum::<u32>())
    }};
}

// A second comparison keeps Arc explicit in the public signature on both sides.
macro_rules! manual {
    ($builder:expr) => {{
        $builder
            .split(|group, bytes: Vec<u8>| {
                let bytes = Arc::new(bytes);
                (0..8)
                    .map(|_| group.job(Arc::clone(&bytes)))
                    .collect::<Vec<_>>()
            })
            .join(|rows| rows.into_iter().sum::<u32>())
    }};
}

fn shared_workloads(label: &str) {
    let source = vec![7; 65536];
    let ctx = Context::with_capture((), Capture::None);
    let explicit = step(|bytes: Arc<Vec<u8>>| u32::from(bytes[0]));
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    macro_rules! on_workers {
        ($batch:expr) => {{
            let owner = $batch.persistent(Policy::default());
            runtime.block_on(owner.ready()).unwrap();
            let batch = owner.step();
            measure(label, 56, || {
                runtime
                    .block_on(batch.run_with(&ctx, black_box(source.clone())))
                    .unwrap()
            });
            runtime.block_on(owner.close()).unwrap();
        }};
    }
    match label {
        "adoption shared return" => {
            let history = Context::with_capture((), Capture::Outputs);
            let echo = step(std::convert::identity::<Vec<u8>>);
            measure(label, 7, || {
                let input = black_box(source.clone());
                #[cfg(feature = "baseline")]
                let out = Arc::new(echo.run_with(&history, input).unwrap());
                #[cfg(not(feature = "baseline"))]
                let out = echo.run_shared_with(&history, input).unwrap();
                u32::from(black_box(out)[0])
            });
        }
        "adoption 8 async readers" => {
            let batch = fanout!(concurrent(read_first).supervision(false).concurrency(8));
            measure(label, 56, || {
                block_on(batch.run_with(&ctx, black_box(source.clone()))).unwrap()
            });
        }
        "adoption 8 native readers" => {
            on_workers!(fanout!(parallel(worker(read_first).count(2))));
        }
        "manual Arc 8 async readers" => {
            let batch = manual!(concurrent(explicit).supervision(false).concurrency(8));
            measure(label, 56, || {
                block_on(batch.run_with(&ctx, black_box(source.clone()))).unwrap()
            });
        }
        "manual Arc 8 native readers" => {
            on_workers!(manual!(parallel(worker(explicit).count(2))));
        }
        _ => panic!("unknown workload {label}"),
    }
}

fn pipelines() {
    let unit = step(inc);
    let ctx = Context::new(());
    measure("step clone", 1, || {
        u32::from(black_box(unit.clone()).is_sync())
    });
    measure("fresh context", 2, || unit(black_box(1)).unwrap());
    measure("named step", 2, || {
        increment.run_with(&ctx, black_box(1)).unwrap()
    });
    let decorated = named_pipeline.steps().increment().with_plugin(double);
    measure("named pipeline with hook", 6, || {
        decorated.run_with(&ctx, black_box(1)).unwrap()
    });
    let hooks = unit
        .with_plugin(plugin().on_output(inc))
        .with_plugin(plugin().on_output(inc))
        .with_plugin(plugin().on_output(inc))
        .with_plugin(plugin().on_output(inc))
        .with_plugin(plugin().on_output(inc));
    measure("five hooks", 7, || {
        hooks.run_with(&ctx, black_box(1)).unwrap()
    });
    let recovery = try_step(|v: u32| v.checked_sub(1).ok_or(0u32))
        .with_plugin(plugin().on_error(|_: u32| Ok::<u32, ()>(2)));
    measure("recovery success", 2, || recovery(black_box(3)).unwrap());
    measure("recovery failure", 2, || recovery(black_box(0)).unwrap());
    let ten = chain!(
        step(inc),
        step(inc),
        step(inc),
        step(inc),
        step(inc),
        step(inc),
        step(inc),
        step(inc),
        step(inc),
        step(inc),
    );
    measure("validate ten", 1, || {
        u32::from(black_box(&ten).validate().is_ok())
    });
    measure("ten steps", 11, || ten(black_box(1)).unwrap());
    let history = Context::with_capture((), Capture::All);
    ten.run_with(&history, 1).unwrap();
    measure("previous after ten", 11, || {
        *black_box(&history)
            .previous()
            .unwrap()
            .output::<u32>()
            .unwrap()
    });
    measure("typed output after ten", 11, || {
        *black_box(&history).output_of(&ten).unwrap()
    });
    let store = convee::Store::default();
    store.set("incoming-request", 5u32);
    measure("typed read", 5, || {
        *store.get::<u32>(black_box("incoming-request")).unwrap()
    });
    measure("typed miss", 1, || {
        u32::from(!store.contains_key::<u16>(black_box("incoming-request")))
    });
    let batch = concurrent(step(inc))
        .supervision(false)
        .concurrency(8)
        .split(|h, n: u32| (0..n).map(|i| h.job(i)).collect::<Vec<_>>())
        .join(|results| results.into_iter().sum::<u32>());
    measure("64 concurrent jobs", 2080, || {
        block_on(batch(black_box(64))).unwrap()
    });
}

// Measure just the SDK-side session and dispatch cost, with no engine or guest work.
struct Adapter;

impl Session for Adapter {
    fn dispose(self) -> Result<(), Fault> {
        Ok(())
    }
}

impl Bindings for Adapter {
    type Prepared = ();
    type Guest = Self;

    fn prepare(&self) -> Result<(), Fault> {
        Ok(())
    }

    fn instantiate(&self, _: &()) -> Result<Self, Fault> {
        Ok(Self)
    }
}

fn bridge() {
    let module = wasm(Adapter);
    block_on(module.preload()).unwrap();
    measure("warm preload", 1, || {
        u32::from(block_on(module.preload()).is_ok())
    });
    let owner = module.persistent(Policy::default());
    let bound = owner.step::<u32, u32, ()>("increment", |_, x| Ok(x + 1));
    measure("persistent binding", 2, || {
        block_on(bound(black_box(1))).unwrap()
    });
    let echo = owner.step::<Vec<u8>, Vec<u8>, ()>("echo", |_, bytes| Ok(bytes));
    let ctx = Context::with_capture((), Capture::None);
    let mut bytes = vec![7; 65536];
    measure("64 KiB binding none", 7, || {
        let input = black_box(std::mem::take(&mut bytes));
        bytes = black_box(block_on(echo.run_with(&ctx, input)).unwrap());
        u32::from(bytes[0])
    });
    block_on(owner.close()).unwrap();
}

fn workers() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    let owner = parallel(worker(step(inc)).count(2))
        .split(|h, n: u32| (0..n).map(|v| h.job(v)).collect::<Vec<_>>())
        .join(|values| values.into_iter().sum::<u32>())
        .persistent(Policy::default());
    runtime.block_on(owner.ready()).unwrap();
    let batch = owner.step();
    measure("8 jobs on 2 warm workers", 36, || {
        runtime.block_on(batch(black_box(8))).unwrap()
    });
    runtime.block_on(owner.close()).unwrap();
}

fn main() {
    if let Some(label) = std::env::args().nth(1) {
        if label.starts_with("adoption ") || label.starts_with("manual Arc ") {
            return shared_workloads(&label);
        }
        if ["readers", "editors", "validators", "cleanup"]
            .iter()
            .any(|kind| label.contains(kind))
        {
            let capture = match label.split_whitespace().last() {
                Some("outputs") => Capture::Outputs,
                Some("all") => Capture::All,
                Some("none") => Capture::None,
                _ => panic!("unknown policy {label}"),
            };
            return readers_and_editors(&label, capture);
        }
        let (policy, size) = match label.as_str() {
            "isolated 64 KiB none" => (Capture::None, 65536),
            "isolated 64 KiB outputs" => (Capture::Outputs, 65536),
            "isolated 64 KiB all" => (Capture::All, 65536),
            "isolated 16 KiB all" => (Capture::All, 16384),
            "isolated 256 KiB all" => (Capture::All, 262144),
            _ => panic!("unknown workload {label}"),
        };
        return isolated_payload(policy, &label, size);
    }
    payloads();
    pipelines();
    bridge();
    workers();
    for (capture, label) in [
        (Capture::None, "none"),
        (Capture::Outputs, "outputs"),
        (Capture::All, "all"),
    ] {
        for kind in [
            "readers",
            "editors",
            "validators",
            "cleanup",
            "nested readers",
        ] {
            readers_and_editors(&format!("64 KiB {kind} {label}"), capture);
        }
    }
}
