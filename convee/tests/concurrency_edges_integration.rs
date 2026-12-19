#![cfg(feature = "tokio")]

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
async fn clones_share_only_explicit_budgets_and_new_definitions_are_independent() {
    for shared in [false, true] {
        let gate = Arc::new(Notify::new());
        let runs = Arc::new(AtomicUsize::new(0));
        let (wait, entered) = (gate.clone(), runs.clone());
        let target = async_step(move |pause: bool| {
            let (wait, entered) = (wait.clone(), entered.clone());
            async move {
                entered.fetch_add(1, SeqCst);
                if pause {
                    wait.notified().await;
                }
                Ok::<_, ()>(pause)
            }
        });
        let make = || {
            let b = concurrent(target.clone()).max_pending(1).concurrency(1);
            let b = if shared {
                b.capacity_scope(CapacityScope::Shared)
            } else {
                b
            };
            b.split(|w, pause| w.job(pause)).join(|x| x)
        };
        let a = make();
        let b = a.clone();
        let c = make();
        let first = tokio::spawn(a(true));
        tokio::time::timeout(LIMIT, async {
            while runs.load(SeqCst) == 0 {
                tokio::task::yield_now().await;
            }
            let second = b(false).await;
            if shared {
                assert_eq!(second.unwrap_err().domain().unwrap().code, "CNC_CAPACITY");
            } else {
                assert!(!second.unwrap());
            }
            assert!(!c(false).await.unwrap());
        })
        .await
        .unwrap();
        assert_eq!(runs.load(SeqCst), if shared { 2 } else { 3 });
        gate.notify_one();
        assert!(first.await.unwrap().unwrap());
        assert!(!b(false).await.unwrap());
    }
}

#[tokio::test]
async fn cancelled_waiter_leaves_the_fifo_and_reopens_exactly_its_own_slot() {
    let calls = Arc::new(Mutex::new(vec![]));
    let gate = Arc::new(Notify::new());
    let (observed, wait) = (calls.clone(), gate.clone());
    let target = async_step(move |n: u8| {
        let (observed, wait) = (observed.clone(), wait.clone());
        async move {
            observed.lock().unwrap().push(n);
            if n == 1 {
                wait.notified().await;
            }
            Ok::<_, ()>(n)
        }
    });
    // Drive these four futures by hand so cancellation lands between
    // reservations independently of executor task scheduling.
    let work = concurrent(target)
        .capacity_scope(CapacityScope::Shared)
        .concurrency(1)
        .max_pending(3)
        .supervision(false)
        .split(|w, n| w.job(n))
        .join(|v| v);
    let ctx = Context::new(());
    let mut first = work(1);
    let mut second = work.run_with(&ctx, 2);
    let mut third = work(3);
    for call in [&mut first, &mut second, &mut third] {
        assert!(futures::poll!(call).is_pending());
    }
    assert_eq!(
        work(4).await.unwrap_err().domain().unwrap().code,
        "CNC_CAPACITY"
    );
    ctx.cancellation().cancel();
    assert_eq!(
        second.await.unwrap_err().domain().unwrap().code,
        "CNC_ABORTED"
    );
    assert_eq!(*calls.lock().unwrap(), [1]);
    let mut fourth = work(4);
    assert!(futures::poll!(&mut fourth).is_pending());
    gate.notify_one();
    assert_eq!(first.await.unwrap(), 1);
    assert_eq!(third.await.unwrap(), 3);
    assert_eq!(fourth.await.unwrap(), 4);
    assert_eq!(*calls.lock().unwrap(), [1, 3, 4]);
}

#[tokio::test]
async fn sibling_signals_are_shared_within_one_call_and_isolated_from_the_next() {
    let work = concurrent((
        task(step(|s: Cancellation| s)).named("signal"),
        task(step(|s: Cancellation| s)).named("tasks"),
    ))
    .split(|(a, b), _: ()| (a.job(a.signal()), b.job(b.signal())))
    .join(|pair| pair);
    let parent = Context::new(());
    let (a, b) = work.run_with(&parent, ()).await.unwrap();
    let (x, y) = work.run_with(&parent, ()).await.unwrap();
    a.cancel();
    assert!(b.check().is_err());
    assert!(x.check().is_ok());
    assert!(parent.check_cancelled().is_ok());
    parent.cancellation().cancel();
    assert!(y.check().is_err());
    let (later, _) = work(()).await.unwrap();
    assert!(later.check().is_ok());
}

#[tokio::test]
async fn cancelling_one_run_drains_active_work_skips_its_queue_and_leaves_siblings_live() {
    let started = Arc::new(Mutex::new(Vec::new()));
    let finalized = Arc::new(AtomicUsize::new(0));
    let wait = Arc::new(Notify::new());
    let (calls, ends, gate) = (started.clone(), finalized.clone(), wait.clone());
    let task = async_step_with(move |n: usize, ctx: Context| {
        let (calls, gate) = (calls.clone(), gate.clone());
        async move {
            calls.lock().unwrap().push((n, ctx.cancellation().clone()));
            if !n.is_multiple_of(2) {
                gate.notified().await;
            }
            ctx.check_cancelled()?;
            Ok::<_, convee::Cancelled>(n)
        }
    })
    .with_plugin(plugin().on_finally(move || {
        ends.fetch_add(1, SeqCst);
    }));
    let batch = concurrent(task)
        .concurrency(1)
        .split(|group, n: usize| [group.job(n), group.job(n + 1)])
        .join(|rows| rows);
    let parent = Context::new(());
    let first = tokio::spawn(batch.run_with(&parent, 1));
    let second = tokio::spawn(batch(3));
    tokio::time::timeout(LIMIT, async {
        while started.lock().unwrap().len() < 2 {
            tokio::task::yield_now().await;
        }
        parent.cancellation().cancel();
        {
            let mut items = started.lock().unwrap();
            items.sort_by_key(|row| row.0);
            assert_eq!((items[0].0, items[1].0), (1, 3));
            assert!(items[0].1.check().is_err());
            assert!(items[1].1.check().is_ok());
        }
        assert!(!first.is_finished());
        assert_eq!(finalized.load(SeqCst), 0);
        wait.notify_waiters();
        let err = first.await.unwrap().unwrap_err();
        assert_eq!(err.domain().unwrap().code, "CNC_ABORTED");
        assert_eq!(second.await.unwrap().unwrap(), [3, 4]);
    })
    .await
    .unwrap();
    assert_eq!(finalized.load(SeqCst), 3);
    let log = started.lock().unwrap();
    assert_eq!(log.iter().map(|p| p.0).collect::<Vec<_>>(), [1, 3, 4]);
}

#[tokio::test]
async fn pre_cancelled_calls_recover_and_finalize_without_split_or_join() {
    let cleanup = Arc::new(AtomicUsize::new(0));
    let ends = cleanup.clone();
    let run = concurrent(step(|v: u8| v))
        .split(|w, n: u8| {
            assert_eq!(n, 1, "a cancelled invocation ran split");
            w.job(n)
        })
        .join(|n| n + 10)
        .with_plugin(
            plugin()
                .recover(|err: BatchError| {
                    assert_eq!(err.code, "CNC_ABORTED");
                    42u8
                })
                .on_finally(move || {
                    ends.fetch_add(1, SeqCst);
                }),
        );
    let context = Context::new(());
    context.cancellation().cancel();
    assert_eq!(run.run_with(&context, 0).await.unwrap(), 42);
    assert_eq!(cleanup.load(SeqCst), 1);
    assert_eq!(run(1).await.unwrap(), 11);
    assert_eq!(cleanup.load(SeqCst), 2);
}

#[tokio::test]
async fn split_is_inert_and_shared_data_has_an_explicit_identity() {
    type JobData = (Arc<Vec<u8>>, Arc<fn(usize) -> usize>);
    let hits = Arc::new(AtomicUsize::new(0));
    let count = hits.clone();
    let target = step(move |(bytes, f): JobData| {
        count.fetch_add(1, SeqCst);
        let value = f(bytes.len());
        (bytes, f, value)
    });
    let pause = Arc::new(Notify::new());
    let gate = pause.clone();
    let flow = concurrent((task(target).named("__proto__"), step(|n: u8| n + 1)))
        .supervision(false)
        .split_async(move |(a, b), input: JobData| {
            let gate = gate.clone();
            async move {
                let same = a.job(input);
                gate.notified().await;
                Ok(([same.clone(), same], b.job(2)))
            }
        })
        .join(|out| out);
    let input: JobData = (Arc::new(vec![0, 1, 2]), Arc::new(|n| n * 10));
    let mut call = flow(input.clone());
    assert!(futures::poll!(&mut call).is_pending());
    assert_eq!(hits.load(SeqCst), 0);
    pause.notify_one();
    let (pairs, n) = call.await.unwrap();
    for (bytes, f, value) in pairs {
        assert!(Arc::ptr_eq(&bytes, &input.0));
        assert!(Arc::ptr_eq(&f, &input.1));
        assert_eq!(value, 30);
    }
    assert_eq!(n, 3);
    assert_eq!(hits.load(SeqCst), 2);
}

#[tokio::test]
async fn a_failed_job_keeps_both_causes_through_aggregate_recovery() {
    let body = Arc::new("body".to_owned());
    let cleanup = Arc::new("release".to_owned());
    let (cause, disposal) = (body.clone(), cleanup.clone());
    let child = try_step(move |i: usize| Err::<usize, _>((i, cause.clone())))
        .as_async()
        .with_plugin(plugin().async_finally(move |_: Context| {
            let disposal = disposal.clone();
            async move {
                tokio::task::yield_now().await;
                Err(disposal)
            }
        }));
    let batch = concurrent(child)
        .split(|t, _: ()| [t.job(0), t.job(1)])
        .join(|_| -> usize { panic!("no join on failed all-mode jobs") });
    let recover = plugin().recover(move |error: BatchError| {
        assert_eq!(error.code, "CNC_BATCH");
        for (i, item) in error.failures.iter().enumerate() {
            assert_eq!(item.path, [i]);
            assert_eq!(item.code, "RT_000");
            let child = item.downcast::<(usize, Arc<String>)>().unwrap();
            let (index, source) = child.domain().unwrap();
            assert_eq!(*index, i);
            assert!(Arc::ptr_eq(source, &body));
            assert_eq!(child.cleanup.len(), 1);
            let release = child.cleanup[0].cause::<Arc<String>>().unwrap();
            assert!(Arc::ptr_eq(release, &cleanup));
        }
        error.failures.len()
    });
    let tags = Arc::new(AtomicUsize::new(0));
    let seen = tags.clone();
    let scoped =
        batch
            .with_plugin(recover)
            .with_plugin(plugin().on_output(|n: usize| n * 10).on_finally(move || {
                seen.fetch_add(1, SeqCst);
            }));
    assert_eq!(pipe(scoped)(()).await.unwrap(), 20);
    assert_eq!(
        batch(())
            .await
            .unwrap_err()
            .domain()
            .unwrap()
            .failures
            .len(),
        2
    );
    assert_eq!(tags.load(SeqCst), 1);
}

#[tokio::test]
async fn failed_input_and_output_keep_the_slot_through_async_cleanup() {
    for input in [true, false] {
        let log = Arc::new(Mutex::new(vec![]));
        let gate = Arc::new(Notify::new());
        let (before, execute, after, finish) = (log.clone(), log.clone(), log.clone(), log.clone());
        let hold = gate.clone();
        let target = async_step(move |n: u8| {
            execute.lock().unwrap().push((n, Phase::Run));
            std::future::ready(Ok::<_, ()>(n))
        })
        .with_plugin(
            plugin()
                .try_input(move |n: u8| {
                    before.lock().unwrap().push((n, Phase::Input));
                    if n == 1 && input { Err("in") } else { Ok(n) }
                })
                .try_output(move |n: u8| {
                    after.lock().unwrap().push((n, Phase::Output));
                    if n == 1 { Err("out") } else { Ok(n) }
                })
                .async_finally(move |_: Context| {
                    let (finish, hold) = (finish.clone(), hold.clone());
                    async move {
                        let n = finish.lock().unwrap().last().unwrap().0;
                        if n == 1 {
                            hold.notified().await;
                        }
                        finish.lock().unwrap().push((n, Phase::Finally));
                        Ok::<_, ()>(())
                    }
                }),
        );
        let work = concurrent(target)
            .collect()
            .supervision(false)
            .concurrency(1)
            .split(|w, _: ()| [w.job(1), w.job(2)])
            .join(|rows| rows);
        let mut active = work(());
        assert!(futures::poll!(&mut active).is_pending());
        assert!(log.lock().unwrap().iter().all(|(n, _)| *n == 1));
        gate.notify_one();
        let [first, second] = active.await.unwrap();
        let failure = first.unwrap_err();
        let phase = if input { Phase::Input } else { Phase::Output };
        assert_eq!(failure.error.trace[0].phase, phase);
        assert_eq!(second.unwrap(), 2);
        let log = log.lock().unwrap();
        let split = log.iter().position(|(n, _)| *n == 2).unwrap();
        assert_eq!(log[split - 1], (1, Phase::Finally));
        assert_eq!(
            &log[split..],
            &[
                (2, Phase::Input),
                (2, Phase::Run),
                (2, Phase::Output),
                (2, Phase::Finally),
            ]
        );
    }
}

#[tokio::test(start_paused = true)]
async fn deadline_during_split_job_or_join_drains_even_non_cooperative_work() {
    for wait in 0..3 {
        let trace = Arc::new(Mutex::new(vec![]));
        let seen = trace.clone();
        let phase = move |i| {
            let seen = seen.clone();
            async move {
                seen.lock().unwrap().push(i);
                if wait == i {
                    tokio::time::sleep(Duration::from_secs(8)).await;
                    seen.lock().unwrap().push(8);
                }
            }
        };
        let (before, body, after, cleanup) = (phase.clone(), phase.clone(), phase, trace.clone());
        let target = async_step(move |_: ()| {
            let run = body(1);
            async move {
                run.await;
                Ok::<_, ()>(())
            }
        });
        let run = concurrent(target)
            .timeout(Duration::from_secs(2))
            .split_async(move |group, _: ()| {
                let run = before(0);
                async move {
                    run.await;
                    Ok(group.job(()))
                }
            })
            .join_async(move |()| {
                let run = after(2);
                async move {
                    run.await;
                    Ok(())
                }
            })
            .with_plugin(plugin().on_finally(move || {
                cleanup.lock().unwrap().push(9);
            }));
        let error = run(()).await.unwrap_err();
        assert_eq!(error.domain().unwrap().code, "CNC_TIMEOUT");
        let mut expected: Vec<_> = (0..=wait).collect();
        expected.extend([8, 9]);
        assert_eq!(*trace.lock().unwrap(), expected);
    }
}
