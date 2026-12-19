#![cfg(all(feature = "parallel", feature = "tokio"))]

use convee::prelude::*;
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering::SeqCst},
    },
    time::Duration,
};
use tokio::sync::Notify;

const LIMIT: Duration = Duration::from_secs(10);

#[tokio::test]
async fn direct_jobs_have_the_same_four_call_paths_and_aggregate_order() {
    let operation = try_step(|n: i32| if n < 0 { Err(n) } else { Ok(n + 1) });
    macro_rules! check {
        ($builder:expr, $code:literal) => {{
            let unit = $builder
                .split(|w, values: Vec<i32>| {
                    values.into_iter().map(|v| w.job(v)).collect::<Vec<_>>()
                })
                .join(|values| values);
            assert_eq!(unit(vec![]).await.unwrap(), Vec::<i32>::new());
            assert_eq!(unit.run(vec![2, 5]).await.unwrap(), [3, 6]);
            let ctx = Context::new(());
            assert_eq!(unit.run_with(&ctx, vec![5, 2]).await.unwrap(), [6, 3]);
            let flow = pipe(unit.clone()).then(step(|v: Vec<i32>| format!("{},{}", v[0], v[1])));
            assert_eq!(flow(vec![2, 5]).await.unwrap(), "3,6");
            let error = unit(vec![-1, 0, -3]).await.unwrap_err();
            let batch = error.domain().unwrap();
            assert_eq!(batch.code, $code);
            assert_eq!(batch.failures.len(), 2);
            assert_eq!(batch.failures[0].path, [0]);
            assert_eq!(batch.failures[1].path, [2]);
        }};
    }
    check!(concurrent(operation.clone()), "CNC_BATCH");
    check!(parallel(worker(operation).count(2)), "WRK_BATCH");
}

#[tokio::test]
async fn both_executors_recover_batch_failures_but_never_own_input_failures() {
    for phase in ["input", "split", "capacity", "join"] {
        let calls = Arc::new(AtomicUsize::new(0));
        let started = calls.clone();
        let child = step(move |x: u8| {
            started.fetch_add(1, SeqCst);
            x + 1
        });
        macro_rules! check {
            ($builder:expr, $capacity:literal) => {{
                let before = calls.load(SeqCst);
                let ends = Arc::new(AtomicUsize::new(0));
                let ended = ends.clone();
                let op = $builder
                    .max_pending(1)
                    .try_split(move |w, n: u8| match phase {
                        "split" => Err(BatchError::new("SPLIT", "invalid split")),
                        "capacity" => Ok(vec![w.job(n), w.job(n)]),
                        _ => Ok(vec![w.job(n)]),
                    })
                    .try_join(move |values| {
                        if phase == "join" {
                            Err(BatchError::new("JOIN", "invalid join"))
                        } else {
                            Ok(values[0])
                        }
                    })
                    .with_plugin(plugin().try_input(move |n: u8| {
                        if phase == "input" { Err("gate") } else { Ok(n) }
                    }))
                    .with_plugin(
                        plugin()
                            .recover(move |e: BatchError| {
                                assert_eq!(
                                    e.code,
                                    match phase {
                                        "split" => "SPLIT",
                                        "capacity" => $capacity,
                                        "join" => "JOIN",
                                        _ => panic!("input entered body recovery"),
                                    }
                                );
                                7u8
                            })
                            .on_finally(move || {
                                ended.fetch_add(1, SeqCst);
                            }),
                    );
                let result = op(1).await;
                if phase == "input" {
                    assert_eq!(result.unwrap_err().trace[0].phase, Phase::Input);
                } else {
                    assert_eq!(result.unwrap(), 7);
                }
                assert_eq!(ends.load(SeqCst), 1);
                assert_eq!(calls.load(SeqCst) - before, usize::from(phase == "join"));
            }};
        }
        check!(concurrent(child.clone()), "CNC_CAPACITY");
        check!(parallel(worker(child)), "WRK_CAPACITY");
    }
}

#[tokio::test]
async fn caller_gate_failures_are_collected_without_entering_task_recovery() {
    for phase in [Phase::Input, Phase::Output, Phase::Finally] {
        let ends = Arc::new(AtomicUsize::new(0));
        let ended = ends.clone();
        let calls = Arc::new(AtomicUsize::new(0));
        let count = calls.clone();
        let target = worker(step(move |n: u8| {
            count.fetch_add(1, SeqCst);
            n
        }))
        .with_plugin(
            plugin()
                .try_input(move |n: u8| {
                    if phase == Phase::Input {
                        Err("input")
                    } else {
                        Ok(n)
                    }
                })
                .try_output(move |n: u8| {
                    if phase == Phase::Output {
                        Err("output")
                    } else {
                        Ok(n)
                    }
                })
                .try_finally(move |_: Context| {
                    if phase == Phase::Finally {
                        Err("cleanup")
                    } else {
                        Ok(())
                    }
                }),
        )
        .with_plugin(
            plugin()
                .recover(|_: WorkerError<std::convert::Infallible>| -> u8 {
                    panic!("gates must not enter body recovery")
                })
                .on_finally(move || {
                    ended.fetch_add(1, SeqCst);
                }),
        );
        let run = parallel(target)
            .collect()
            .split(|w, n: u8| [w.job(n)])
            .join(|x| x);
        let [result] = run(3).await.unwrap();
        let failed = result.unwrap_err();
        assert_eq!(failed.path, [0]);
        if phase == Phase::Finally {
            assert_eq!(failed.error.cleanup.len(), 1);
        } else {
            assert_eq!(failed.error.trace[0].phase, phase);
        }
        assert_eq!(calls.load(SeqCst), usize::from(phase != Phase::Input));
        assert_eq!(ends.load(SeqCst), 1);
    }
}

#[tokio::test]
async fn a_stale_job_rejects_even_its_valid_sibling_before_the_first_hook() {
    let hooks = Arc::new(AtomicUsize::new(0));
    let ran = hooks.clone();
    let target = worker(step(|n: u8| n)).with_plugin(plugin().on_input(move |n: u8| {
        ran.fetch_add(1, SeqCst);
        n
    }));
    let saved = Mutex::new(None);
    let run = parallel(target)
        .split(move |w, n: u8| {
            let prior = saved
                .lock()
                .unwrap()
                .get_or_insert_with(|| w.job(n))
                .clone();
            if n == 1 {
                vec![]
            } else {
                vec![w.job(n), prior]
            }
        })
        .join(|xs| xs);
    assert!(run(1).await.unwrap().is_empty());
    assert_eq!(
        run(2).await.unwrap_err().domain().unwrap().code,
        "WRK_CONFIG"
    );
    assert_eq!(hooks.load(SeqCst), 0);
}

#[tokio::test]
async fn contextual_jobs_share_thread_local_state_but_never_their_run() {
    let starts = Arc::new(AtomicUsize::new(0));
    let boot = starts.clone();
    let w = worker_with(move || {
        let mut calls = 0;
        boot.fetch_add(1, SeqCst);
        Ok::<_, ()>(move |v: u8, ctx: &Context<String>| {
            calls += 1;
            assert!(ctx.check_cancelled().is_ok());
            ctx.cancellation().cancel();
            Ok::<_, ()>((calls, v, ctx.state().clone(), ctx.capture()))
        })
    });
    let owner = parallel(w)
        .split(|w, n: u8| {
            (
                w.job(n).with_context(format!("seed-{n}"), Capture::All),
                w.job(n + 1),
            )
        })
        .join(|r| r)
        .persistent(Policy::default().reopen_on_use(true));
    let run = owner.step();
    for (n, start) in [(3, 1), (5, 3), (9, 1)] {
        if n == 9 {
            owner.close().await.unwrap();
        }
        assert_eq!(
            run(n).await.unwrap(),
            (
                (start, n, format!("seed-{n}"), Capture::All),
                (start + 1, n + 1, String::new(), Capture::None)
            )
        );
    }
    owner.dispose().await.unwrap();
    assert_eq!(starts.load(SeqCst), 2);
}

#[tokio::test]
async fn timeout_recovery_is_before_join_and_later_work_uses_one_replacement() {
    let starts = Arc::new(AtomicUsize::new(0));
    let calls = Arc::new(AtomicUsize::new(0));
    let (created, invoked) = (starts.clone(), calls.clone());
    let w = worker_with(move || {
        let thread = created.fetch_add(1, SeqCst);
        let invoked = invoked.clone();
        Ok::<_, ()>(move |n: u8, ctx: &Context| {
            invoked.fetch_add(1, SeqCst);
            if n == 0 {
                let limit = std::time::Instant::now() + LIMIT;
                while ctx.check_cancelled().is_ok() {
                    assert!(std::time::Instant::now() < limit);
                    std::thread::yield_now();
                }
            }
            Ok::<_, ()>((n, thread))
        })
    })
    .timeout(Duration::from_millis(150))
    .max_restarts(1)
    .with_plugin(plugin().recover(|e: WorkerError<()>| {
        assert!(matches!(e, WorkerError::Timeout));
        (42u8, 0usize)
    }));
    let owner = parallel(w)
        .split(|w, i: u8| [w.job(i), w.job(5)])
        .join(|[(a, first), (b, next)]| (a + b, first, next))
        .persistent(Policy::default());
    owner.ready().await.unwrap();
    assert_eq!(owner.step()(0).await.unwrap(), (47, 0, 1));
    assert_eq!(owner.step()(2).await.unwrap(), (7, 1, 1));
    assert_eq!(starts.load(SeqCst), 2);
    assert_eq!(calls.load(SeqCst), 4);
    owner.close().await.unwrap();
}

#[tokio::test]
async fn dispatch_does_not_wait_for_a_slow_warmup_sibling() {
    let launched = Arc::new(AtomicUsize::new(0));
    let created = launched.clone();
    let (resume, rx) = std::sync::mpsc::channel();
    let gate = Mutex::new(rx);
    let began = Arc::new(Notify::new());
    let blocked = began.clone();
    let w = worker_with(move || {
        let id = created.fetch_add(1, SeqCst);
        if id == 0 {
            blocked.notify_one();
            gate.lock().unwrap().recv_timeout(LIMIT).unwrap();
        }
        Ok::<_, ()>(move |v: usize, _: &Context| Ok::<_, ()>((v, id)))
    })
    .count(2);
    let owner = parallel(w)
        .split(|w, n: usize| w.job(n))
        .join(|v| v)
        .persistent(Policy::default());
    let mut warmup = Box::pin(owner.ready());
    assert!(futures::poll!(&mut warmup).is_pending());
    let mut dispatch = Box::pin(async {
        began.notified().await;
        owner.step()(8).await.unwrap()
    });
    let completed = tokio::time::timeout(Duration::from_secs(4), async {
        tokio::select! {
            result = &mut dispatch => result,
            _ = &mut warmup => panic!("warmup finished early"),
        }
    })
    .await;
    resume.send(()).unwrap();
    warmup.await.unwrap();
    assert_eq!(completed.unwrap(), (8, 1));
    assert_eq!(launched.load(SeqCst), 2);
    owner.close().await.unwrap();
}

#[tokio::test]
async fn pending_quota_covers_job_hooks_while_idle_excludes_hooks_and_join() {
    use convee::ownership::Phase as Lifecycle;
    let ends = Arc::new(AtomicUsize::new(0));
    let hooks = Arc::new(AtomicUsize::new(0));
    let (entered, gate) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
    let (joining, leave) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
    let (count, cleanup) = (hooks.clone(), ends.clone());
    let (started, blocked) = (entered.clone(), gate.clone());
    let w = worker(step(|n: u8| n * 2)).with_plugin(
        plugin()
            .on_input(move |n: u8| {
                count.fetch_add(1, SeqCst);
                n
            })
            .async_finally(move |_: Context| {
                let (started, blocked, cleanup) =
                    (started.clone(), blocked.clone(), cleanup.clone());
                async move {
                    if cleanup.fetch_add(1, SeqCst) == 0 {
                        started.notify_one();
                        blocked.notified().await;
                    }
                    Ok::<_, ()>(())
                }
            }),
    );
    let (started, blocked) = (joining.clone(), leave.clone());
    let owner = parallel(w)
        .max_pending(1)
        .split(|w, n: u8| w.job(n))
        .join_async(move |n| {
            let (started, blocked) = (started.clone(), blocked.clone());
            async move {
                if n == 2 {
                    started.notify_one();
                    blocked.notified().await;
                }
                Ok(n)
            }
        })
        .persistent(
            Policy::default()
                .idle_timeout(Duration::from_millis(20))
                .reopen_on_use(true),
        );
    let run = owner.step();
    tokio::time::timeout(LIMIT, async {
        let first = tokio::spawn(run(1));
        entered.notified().await;
        assert_eq!(
            run(2).await.unwrap_err().domain().unwrap().code,
            "WRK_CAPACITY"
        );
        assert_eq!(hooks.load(SeqCst), 1);
        tokio::time::sleep(Duration::from_millis(60)).await;
        assert_eq!(owner.status().phase, Lifecycle::Open);
        gate.notify_one();
        joining.notified().await;
        assert_eq!(run(3).await.unwrap(), 6);
        tokio::time::sleep(Duration::from_millis(60)).await;
        assert_eq!(owner.status().phase, Lifecycle::Open);
        assert_eq!(owner.status().generation, 1);
        leave.notify_one();
        assert_eq!(first.await.unwrap().unwrap(), 2);
        while owner.status().phase != Lifecycle::Dormant {
            tokio::task::yield_now().await;
        }
        assert_eq!(run(4).await.unwrap(), 8);
        assert_eq!(owner.status().generation, 2);
        assert_eq!(ends.load(SeqCst), 3);
    })
    .await
    .unwrap();
    owner.dispose().await.unwrap();
}

#[tokio::test]
async fn escaped_steps_cannot_restart_a_dropped_owner() {
    let starts = Arc::new(AtomicUsize::new(0));
    let boot = starts.clone();
    let op = parallel(worker_with(move || {
        boot.fetch_add(1, SeqCst);
        Ok::<_, ()>(|i: u8, _: &Context| Ok::<_, ()>(i))
    }))
    .split(|w, i: u8| w.job(i))
    .join(|n| n);
    for i in 1..=2 {
        let run = {
            let owner = op.clone().persistent(Policy::default().reopen_on_use(true));
            let run = owner.step();
            assert_eq!(run(8).await.unwrap(), 8);
            run
        };
        assert_eq!(
            run(9).await.unwrap_err().domain().unwrap().code,
            "WRK_CLOSED"
        );
        assert_eq!(starts.load(SeqCst), i);
    }
}

#[tokio::test]
async fn large_typed_failures_keep_their_values_bound_reports_and_leave_capacity() {
    let starts = Arc::new(AtomicUsize::new(0));
    let boot = starts.clone();
    let w = worker_with(move || {
        boot.fetch_add(1, SeqCst);
        Ok::<_, ()>(
            |n: usize, _: &Context| {
                if n == 0 { Ok(1) } else { Err("π".repeat(n)) }
            },
        )
    })
    .max_restarts(0);
    let owner = parallel(w)
        .collect()
        .split(|w, n: usize| [w.job(n), w.job(0)])
        .join(|v| v)
        .persistent(Policy::default());
    let run = owner.step();
    for size in [20_000, 1025, 1024, 2048] {
        let [bad, good] = run(size).await.unwrap();
        let bad = bad.unwrap_err();
        assert_eq!(bad.path, [0]);
        let task = bad.error.domain().unwrap().task_error().unwrap();
        assert_eq!(task.domain().unwrap().chars().count(), size);
        assert_eq!(task.report().primary.unwrap().chars().count(), 1024);
        assert_eq!(good.unwrap(), 1);
    }
    assert_eq!(starts.load(SeqCst), 1);
    owner.close().await.unwrap();
}

#[tokio::test]
async fn panicking_job_setup_is_local_and_the_next_descriptor_still_runs() {
    struct DataWithClone(bool);
    impl Clone for DataWithClone {
        fn clone(&self) -> Self {
            assert!(!self.0, "clone rejected");
            Self(false)
        }
    }
    let group = worker(step(|v: DataWithClone| !v.0));
    let direct = parallel(group.clone())
        .split(|w, ()| w.job(DataWithClone(true)))
        .join_values();
    assert!(!direct(()).await.unwrap());

    // A by-value hook with a live view requires an independent snapshot before
    // dispatch. Without the hook, the same input moves directly to the worker.
    let observe = plugin().on_input_with(|v: DataWithClone, ctx: &Context| {
        assert_eq!(ctx.current().input::<DataWithClone>().unwrap().0, v.0);
        v
    });
    let run = parallel(group.with_plugin(observe))
        .max_pending(2)
        .collect()
        .split(|w, _: ()| [w.job(DataWithClone(true)), w.job(DataWithClone(false))])
        .join(|v| v);
    for _ in 0..2 {
        let [bad, good] = run(()).await.unwrap();
        let first = bad.unwrap_err();
        assert_eq!(first.path, [0]);
        assert_eq!(first.error.runtime_cause().unwrap().code, "RT_PANIC");
        assert!(good.unwrap());
    }
}
