#![cfg(feature = "tokio")]

use convee::prelude::*;
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

#[tokio::test]
async fn iterator_jobs_and_identity_join_keep_order_and_admission_atomic() {
    let calls = Arc::new(AtomicUsize::new(0));
    let seen = calls.clone();
    let unit = step(move |n: u32| {
        seen.fetch_add(1, Ordering::SeqCst);
        n + 1
    });
    let batch = concurrent(unit)
        .concurrency(2)
        .max_pending(4)
        .split(|group, count: u32| group.jobs((0..count).rev()))
        .join_values();
    assert_eq!(batch(0).await.unwrap(), Vec::<u32>::new());
    assert_eq!(batch(4).await.unwrap(), [4, 3, 2, 1]);
    let error = batch(5).await.unwrap_err();
    assert_eq!(error.domain().unwrap().code, "CNC_CAPACITY");
    assert_eq!(calls.load(Ordering::SeqCst), 4);
}

#[tokio::test]
async fn collected_identity_join_preserves_nested_types_and_exact_failure_paths() {
    #[derive(Debug)]
    struct Odd(u8);
    let odd = try_step(|n: u8| if n & 1 == 0 { Ok(n) } else { Err(Odd(n)) });
    let batch = concurrent((odd, step(|v: &str| v.len())))
        .collect()
        .split(|(numbers, text), ()| (numbers.jobs([2, 1, 3]), text.job("rust")))
        .join_values();
    let (values, length) = batch(()).await.unwrap();
    assert_eq!(length.unwrap(), 4);
    assert_eq!(values[0].as_ref().unwrap(), &2);
    for (idx, n) in [(1, 1), (2, 3)] {
        let rejected = values[idx].as_ref().unwrap_err();
        assert_eq!(rejected.path, [0, idx]);
        assert_eq!(rejected.error.domain().unwrap().0, n);
    }
}

#[tokio::test]
async fn typed_nested_records_preserve_shape_and_share_parent_state() {
    let count = step(|s: String| s.split_whitespace().count()).named("words");
    let title = async_step(|s: String| async move {
        Ok::<_, ()>(s.lines().next().unwrap_or_default().to_owned())
    });
    let flow = concurrent((
        task(count.clone()).named("word counter").concurrency(2),
        title,
    ))
    .concurrency(3)
    .named("analysis")
    .split(|(words, title), docs: Vec<String>| {
        docs.into_iter()
            .map(|s| (words.job(s.clone()), title.job(s)))
            .collect::<Vec<_>>()
    })
    .join(|rows| rows);
    assert_eq!(flow.id().as_ref(), "analysis");
    let ctx = Context::new(());
    let out = flow
        .run_with(&ctx, vec!["Alpha\nBeta".into(), "Gamma".into()])
        .await
        .unwrap();
    assert_eq!(out, vec![(2, "Alpha".into()), (1, "Gamma".into())]);
    assert_eq!(ctx.output_of(&count).as_deref(), Some(&1));
    assert!(flow(vec![]).await.unwrap().is_empty());
    let repeated = concurrent(count)
        .split(|words, s: String| {
            let same = words.job(s);
            [same.clone(), same]
        })
        .join(|[a, b]| a + b);
    assert_eq!(repeated("A B".into()).await.unwrap(), 4);
}

#[tokio::test]
async fn all_and_collect_retain_actual_errors_in_logical_order() {
    let fail = async_step(|n: u32| async move {
        if n == 2 {
            tokio::task::yield_now().await;
        }
        if n.is_multiple_of(2) { Err(n) } else { Ok(n) }
    })
    .named("even");
    let flow = concurrent(fail.clone())
        .split(|w, i: u32| (w.job(i), vec![w.job(i + 1), w.job(i + 2)]))
        .join(|_| -> () { panic!("skipped join") });
    let e = flow(2).await.unwrap_err();
    let b = e.domain().unwrap();
    assert_eq!(b.code, "CNC_BATCH");
    assert_eq!(b.failures.len(), 2);
    assert_eq!(b.failures[0].path, [0]);
    assert_eq!(b.failures[1].path, [1, 1]);
    assert_eq!(b.failures[0].group.as_ref(), "even");
    assert_eq!(b.failures[0].downcast::<u32>().unwrap().domain(), Some(&2));
    assert!(b.failures[0].downcast::<String>().is_none());
    let collected = concurrent(fail)
        .collect()
        .split(|w, i: u32| [w.job(i), w.job(i + 1)])
        .join(|out| out);
    let [a, b] = collected(4).await.unwrap();
    assert_eq!(a.unwrap_err().error.domain(), Some(&4));
    assert_eq!(b.unwrap(), 5);
}

#[tokio::test]
async fn complete_admission_and_split_ownership() {
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let body = step(move |i: u32| {
        count.fetch_add(1, Ordering::SeqCst);
        i
    });
    let too_many = concurrent(body.clone())
        .max_pending(1)
        .split(|w, i: u32| vec![w.job(i), w.job(i)])
        .join(|v| v);
    assert_eq!(
        too_many(1).await.unwrap_err().domain().unwrap().code,
        "CNC_CAPACITY"
    );
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    let saved = Mutex::new(None);
    let stale = concurrent(body.clone())
        .split(move |w, i: u32| {
            saved
                .lock()
                .unwrap()
                .get_or_insert_with(|| w.job(i))
                .clone()
        })
        .join(|x| x);
    assert_eq!(stale(5).await.unwrap(), 5);
    assert_eq!(
        stale(6).await.unwrap_err().domain().unwrap().code,
        "CNC_CONFIG"
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let invalid = concurrent(body.clone())
        .concurrency(0)
        .split(|w, i: u32| w.job(i))
        .join(|i| i);
    assert_eq!(
        invalid(1).await.unwrap_err().domain().unwrap().code,
        "CNC_CONFIG"
    );
    let flow = concurrent(body)
        .try_split(|w, i: u32| {
            if i == 0 {
                Err(BatchError::new("INPUT", "zero"))
            } else {
                Ok(w.job(i))
            }
        })
        .try_join(|_| Err::<u32, _>(BatchError::new("OUTPUT", "bad")));
    assert_eq!(flow(0).await.unwrap_err().domain().unwrap().code, "INPUT");
    assert_eq!(flow(1).await.unwrap_err().domain().unwrap().code, "OUTPUT");
}

#[tokio::test]
async fn shared_capacity_extends_through_the_actual_finalizer() {
    let gate = Arc::new(tokio::sync::Notify::new());
    let ready = Arc::new(tokio::sync::Notify::new());
    let (wait, started) = (gate.clone(), ready.clone());
    let unit = async_step(|i: u8| async move { Ok::<_, ()>(i) }).with_plugin(
        plugin().async_finally(move |_: Context| {
            let (wait, started) = (wait.clone(), started.clone());
            async move {
                started.notify_one();
                wait.notified().await;
                Ok::<_, ()>(())
            }
        }),
    );
    let flow = concurrent(unit)
        .capacity_scope(CapacityScope::Shared)
        .max_pending(1)
        .split(|w, i: u8| w.job(i))
        .join(|v| v);
    let a = tokio::spawn(flow(1));
    ready.notified().await;
    let e = flow(2).await.unwrap_err();
    assert_eq!(e.domain().unwrap().code, "CNC_CAPACITY");
    gate.notify_one();
    assert_eq!(a.await.unwrap().unwrap(), 1);
    gate.notify_one();
    assert_eq!(flow(3).await.unwrap(), 3);
}

#[tokio::test(start_paused = true)]
async fn deadline_cancels_queued_work_first_and_drains_the_running_job() {
    let calls = Arc::new(AtomicUsize::new(0));
    let observed = calls.clone();
    let wait = async_step(move |c: Cancellation| {
        let counter = observed.clone();
        async move {
            counter.fetch_add(1, Ordering::SeqCst);
            c.cancelled().await;
            tokio::time::sleep(Duration::from_secs(1)).await;
            counter.fetch_add(1, Ordering::SeqCst);
            Ok::<_, ()>(5)
        }
    });
    let flow = concurrent(wait)
        .concurrency(1)
        .timeout(Duration::from_secs(1))
        .split(|w, _: ()| vec![w.job(w.signal()), w.job(w.signal())])
        .join(|_| 5);
    let err = flow(()).await.unwrap_err();
    assert_eq!(err.domain().unwrap().code, "CNC_TIMEOUT");
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    let ctx = Context::new(());
    ctx.cancellation().cancel();
    assert_eq!(
        flow.run_with(&ctx, ())
            .await
            .unwrap_err()
            .domain()
            .unwrap()
            .code,
        "CNC_ABORTED"
    );
}

#[test]
fn disabling_supervision_requires_no_adapter_until_a_timer_is_requested() {
    use futures::FutureExt;
    let flow = concurrent(step(|v: i32| v))
        .supervision(false)
        .split(|w, v: i32| w.job(v))
        .join(|v| v);
    let pipe = pipe(flow.clone());
    assert_eq!(pipe(1).now_or_never().unwrap().unwrap(), 1);
    let ctx = Context::new(()).with_timeout(Duration::from_secs(1));
    let error = flow.run_with(&ctx, 1).now_or_never().unwrap().unwrap_err();
    assert!(
        error
            .domain()
            .unwrap()
            .to_string()
            .starts_with("RT_EXECUTOR")
    );
}

#[tokio::test]
async fn cancellation_while_splitting_skips_all_jobs_and_join() {
    let started = Arc::new(tokio::sync::Notify::new());
    let before = started.clone();
    let ctx = Context::new(());
    let flow = concurrent(step(|_: ()| -> () { panic!("not admitted") }))
        .split_async(move |w, _: ()| {
            let before = before.clone();
            async move {
                before.notify_one();
                w.signal().cancelled().await;
                Ok(w.job(()))
            }
        })
        .join(|_| 0);
    let waiting = tokio::spawn(flow.run_with(&ctx, ()));
    started.notified().await;
    ctx.cancellation().cancel();
    assert_eq!(
        waiting.await.unwrap().unwrap_err().domain().unwrap().code,
        "CNC_ABORTED"
    );
    let cancelled = concurrent(step(|x: i32| x))
        .split(|w, i: i32| {
            w.signal().cancel();
            w.job(i)
        })
        .join(|v| v);
    assert_eq!(
        cancelled(1).await.unwrap_err().domain().unwrap().code,
        "CNC_ABORTED"
    );
}

#[tokio::test]
async fn tuple_validation_is_atomic_and_late_errors_do_not_disappear() {
    let flow = concurrent(try_step(|x: u8| Err::<u8, _>(x)))
        .max_pending(2)
        .split(|w, i: u8| (w.job(i), [w.job(i + 1), w.job(i + 2)]))
        .join(|v| v);
    assert_eq!(
        flow(1).await.unwrap_err().domain().unwrap().code,
        "CNC_CAPACITY"
    );
    let pair = concurrent(try_step(|x: u8| if x == 1 { Ok(x) } else { Err(x) }))
        .split(|w, i: u8| (w.job(i), w.job(i + 1)))
        .join(|(a, b)| a + b);
    let failure = pair(1).await.unwrap_err();
    assert_eq!(failure.domain().unwrap().failures[0].path, [1]);
}

#[derive(Clone)]
struct BadSetup;
impl convee::Unit for BadSetup {
    type Input = ();
    type Output = ();
    type Mode = convee::Immediate;
    type BodyError = ();
    type Gates = ::std::convert::Infallible;
    type Error = ();
    fn id(&self) -> Arc<str> {
        "bad".into()
    }
}
impl convee::Process<()> for BadSetup {
    fn plan(&self) -> convee::Plan<(), (), (), ()> {
        panic!("failure before planning")
    }
}

#[tokio::test]
async fn job_construction_panic_is_local_and_releases_the_slot() {
    let flow = concurrent((Step::new(BadSetup), step(|i: u8| i)))
        .collect()
        .concurrency(1)
        .split(|(a, b), i: u8| (a.job(()), b.job(i)))
        .join(|results| results);
    let (a, b) = flow(3).await.unwrap();
    assert_eq!(a.unwrap_err().error.code(), "RT_PANIC");
    assert_eq!(b.unwrap(), 3);
}

#[derive(Clone, Copy)]
enum Action {
    Ok,
    Fail,
    CancelSplit,
    AwaitCancel,
    SplitFail,
    TooMany,
    Hold,
    CancelActive,
}

struct Scenario {
    start: Arc<tokio::sync::Notify>,
    release: Arc<tokio::sync::Notify>,
}

/// Keep the same job signature across success, overload, cancellation and failure.
fn simulation(
    cap: usize,
    control: Arc<Scenario>,
) -> Step<
    impl convee::Process<(), Input = Action, Output = u32, Error = BatchError, Mode = convee::Async>,
> {
    simulation_with_limits(cap, 8, 8, control)
}
fn simulation_with_limits(
    cap: usize,
    global: usize,
    local: usize,
    control: Arc<Scenario>,
) -> Step<
    impl convee::Process<(), Input = Action, Output = u32, Error = BatchError, Mode = convee::Async>,
> {
    let work = async_step(move |(action, signal): (Action, Cancellation)| {
        let control = control.clone();
        async move {
            match action {
                Action::Fail => Err("task"),
                Action::AwaitCancel => {
                    signal.cancelled().await;
                    Ok(7)
                }
                Action::Hold => {
                    control.start.notify_one();
                    control.release.notified().await;
                    Ok(3)
                }
                Action::CancelActive => {
                    signal.cancel();
                    Ok(4)
                }
                _ => Ok(1),
            }
        }
    });
    concurrent(task(work).concurrency(local))
        .concurrency(global)
        .supervision(false)
        .max_pending(cap)
        .capacity_scope(CapacityScope::Shared)
        .try_split(|w, action: Action| {
            if matches!(action, Action::CancelSplit) {
                w.signal().cancel()
            }
            if matches!(action, Action::SplitFail) {
                return Err(BatchError::new("SPLIT", "invalid"));
            }
            let job = w.job((action, w.signal()));
            let n = if matches!(action, Action::TooMany) {
                3
            } else {
                1
            };
            Ok(vec![([job.clone()], job); n])
        })
        .join(|r| r[0].0[0])
}

#[test]
fn deadline_without_an_adapter_is_a_typed_configuration_failure() {
    use futures::FutureExt;
    let flow = simulation(
        2,
        Arc::new(Scenario {
            start: Default::default(),
            release: Default::default(),
        }),
    );
    let ctx = Context::new(()).with_timeout(Duration::from_millis(1));
    let e = flow
        .run_with(&ctx, Action::Ok)
        .now_or_never()
        .unwrap()
        .unwrap_err();
    assert_eq!(e.domain().unwrap().code, "RT_EXECUTOR");
}

#[tokio::test]
async fn admission_and_deadlines_across_the_same_definition() {
    let control = Arc::new(Scenario {
        start: Default::default(),
        release: Default::default(),
    });
    for (cap, global, local) in [(0, 2, 1), (2, 0, 1), (2, 2, 0)] {
        let invalid = simulation_with_limits(cap, global, local, control.clone());
        assert_eq!(
            invalid
                .run(Action::Ok)
                .await
                .unwrap_err()
                .domain()
                .unwrap()
                .code,
            "CNC_CONFIG"
        );
    }
    let flow = simulation(2, control.clone());
    assert_eq!(flow.run(Action::Ok).await.unwrap(), 1);
    for (action, expected) in [
        (Action::Fail, "CNC_BATCH"),
        (Action::CancelSplit, "CNC_ABORTED"),
        (Action::SplitFail, "SPLIT"),
        (Action::TooMany, "CNC_CAPACITY"),
        (Action::CancelActive, "CNC_ABORTED"),
    ] {
        assert_eq!(
            flow.run(action).await.unwrap_err().domain().unwrap().code,
            expected
        );
    }
    let ctx = Context::new(());
    let active = tokio::spawn(flow.run_with(&ctx, Action::AwaitCancel));
    tokio::task::yield_now().await;
    ctx.cancellation().cancel();
    assert_eq!(
        active.await.unwrap().unwrap_err().domain().unwrap().code,
        "CNC_ABORTED"
    );
    assert_eq!(
        flow.run_with(&ctx, Action::Ok)
            .await
            .unwrap_err()
            .domain()
            .unwrap()
            .code,
        "CNC_ABORTED"
    );
    let ctx = Context::new(()).with_timeout(Duration::from_millis(1));
    assert_eq!(
        flow.run_with(&ctx, Action::AwaitCancel)
            .await
            .unwrap_err()
            .domain()
            .unwrap()
            .code,
        "CNC_TIMEOUT"
    );
    struct FailedTimer;
    impl Runtime for FailedTimer {
        fn spawn(&self, _: convee::runtime::Task) -> Result<(), convee::RuntimeError> {
            unreachable!()
        }
        fn sleep(&self, _: Duration) -> convee::runtime::Task {
            Box::pin(async { panic!("unavailable") })
        }
    }
    let broken = Context::new(())
        .with_runtime(FailedTimer)
        .with_timeout(Duration::from_secs(1));
    assert_eq!(
        flow.run_with(&broken, Action::AwaitCancel)
            .await
            .unwrap_err()
            .domain()
            .unwrap()
            .code,
        "RT_EXECUTOR"
    );
    let ctx = Context::new(()).with_timeout(Duration::ZERO);
    assert_eq!(
        flow.run_with(&ctx, Action::Ok)
            .await
            .unwrap_err()
            .domain()
            .unwrap()
            .code,
        "CNC_CONFIG"
    );
    let hold = tokio::spawn(flow.run(Action::Hold));
    // Both jobs are polled on this current-thread runtime before control returns.
    control.start.notified().await;
    assert_eq!(
        flow.run(Action::Ok)
            .await
            .unwrap_err()
            .domain()
            .unwrap()
            .code,
        "CNC_CAPACITY"
    );
    control.release.notify_waiters();
    assert_eq!(hold.await.unwrap().unwrap(), 3);
    let small = simulation(1, control);
    assert_eq!(
        small
            .run(Action::Ok)
            .await
            .unwrap_err()
            .domain()
            .unwrap()
            .code,
        "CNC_CAPACITY"
    );
}

#[tokio::test]
async fn first_and_later_children_propagate_supervision_to_the_same_pipeline() {
    use convee::Unit;
    for enabled in [true, false] {
        let tasks = concurrent(step(|x: u32| x + 1))
            .supervision(enabled)
            .split(|g, x: u32| g.job(x))
            .join(|v| v);
        let flow = pipe(tasks.clone()).then(step(|x: u32| x * 2));
        assert_eq!(flow.definition().supervises(), enabled);
        assert_eq!(flow(2).await.unwrap(), 6);
        assert_eq!(flow.supervised(&Context::new(()), 2).await.unwrap(), 6);
        let reverse = pipe(step(|x: u32| x * 2)).then(tasks);
        assert_eq!(reverse(2).await.unwrap(), 5);
    }
}

#[tokio::test]
async fn split_or_join_rejection_survives_a_racing_abort() {
    for fail_split in [true, false] {
        let entered = Arc::new(tokio::sync::Notify::new());
        let ctx = Context::new(());
        let signal = ctx.cancellation().clone();
        let (first, last) = (entered.clone(), entered.clone());
        let work = concurrent(step(|i: u8| i))
            .split_async(move |w, i: u8| {
                let first = first.clone();
                async move {
                    if fail_split {
                        first.notify_one();
                        w.signal().cancelled().await;
                        return Err(BatchError::new("SPLIT", "split rejected"));
                    }
                    Ok(w.job(i))
                }
            })
            .join_async(move |_: u8| {
                let last = last.clone();
                let signal = signal.clone();
                async move {
                    last.notify_one();
                    signal.cancelled().await;
                    Err::<(), _>(BatchError::new("JOIN", "join rejected"))
                }
            });
        let result = tokio::spawn(work.run_with(&ctx, 2));
        entered.notified().await;
        ctx.cancellation().cancel();
        let e = result.await.unwrap().unwrap_err();
        assert_eq!(
            e.domain().unwrap().code,
            if fail_split { "SPLIT" } else { "JOIN" }
        );
    }
}

#[tokio::test(start_paused = true)]
async fn late_join_is_drained_and_preserves_its_failure_over_a_timeout() {
    for reject in [false, true] {
        let complete = Arc::new(AtomicUsize::new(0));
        let (joined, finalized) = (complete.clone(), complete.clone());
        let work = concurrent(step(|i: u8| i))
            .timeout(Duration::from_secs(1))
            .split(|h, i: u8| h.job(i))
            .join_async(move |n: u8| {
                let joined = joined.clone();
                async move {
                    tokio::time::sleep(Duration::from_secs(2)).await;
                    joined.fetch_add(1, Ordering::SeqCst);
                    if reject {
                        Err(BatchError::new("JOIN", "join rejected"))
                    } else {
                        Ok(n)
                    }
                }
            })
            .with_plugin(plugin().on_finally(move || {
                assert_eq!(finalized.fetch_add(1, Ordering::SeqCst), 1);
            }));
        let error = work(1).await.unwrap_err();
        assert!(error.cleanup.is_empty());
        assert_eq!(complete.load(Ordering::SeqCst), 2);
        assert_eq!(
            error.domain().unwrap().code,
            if reject { "JOIN" } else { "CNC_TIMEOUT" }
        );
    }
}
