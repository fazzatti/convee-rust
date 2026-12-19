//! Mirror the 16 workloads in the pinned TypeScript runtime benchmark.
//! Keep setup and validation outside samples. No wall-clock threshold controls CI.
use convee::prelude::*;
use serde_json::{Value, json};
use std::{fs, hint::black_box, path::Path, time::Instant};

const SAMPLES: usize = 15;
const TARGET_NS: u128 = 5_000_000;

fn increment(x: u32) -> u32 {
    x + 1
}

fn measure(name: &str, expected: u32, mut batch: impl FnMut(usize) -> u32) -> Value {
    assert_eq!(batch(1), expected, "{name}");
    let mut iterations = 64;
    loop {
        let start = Instant::now();
        black_box(batch(iterations));
        if start.elapsed().as_nanos() >= TARGET_NS || iterations >= 1 << 23 {
            break;
        }
        iterations *= 2;
    }
    let mut samples = Vec::with_capacity(SAMPLES);
    for _ in 0..SAMPLES {
        let start = Instant::now();
        let actual = batch(iterations);
        let elapsed = start.elapsed();
        assert_eq!(actual, expected);
        samples.push(elapsed.as_nanos() as f64 / iterations as f64);
    }
    let mut sorted = samples.clone();
    sorted.sort_by(f64::total_cmp);
    let median = sorted[SAMPLES / 2];
    println!("{name}: {median:.2} ns/op");
    json!({
        "name": name, "iterations": iterations, "samplesNs": samples,
        "medianNs": median, "minNs": sorted[0], "maxNs": sorted[SAMPLES - 1]
    })
}

fn sync_case(name: &str, expected: u32, run: impl Fn(u32) -> u32) -> Value {
    measure(name, expected, |times| {
        let mut output = 0;
        for _ in 0..times {
            output = black_box(run(black_box(1)));
        }
        output
    })
}

fn async_case<F: Future<Output = u32>>(name: &str, expected: u32, run: impl Fn(u32) -> F) -> Value {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    measure(name, expected, |times| {
        runtime.block_on(async {
            let mut output = 0;
            for _ in 0..times {
                output = black_box(run(black_box(1)).await);
            }
            output
        })
    })
}

fn main() {
    let mut rows = vec![sync_case("direct callback baseline", 2, increment)];
    for (capture, label) in [
        (Capture::None, "none"),
        (Capture::Outputs, "outputs"),
        (Capture::All, "all"),
    ] {
        macro_rules! hooks {
            ($unit:expr, $n:literal) => {{
                let unit = $unit;
                let ctx = Context::with_capture((), capture);
                assert_eq!(unit.plugins().len(), $n);
                let name = format!("sync step: capture={label}, hooks={}", $n);
                rows.push(sync_case(&name, 2 + $n, |v| {
                    unit.run_with(&ctx, v).unwrap()
                }));
            }};
        }
        macro_rules! five {
            ($unit:expr) => {
                $unit
                    .with_plugin(plugin().on_output(increment))
                    .with_plugin(plugin().on_output(increment))
                    .with_plugin(plugin().on_output(increment))
                    .with_plugin(plugin().on_output(increment))
                    .with_plugin(plugin().on_output(increment))
            };
        }
        hooks!(step(increment), 0);
        hooks!(
            step(increment).with_plugin(plugin().on_output(increment)),
            1
        );
        hooks!(five!(step(increment)), 5);
        hooks!(five!(five!(five!(five!(step(increment))))), 20);
    }
    let unit = step(increment).as_async();
    rows.push(async_case("async step fresh context", 2, |v| {
        let result = unit(v);
        async move { result.await.unwrap() }
    }));
    let ten = chain!(
        step(increment),
        step(increment),
        step(increment),
        step(increment),
        step(increment),
        step(increment),
        step(increment),
        step(increment),
        step(increment),
        step(increment),
    );
    rows.push(sync_case("ten sync raw steps", 11, |v| ten(v).unwrap()));
    let nested = pipe(pipe(pipe(step(increment).as_async())));
    rows.push(async_case("three nested async pipes", 2, |v| {
        let result = nested(v);
        async move { result.await.unwrap() }
    }));
    assert_eq!(rows.len(), 16);
    let report = json!({
        "arch": std::env::consts::ARCH, "os": std::env::consts::OS,
        "version": env!("CARGO_PKG_VERSION"), "benches": rows
    });
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("../target");
    fs::create_dir_all(&directory).unwrap();
    fs::write(
        directory.join("bench.json"),
        serde_json::to_vec_pretty(&report).unwrap(),
    )
    .unwrap();
}
