//! Exercise nested splits, repeated descriptors, failures, state and teardown
//! in the real Deno and Rust executors using an independent result oracle.
use convee::prelude::*;
use std::fmt::Write;

const INDEX: [[usize; 2]; 4] = [[1, 0], [3, 2], [5, 4], [0, 5]];

fn plan<T: Clone>(mask: u8, mut job: impl FnMut((u8, bool)) -> T) -> [[T; 2]; 4] {
    let jobs: [T; 6] = std::array::from_fn(|index| job((index as u8, mask & (1 << index) != 0)));
    INDEX.map(|row| row.map(|i| jobs[i].clone()))
}

fn encode<T>(values: impl IntoIterator<Item = T>, value: impl Fn(T) -> i32) -> String {
    values
        .into_iter()
        .map(|v| value(v).to_string())
        .collect::<Vec<_>>()
        .join(",")
}

fn expected(mask: u8, kind: &str, collect: bool) -> String {
    let leaves = INDEX.into_iter().flatten();
    let failures = leaves
        .clone()
        .filter(|index| mask & (1 << index) != 0)
        .count();
    if !collect && failures != 0 {
        format!("{kind}_BATCH,{failures}")
    } else {
        encode(leaves, |i| {
            if mask & (1 << i) != 0 {
                -1
            } else {
                i as i32 + 1
            }
        })
    }
}

fn compare(
    rows: &mut String,
    kind: &str,
    collect: bool,
    mask: u8,
    result: Outcome<String, BatchError>,
) {
    let mode = if collect { "collect" } else { "all" };
    let actual = result.unwrap_or_else(|error| {
        assert!(error.cleanup.is_empty());
        let error = error.domain().unwrap();
        let failed = INDEX
            .into_iter()
            .flatten()
            .enumerate()
            .filter(|(_, index)| mask & (1 << index) != 0)
            .map(|(i, _)| vec![i / 2, i % 2])
            .collect::<Vec<_>>();
        let paths = error
            .failures
            .iter()
            .map(|e| e.path.clone())
            .collect::<Vec<_>>();
        assert_eq!(paths, failed);
        format!("{},{}", error.code, error.failures.len())
    });
    assert_eq!(actual, expected(mask, kind, collect));
    writeln!(rows, "{mode}|{kind}|{mask}|{actual}").unwrap();
}

#[tokio::test]
async fn jobs_and_owners_match_typescript_for_all_failure_subsets() {
    let mut rows = String::new();
    let unit = try_step(|(n, fail): (u8, bool)| if fail { Err(n) } else { Ok(i32::from(n)) })
        .with_plugin(plugin().on_output(|n: i32| n + 1));
    let local = concurrent(task(unit.clone()).concurrency(2))
        .split(|group, mask: u8| plan(mask, |v| group.job(v)))
        .join(|rows| encode(rows.into_iter().flatten(), |n| n));
    let remote = parallel(worker(unit.clone()).count(2))
        .split(|group, mask: u8| plan(mask, |v| group.job(v)))
        .join(|rows| encode(rows.into_iter().flatten(), |n| n))
        .persistent(Policy::default());
    remote.ready().await.unwrap();
    for mask in 0..64 {
        compare(&mut rows, "CNC", false, mask, local(mask).await);
    }
    let call = remote.step();
    for mask in 0..64 {
        compare(&mut rows, "WRK", false, mask, call(mask).await);
    }
    remote.dispose().await.unwrap();

    let local = concurrent(task(unit.clone()).concurrency(2))
        .collect()
        .split(|group, mask: u8| plan(mask, |v| group.job(v)))
        .join(|rows| encode(rows.into_iter().flatten(), |n| n.unwrap_or(-1)));
    let remote = parallel(worker(unit).count(2))
        .collect()
        .split(|group, mask: u8| plan(mask, |v| group.job(v)))
        .join(|rows| encode(rows.into_iter().flatten(), |n| n.unwrap_or(-1)))
        .persistent(Policy::default());
    remote.ready().await.unwrap();
    for mask in 0..64 {
        compare(&mut rows, "CNC", true, mask, local(mask).await);
    }
    let call = remote.step();
    for mask in 0..64 {
        compare(&mut rows, "WRK", true, mask, call(mask).await);
    }
    remote.dispose().await.unwrap();

    let counter = worker_with(|| {
        let mut count = 0;
        Ok::<_, ()>(move |(): (), _: &Context| {
            count += 1;
            Ok::<_, ()>(count)
        })
    });
    let fresh = parallel(counter)
        .split(|g, (): ()| [g.job(())])
        .join(|[n]| n);
    let owner = fresh
        .clone()
        .persistent(Policy::default().reopen_on_use(true));
    let count = owner.step();
    let calls = [
        fresh(()).await.unwrap(),
        fresh(()).await.unwrap(),
        count(()).await.unwrap(),
        count(()).await.unwrap(),
        {
            owner.close().await.unwrap();
            count(()).await.unwrap()
        },
    ];
    owner.dispose().await.unwrap();
    assert_eq!(calls, [1, 1, 1, 2, 1]);
    writeln!(rows, "state|{}", encode(calls, |n| n)).unwrap();
    let reference =
        std::fs::read_to_string("../../examples/document/generated/batches.txt").unwrap();
    assert_eq!(rows, reference);
}
