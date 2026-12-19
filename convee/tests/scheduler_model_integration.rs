#![cfg(feature = "tokio")]
//! Deterministic counterparts of the TypeScript scheduling and shape models.
use convee::prelude::*;
use std::{
    collections::BTreeSet,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering::SeqCst},
    },
    time::Duration,
};
use tokio::sync::{Notify, Semaphore};

const LIMIT: Duration = Duration::from_secs(10);

#[tokio::test]
async fn one_completion_opens_exactly_one_of_two_group_slots() {
    let starts = Arc::new(Mutex::new(Vec::new()));
    let signal = Arc::new(Semaphore::new(0));
    let release = Arc::new(Semaphore::new(0));
    let seen = starts.clone();
    let announced = signal.clone();
    let finish = release.clone();
    let limited = async_step(move |id: usize| {
        let gate = finish.clone();
        seen.lock().unwrap().push(id);
        announced.add_permits(1);
        async move {
            gate.acquire().await.unwrap().forget();
            Ok::<_, ()>(id)
        }
    });
    let batch = concurrent(task(limited).concurrency(2))
        .concurrency(4)
        .split(|t, _: ()| [0, 1, 2, 3].map(|n| t.job(n)))
        .join(|v| v);
    let run = batch.start(&Context::new(()), ());
    tokio::time::timeout(LIMIT, async {
        signal.acquire_many(2).await.unwrap().forget();
        assert_eq!(*starts.lock().unwrap(), [0, 1]);
        release.add_permits(1);
        signal.acquire().await.unwrap().forget();
        assert_eq!(*starts.lock().unwrap(), [0, 1, 2]);
        release.add_permits(3);
        assert_eq!(run.await.unwrap(), [0, 1, 2, 3]);
    })
    .await
    .unwrap();
}

#[derive(Default)]
struct Meter {
    started: BTreeSet<usize>,
    finalized: usize,
    running: [usize; 2],
    peak: [usize; 2],
    total_peak: usize,
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sixty_four_shared_calls_collect_all_192_jobs_once_with_independent_limits() {
    let meter = Arc::new(Mutex::new(Meter::default()));
    let make = |group: usize| {
        let checked = meter.clone();
        let ends = meter.clone();
        let work = async_step(move |id: usize| {
            let counts = checked.clone();
            async move {
                {
                    let mut m = counts.lock().unwrap();
                    assert!(m.started.insert(id));
                    m.running[group] += 1;
                    m.peak[group] = m.peak[group].max(m.running[group]);
                    m.total_peak = m.total_peak.max(m.running.iter().sum());
                }
                for _ in 0..=id % 5 {
                    tokio::task::yield_now().await;
                }
                counts.lock().unwrap().running[group] -= 1;
                if id.is_multiple_of(11) {
                    Err(format!("failed:{id}"))
                } else {
                    Ok(id * 2)
                }
            }
        });
        task(work.with_plugin(plugin().async_finally(move |_: Context| {
            let counts = ends.clone();
            async move {
                tokio::task::yield_now().await;
                counts.lock().unwrap().finalized += 1;
                Ok::<_, ()>(())
            }
        })))
        .concurrency(group + 1)
    };
    let unit = concurrent((make(0), make(1)))
        .capacity_scope(CapacityScope::Shared)
        .concurrency(3)
        .max_pending(256)
        .collect()
        .split(|(odd, even), batch: usize| {
            [0, 1, 2].map(|offset| {
                let id = batch * 3 + offset;
                if id % 2 == 1 {
                    odd.job(id)
                } else {
                    even.job(id)
                }
            })
        })
        .join(|values| values);
    let calls = (0..64).map(|i| unit.start(&Context::new(()), i));
    let results = tokio::time::timeout(LIMIT, futures::future::join_all(calls))
        .await
        .unwrap();
    for (id, value) in results.into_iter().flat_map(Result::unwrap).enumerate() {
        if id.is_multiple_of(11) {
            let failure = value.unwrap_err();
            assert_eq!(failure.error.domain(), Some(&format!("failed:{id}")));
            assert_eq!(failure.path, [id % 3]);
        } else {
            assert_eq!(value.unwrap(), id * 2);
        }
    }
    let m = meter.lock().unwrap();
    assert_eq!(m.started, (0..192).collect());
    assert_eq!(m.finalized, 192);
    assert_eq!(m.running, [0, 0]);
    assert!(m.total_peak <= 3 && m.peak[0] <= 1 && m.peak[1] <= 2);
}

#[tokio::test]
async fn repeated_descriptors_keep_logical_paths_when_four_jobs_finish_backwards() {
    for collect in [false, true] {
        let entered = Arc::new(Semaphore::new(0));
        let finished = Arc::new(Notify::new());
        let gates = Arc::new([const { Notify::const_new() }; 4]);
        let terminal = Arc::new(Mutex::new(Vec::new()));
        let joins = Arc::new(AtomicUsize::new(0));
        let count = AtomicUsize::new(0);
        let errors = [
            Arc::new(String::from("first")),
            Arc::new(String::from("last")),
        ];
        let launch = entered.clone();
        let exits = terminal.clone();
        let signals = gates.clone();
        let done = finished.clone();
        let causes = errors.clone();
        let body = async_step(move |_: ()| {
            let index = count.fetch_add(1, SeqCst);
            let gate = signals.clone();
            let ended = exits.clone();
            let ack = done.clone();
            let causes = causes.clone();
            launch.add_permits(1);
            async move {
                gate[index].notified().await;
                ended.lock().unwrap().push(index);
                ack.notify_one();
                match index {
                    0 => Err(causes[0].clone()),
                    3 => Err(causes[1].clone()),
                    _ => Ok(index + 10),
                }
            }
        });
        let release = async {
            entered.acquire_many(4).await.unwrap().forget();
            for i in (0..4).rev() {
                gates[i].notify_one();
                finished.notified().await;
            }
        };
        let visits = joins.clone();
        let run = async {
            macro_rules! plan {
                ($mode:expr) => {
                    $mode
                        .split(|w, _: ()| {
                            let repeated = w.job(());
                            (
                                [repeated.clone(); 0],
                                (repeated.clone(), [w.job(()), repeated]),
                                w.job(()),
                            )
                        })
                        .join(move |tree| {
                            visits.fetch_add(1, SeqCst);
                            tree
                        })
                };
            }
            if collect {
                let result = plan!(concurrent(body).collect())(()).await.unwrap();
                let ([], (first, [a, b]), last) = result;
                assert_eq!((a.unwrap(), b.unwrap()), (11, 12));
                for (value, error, path) in [
                    (first, &errors[0], vec![1, 0]),
                    (last, &errors[1], vec![2]),
                ] {
                    let rejection = value.unwrap_err();
                    assert!(Arc::ptr_eq(rejection.error.domain().unwrap(), error));
                    assert_eq!(rejection.path, path);
                }
            } else {
                let error = plan!(concurrent(body))(()).await.unwrap_err();
                let failures = &error.domain().unwrap().failures;
                assert_eq!(failures.len(), 2);
                assert_eq!(failures[0].path, [1, 0]);
                assert_eq!(failures[1].path, [2]);
                for (failure, cause) in failures.iter().zip(&errors) {
                    let actual = failure.downcast::<Arc<String>>().unwrap().domain().unwrap();
                    assert!(Arc::ptr_eq(actual, cause));
                }
            }
        };
        tokio::time::timeout(LIMIT, async { tokio::join!(release, run) })
            .await
            .unwrap();

        assert_eq!(joins.load(SeqCst), usize::from(collect));
        assert_eq!(*terminal.lock().unwrap(), [3, 2, 1, 0]);
    }
}
