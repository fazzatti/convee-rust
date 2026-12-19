#![cfg(all(feature = "parallel", feature = "tokio"))]

use convee::prelude::*;
use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
    time::Duration,
};

#[tokio::test]
async fn worker_batches_use_the_same_ordered_iterator_and_join_as_local_tasks() {
    let workers = worker(step(|n: u32| n * n)).count(2);
    let squares = parallel(workers)
        .split(|group, values: Vec<u32>| group.jobs(values))
        .join_values();
    assert_eq!(squares(vec![3, 2, 3, 1]).await.unwrap(), [9, 4, 9, 1]);
    assert!(squares(Vec::new()).await.unwrap().is_empty());
}

#[tokio::test]
async fn worker_state_is_private_and_fresh_per_invocation() {
    let caller = thread::current().id();
    let start = Arc::new(AtomicUsize::new(0));
    let count = start.clone();
    let counter = worker_with(move || {
        count.fetch_add(1, Ordering::SeqCst);
        let private = std::rc::Rc::new(std::cell::Cell::new(0));
        Ok::<_, ()>(move |n: i32, c: &Context| {
            assert_ne!(caller, thread::current().id());
            assert_eq!(c.capture(), Capture::None);
            private.set(private.get() + n);
            Ok::<_, ()>(private.get())
        })
    })
    .count(1);
    let flow = parallel(counter)
        .split(|w, nums: Vec<i32>| nums.into_iter().map(|n| w.job(n)).collect::<Vec<_>>())
        .join(|out| out);
    assert!(flow(vec![]).await.unwrap().is_empty());
    assert_eq!(start.load(Ordering::SeqCst), 0);
    for expected in 1..=2 {
        assert_eq!(flow(vec![1, 2, 3]).await.unwrap(), vec![1, 3, 6]);
        assert_eq!(start.load(Ordering::SeqCst), expected);
    }
}

#[tokio::test]
async fn groups_preserve_order_and_apply_three_separate_plugin_layers() {
    let caller = thread::current().id();
    let inner = step(|s: String| s.len()).with_plugin(plugin().on_output(move |n: usize| {
        assert_ne!(caller, thread::current().id());
        n * 2
    }));
    let words = worker(inner).count(3).named("length").with_plugin(
        plugin()
            .on_input(move |s: String| {
                assert_eq!(caller, thread::current().id());
                s.trim().to_owned()
            })
            .on_output(|n: usize| n + 1),
    );
    let titles = worker(pipe(step(|s: String| s.to_uppercase()))).count(2);
    let flow = parallel((words, titles))
        .split(|(w, t), s: String| (w.job(s.clone()), t.job(s)))
        .join(|(n, title)| format!("{n}/{title}"))
        .with_plugin(plugin().on_output(move |s: String| {
            assert_eq!(thread::current().id(), caller);
            s + "!"
        }));
    assert_eq!(flow(" ab ".into()).await.unwrap(), "5/ AB !");
}

#[tokio::test]
async fn typed_domain_failure_is_recoverable_without_restarting() {
    let w = worker(try_step(|v: i32| if v == 0 { Err(5i32) } else { Ok(v) }))
        .max_restarts(0)
        .with_plugin(plugin().recover(|e: WorkerError<i32>| {
            assert_eq!(e.code(), "WRK_TASK");
            *e.task_error().unwrap().domain().unwrap()
        }));
    let owner = parallel(w)
        .split(|w, i: i32| w.job(i))
        .join(|n| n)
        .persistent(Policy::default());
    owner.ready().await.unwrap();
    let run = owner.step();
    assert_eq!(run(0).await.unwrap(), 5);
    assert_eq!(run(2).await.unwrap(), 2);
    owner.close().await.unwrap();
    assert_eq!(
        run(3).await.unwrap_err().domain().unwrap().code,
        "WRK_CLOSED"
    );
}

#[tokio::test]
async fn failed_initialization_disables_only_its_group() {
    let w = worker_with(|| Err::<fn(u8, &Context) -> Result<u8, ()>, _>("setup"));
    let owner = parallel((w, worker(step(|x: u8| x))))
        .collect()
        .split(|(a, b), i: u8| (if i == 0 { vec![] } else { vec![a.job(i)] }, b.job(i)))
        .join(|(a, b)| (a, b))
        .persistent(Policy::default());
    assert_eq!(owner.ready().await.unwrap_err().code, "WRK_STARTUP");
    assert_eq!(
        owner.step()(1).await.unwrap_err().domain().unwrap().code,
        "WRK_UNAVAILABLE"
    );
    assert_eq!(owner.step()(0).await.unwrap().1.unwrap(), 0);
    owner.dispose().await.unwrap();
}

#[tokio::test]
async fn recovery_never_replays_work_and_close_can_reopen() {
    let w = worker(step(|x: i32| {
        assert!(x >= 0);
        x
    }))
    .max_restarts(1);
    let owner = parallel(w)
        .collect()
        .split(|w, v: i32| [w.job(v), w.job(5)])
        .join(|r| r)
        .persistent(Policy::default().reopen_on_use(true));
    let run = owner.step();
    let [failed, completed] = run(-1).await.unwrap();
    assert_eq!(
        failed.unwrap_err().error.domain().unwrap().code(),
        "WRK_CRASH"
    );
    assert_eq!(completed.unwrap(), 5);
    let [_, failed] = run(-1).await.unwrap();
    assert_eq!(
        failed.unwrap_err().error.domain().unwrap().code(),
        "WRK_UNAVAILABLE"
    );
    owner.close().await.unwrap();
    assert_eq!(owner.status().phase, convee::ownership::Phase::Dormant);
    assert_eq!(run(2).await.unwrap()[0].as_ref().unwrap(), &2);
    assert_eq!(owner.status().generation, 2);
    owner.dispose().await.unwrap();
    assert!(run(2).await.is_err());
}

#[tokio::test]
async fn deadline_retires_worker_after_drain() {
    let w = worker_with(|| {
        Ok::<_, ()>(|_: (), c: &Context| {
            while c.check_cancelled().is_ok() {
                thread::yield_now()
            }
            Ok::<_, ()>(4)
        })
    })
    .timeout(Duration::from_millis(20))
    .startup_timeout(Duration::from_secs(2));
    let flow = parallel(w)
        .collect()
        .split(|w, _: ()| w.job(()))
        .join(|r| r);
    let err = flow(()).await.unwrap().unwrap_err();
    assert_eq!(err.error.domain().unwrap().code(), "WRK_TIMEOUT");
}

#[tokio::test]
async fn worker_seed_and_retention_are_explicit() {
    let inside = worker_with(|| {
        Ok::<_, ()>(|v: i32, ctx: &Context<String>| {
            assert_eq!(ctx.capture(), Capture::All);
            if v < 0 {
                Err("negative")
            } else {
                Ok(ctx.state().clone())
            }
        })
    });
    let flow = parallel(inside)
        .collect()
        .split(|w, v: i32| w.job(v).with_context("fresh".into(), Capture::All))
        .join(|v| v);
    assert_eq!(flow(0).await.unwrap().unwrap(), "fresh");
    assert_eq!(
        flow(-1)
            .await
            .unwrap()
            .unwrap_err()
            .error
            .domain()
            .unwrap()
            .code(),
        "WRK_TASK"
    );
}

#[tokio::test]
async fn renewed_work_and_explicit_close_cancel_idle_timers() {
    let flow = parallel(worker(step(|x: u32| x)))
        .split(|w, x: u32| w.job(x))
        .join(|v| v);
    let owner = flow.persistent(
        Policy::default()
            .idle_timeout(Duration::from_secs(5))
            .reopen_on_use(true),
    );
    let run = owner.step();
    assert_eq!(run(2).await.unwrap(), 2);
    assert_eq!(run(3).await.unwrap(), 3);
    owner.close().await.unwrap();
    assert_eq!(owner.status().phase, convee::ownership::Phase::Dormant);
    owner.dispose().await.unwrap();
    assert!(owner.ready().await.is_err());
}

#[tokio::test]
async fn idle_reopens_after_the_timer_fires() {
    let owner = parallel(worker(step(|x: u32| x)))
        .split(|w, x: u32| w.job(x))
        .join(|v| v)
        .persistent(
            Policy::default()
                .idle_timeout(Duration::from_millis(25))
                .reopen_on_use(true),
        );
    owner.ready().await.unwrap();
    tokio::time::timeout(Duration::from_secs(3), async {
        while owner.status().phase != convee::ownership::Phase::Dormant {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(owner.step()(2).await.unwrap(), 2);
    assert_eq!(owner.status().generation, 2);
}

#[tokio::test]
async fn terminate_signals_active_work_without_abandoning_the_slot() {
    let start = Arc::new(tokio::sync::Notify::new());
    let worker_start = start.clone();
    let unit = worker_with(move || {
        let start = worker_start.clone();
        Ok::<_, ()>(move |_: (), ctx: &Context| {
            start.notify_one();
            while ctx.check_cancelled().is_ok() {
                thread::yield_now()
            }
            Ok::<_, ()>(3)
        })
    });
    let owner = parallel(unit)
        .collect()
        .split(|w, _: ()| w.job(()))
        .join(|r| r)
        .persistent(Policy::default());
    let running = tokio::spawn(owner.step()(()));
    start.notified().await;
    owner.terminate().await.unwrap();
    assert_eq!(
        running
            .await
            .unwrap()
            .unwrap()
            .unwrap_err()
            .error
            .domain()
            .unwrap()
            .code(),
        "WRK_UNAVAILABLE"
    );
    assert!(owner.step()(()).await.is_err());
}

struct Deny;
impl convee::parallel::ThreadFactory for Deny {
    fn start(&self, _: Box<dyn FnOnce() + Send>) -> std::io::Result<thread::JoinHandle<()>> {
        Err(std::io::Error::other("launch refused"))
    }
}

#[tokio::test]
async fn thread_launch_and_configuration_errors_are_visible() {
    let denied = worker(step(|v: u32| v)).thread_factory(Deny);
    let owner = parallel(denied)
        .split(|w, v: u32| w.job(v))
        .join(|v| v)
        .persistent(Policy::default());
    assert_eq!(owner.ready().await.unwrap_err().code, "WRK_STARTUP");
    let bad = worker(step(|v: u32| v)).timeout(Duration::ZERO);
    let owner = parallel(bad)
        .split(|w, v: u32| w.job(v))
        .join(|v| v)
        .persistent(Policy::default());
    assert_eq!(owner.ready().await.unwrap_err().code, "WRK_CONFIG");
    assert_eq!(
        owner.step()(1).await.unwrap_err().domain().unwrap().code,
        "WRK_CONFIG"
    );
}

#[tokio::test]
async fn startup_timeout_and_panics_are_terminal() {
    let slow = worker_with(|| {
        thread::sleep(Duration::from_millis(100));
        Ok::<_, ()>(|i: i32, _: &Context| Ok::<_, ()>(i))
    })
    .startup_timeout(Duration::from_millis(5));
    let owner = parallel(slow)
        .split(|w, v: i32| w.job(v))
        .join(|v| v)
        .persistent(Policy::default());
    assert_eq!(owner.ready().await.unwrap_err().code, "WRK_STARTUP");
    type Handler = fn(i32, &Context) -> Result<i32, ()>;
    let panic = worker_with(|| -> Result<Handler, ()> { panic!("bad factory") });
    let owner = parallel(panic)
        .split(|w, v: i32| w.job(v))
        .join(|v| v)
        .persistent(Policy::default());
    assert_eq!(owner.ready().await.unwrap_err().code, "WRK_CRASH");
}

struct BadDrop;
impl Drop for BadDrop {
    fn drop(&mut self) {
        panic!("cleanup failed")
    }
}

#[tokio::test]
async fn unsafe_cleanup_poisoning_prevents_reuse() {
    let make = || {
        worker_with(|| {
            let cleanup = BadDrop;
            Ok::<_, ()>(move |i: i32, _: &Context| {
                let _ = &cleanup;
                assert!(i >= 0);
                Ok::<_, ()>(i)
            })
        })
    };
    let owner = parallel(make())
        .split(|w, i: i32| w.job(i))
        .join(|v| v)
        .persistent(Policy::default().reopen_on_use(true));
    assert_eq!(owner.step()(1).await.unwrap(), 1);
    assert!(owner.close().await.is_err());
    assert_eq!(owner.status().phase, convee::ownership::Phase::Closed);
    let fresh = parallel(make()).split(|w, i: i32| w.job(i)).join(|v| v);
    assert_eq!(fresh(-1).await.unwrap_err().code(), "RT_000");
}

#[test]
fn unsupervised_parallel_still_needs_a_worker_executor() {
    use futures::FutureExt;
    let owner = parallel(worker(step(|x: u8| x)))
        .supervision(false)
        .collect()
        .split(|w, i: u8| w.job(i))
        .join(|v| v)
        .persistent(Policy::default());
    assert_eq!(
        owner.ready().now_or_never().unwrap().unwrap_err().code,
        "RT_EXECUTOR"
    );
    let e = owner.step()(3)
        .now_or_never()
        .unwrap()
        .unwrap()
        .unwrap_err();
    assert_eq!(e.error.domain().unwrap().code(), "RT_EXECUTOR");
}

#[cfg(feature = "smol")]
#[tokio::test]
async fn native_workers_accept_independent_executor_adapters() {
    let ctx = Context::new(()).with_runtime(convee::runtime::Smol);
    let flow = parallel(worker(step(|x: u32| x)))
        .split(|w, x: u32| w.job(x))
        .join(|x| x);
    assert_eq!(flow.run_with(&ctx, 3).await.unwrap(), 3);
}

#[tokio::test]
async fn terminal_before_warmup_and_before_first_use_is_idempotent() {
    let owner = parallel(worker(step(|x: u32| x)))
        .split(|w, x: u32| w.job(x))
        .join(|v| v)
        .persistent(Policy::default());
    owner.terminate().await.unwrap();
    owner.terminate().await.unwrap();
    assert_eq!(owner.status().generation, 0);
}

#[tokio::test]
async fn failure_to_schedule_idle_timer_closes_the_generation() {
    struct Reject;
    impl Runtime for Reject {
        fn spawn(&self, _: convee::runtime::Task) -> Result<(), convee::RuntimeError> {
            Err(convee::RuntimeError::Shutdown)
        }
        fn sleep(&self, _: Duration) -> convee::runtime::Task {
            Box::pin(std::future::pending())
        }
    }
    let ctx = Context::new(()).with_runtime(Reject);
    let owner = parallel(worker(step(|x: u32| x)))
        .split(|w, x: u32| w.job(x))
        .join(|v| v)
        .persistent(Policy::default().idle_timeout(Duration::from_secs(2)));
    assert_eq!(
        owner.ready_with(&ctx).await.unwrap_err().code,
        "WRK_CLEANUP"
    );
    assert_eq!(owner.status().phase, convee::ownership::Phase::Closed);
}

#[tokio::test]
async fn failed_replacements_consume_budget_before_the_next_job() {
    let starts = Arc::new(AtomicUsize::new(0));
    let c = starts.clone();
    let def = worker_with(move || {
        if c.fetch_add(1, Ordering::SeqCst) == 1 {
            return Err("temporary setup failure");
        }
        Ok(|n: i32, _: &Context| {
            assert_ne!(n, 0);
            Ok::<_, ()>(n)
        })
    })
    .max_restarts(2);
    let unit = parallel(def)
        .collect()
        .split(|w, _: ()| [w.job(0), w.job(9)])
        .join(|v| v);
    let [crash, next] = unit(()).await.unwrap();
    assert_eq!(
        crash.unwrap_err().error.domain().unwrap().code(),
        "WRK_CRASH"
    );
    assert_eq!(next.unwrap(), 9);
    assert_eq!(starts.load(Ordering::SeqCst), 3);
}

#[test]
fn worker_error_classification_has_stable_codes() {
    let error = try_step(|_: ()| Err::<(), _>(()))(()).unwrap_err();
    for (failure, code) in [
        (WorkerError::Task(Box::new(error)), "WRK_TASK"),
        (WorkerError::Startup("bad".into()), "WRK_STARTUP"),
        (WorkerError::StartupTimeout, "WRK_STARTUP"),
        (WorkerError::Crash, "WRK_CRASH"),
        (WorkerError::Timeout, "WRK_TIMEOUT"),
        (WorkerError::Unavailable, "WRK_UNAVAILABLE"),
        (WorkerError::Runtime, "RT_EXECUTOR"),
    ] {
        assert_eq!(failure.code(), code);
        assert_eq!(failure.task_error().is_some(), code == "WRK_TASK")
    }
}

#[test]
fn warmup_rejections_and_terminal_close_share_the_call_boundary() {
    use futures::FutureExt;
    let owner = parallel(worker(step(|x: u32| x)))
        .split(|w, x: u32| w.job(x))
        .join(|x| x)
        .persistent(Policy::default());
    assert_eq!(
        owner.ready().now_or_never().unwrap().unwrap_err().code,
        "RT_EXECUTOR"
    );
    owner.terminate().now_or_never().unwrap().unwrap();
}

#[tokio::test]
async fn terminate_a_live_idle_generation_and_reject_another_warmup() {
    let owner = parallel(worker(step(|x: u32| x)))
        .split(|w, x: u32| w.job(x))
        .join(|x| x)
        .persistent(Policy::default());
    owner.ready().await.unwrap();
    owner.terminate().await.unwrap();
    assert_eq!(owner.ready().await.unwrap_err().code, "WRK_CLOSED");
}

#[tokio::test]
async fn worker_limits_are_checked_before_creation_and_task_panics_retire_the_worker() {
    let spec = worker(try_step(|x: u32| -> Result<u32, ()> {
        assert_ne!(x, 1);
        if x == 2 { Err(()) } else { Ok(x) }
    }));
    for invalid in [
        spec.clone().count(1025),
        spec.clone().named("  "),
        spec.clone().timeout(Duration::ZERO),
        spec.clone().startup_timeout(Duration::ZERO),
    ] {
        let process = parallel(invalid).split(|g, x: u32| g.job(x)).join(|v| v);
        assert_eq!(
            process(5).await.unwrap_err().domain().unwrap().code,
            "WRK_CONFIG"
        );
    }
    let run = parallel(spec)
        .collect()
        .split(|g, _: ()| [g.job(1), g.job(2), g.job(3)])
        .join(|v| v);
    let [panic, task, ok] = run(()).await.unwrap();
    assert_eq!(
        panic.unwrap_err().error.domain().unwrap().code(),
        "WRK_CRASH"
    );
    assert_eq!(task.unwrap_err().error.domain().unwrap().code(), "WRK_TASK");
    assert_eq!(ok.unwrap(), 3);
}

#[tokio::test]
async fn zero_idle_timeout_is_configuration_failure_on_warmup_and_call() {
    let owner = parallel(worker(step(|x: u8| x)))
        .split(|g, x: u8| g.job(x))
        .join(|v| v)
        .persistent(Policy::default().idle_timeout(Duration::ZERO));
    assert_eq!(owner.ready().await.unwrap_err().code, "WRK_CONFIG");
    assert_eq!(
        owner.step()(1).await.unwrap_err().domain().unwrap().code,
        "WRK_CONFIG"
    );
    assert_eq!(owner.status().generation, 0);
    owner.close().await.unwrap();
}

#[tokio::test]
async fn abandoning_a_native_future_keeps_the_reactor_available_to_its_worker() {
    // This deliberately runs on a single-thread reactor. A blocking join on
    // drop would prevent the task that releases the worker from ever running.
    let started = Arc::new(tokio::sync::Notify::new());
    let drained = Arc::new(tokio::sync::Notify::new());
    let (start, finish) = (started.clone(), drained.clone());
    let work = async_step_with(move |(): (), ctx: Context| {
        let (start, finish) = (start.clone(), finish.clone());
        async move {
            start.notify_one();
            ctx.cancellation().cancelled().await;
            tokio::time::sleep(Duration::from_millis(1)).await;
            finish.notify_one();
            Ok::<_, ()>(())
        }
    });
    let batch = parallel(worker(work))
        .supervision(false)
        .split(|g, _: ()| g.job(()))
        .join(|v| v);
    let mut call = batch(());
    tokio::select! {
        _=started.notified()=>{},
        _=&mut call=>panic!("worker completed before cancellation"),
    }
    drop(call);
    tokio::time::timeout(Duration::from_secs(3), drained.notified())
        .await
        .unwrap();

    let owner = batch.persistent(Policy::default().reopen_on_use(true));
    let step = owner.step();
    let mut call = step(());
    tokio::select! {
        _=started.notified()=>{},
        _=&mut call=>panic!("worker completed before cancellation"),
    }
    drop(call);
    tokio::time::timeout(Duration::from_secs(3), owner.close())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(owner.status().phase, convee::ownership::Phase::Dormant);
    assert!(futures::FutureExt::now_or_never(drained.notified()).is_some());
    owner.dispose().await.unwrap();
}

#[tokio::test]
async fn closing_an_abandoned_warmup_waits_without_stalling_the_executor() {
    let (release, receive) = std::sync::mpsc::channel();
    let gate = std::sync::Mutex::new(receive);
    let started = Arc::new(tokio::sync::Notify::new());
    let start = started.clone();
    let w = worker_with(move || {
        start.notify_one();
        gate.lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(4))
            .unwrap();
        Ok::<_, ()>(|(): (), _: &Context| Ok::<_, ()>(()))
    });
    let owner = parallel(w)
        .split(|g, (): ()| g.job(()))
        .join(|()| ())
        .persistent(Policy::default());
    let mut warm = Box::pin(owner.ready());
    tokio::select! {
        _=started.notified()=>{},
        _=&mut warm=>panic!("warmup completed before release"),
    }
    drop(warm);
    let mut close = Box::pin(owner.close());
    assert!(futures::poll!(&mut close).is_pending());
    release.send(()).unwrap();
    close.await.unwrap();
    assert_eq!(owner.status().phase, convee::ownership::Phase::Closed);
}

#[tokio::test]
async fn shared_generation_stays_open_until_the_last_overlapping_invocation_leaves() {
    use convee::ownership::Phase as Lifecycle;
    use tokio::sync::Notify;
    let start = Arc::new([Notify::new(), Notify::new()]);
    let release = Arc::new([Notify::new(), Notify::new()]);
    let (starts, gates) = (start.clone(), release.clone());
    let unit = async_step(move |index: usize| {
        let (starts, gates) = (starts.clone(), gates.clone());
        async move {
            starts[index].notify_one();
            gates[index].notified().await;
            Ok::<_, ()>(index)
        }
    });
    let owner = parallel(worker(unit).count(2))
        .split(|g, index: usize| g.job(index))
        .join(|value| value)
        .persistent(Policy::default().reopen_on_use(true));
    let run = owner.step();
    let first = tokio::spawn(run(0));
    let second = tokio::spawn(run(1));
    tokio::time::timeout(Duration::from_secs(10), async {
        start[0].notified().await;
        start[1].notified().await;
    })
    .await
    .unwrap();
    assert_eq!(owner.status().generation, 1);
    assert_eq!(owner.status().active, 2);
    release[1].notify_one();
    assert_eq!(second.await.unwrap().unwrap(), 1);
    assert_eq!(owner.status().active, 1);
    assert_eq!(owner.status().phase, Lifecycle::Open);
    let mut close = Box::pin(owner.close());
    assert!(futures::poll!(&mut close).is_pending());
    assert_eq!(owner.status().phase, Lifecycle::Closing);
    assert!(run(1).await.is_err());
    release[0].notify_one();
    assert_eq!(first.await.unwrap().unwrap(), 0);
    close.await.unwrap();
    assert_eq!(owner.status().active, 0);
    owner.ready().await.unwrap();
    assert_eq!(owner.status().generation, 2);
    owner.dispose().await.unwrap();
    assert_eq!(owner.status().phase, Lifecycle::Closed);
}

#[tokio::test]
async fn invalid_persistent_configuration_cannot_partially_warm_a_sibling_group() {
    for (pending, slots, deadline) in [(0, 1, 1), (1, 0, 1), (1, 1, 0)] {
        let starts = Arc::new(AtomicUsize::new(0));
        let calls = starts.clone();
        let good = worker_with(move || {
            calls.fetch_add(1, Ordering::SeqCst);
            Ok::<_, ()>(|n: u8, _: &Context| Ok::<_, ()>(n))
        });
        let other = worker(step(|n: u8| n)).count(slots);
        let owner = parallel((good, other))
            .max_pending(pending)
            .timeout(Duration::from_secs(deadline))
            .split(|(first, _), n: u8| first.job(n))
            .join(|n| n)
            .persistent(Policy::default());
        assert_eq!(owner.ready().await.unwrap_err().code, "WRK_CONFIG");
        let err = owner.step()(3).await.unwrap_err();
        assert_eq!(err.domain().unwrap().code, "WRK_CONFIG");
        assert_eq!(owner.status().active, 0);
        assert_eq!(starts.load(Ordering::SeqCst), 0);
        if deadline == 0 {
            let ctx = Context::new(()).with_timeout(Duration::from_secs(10));
            owner.ready_with(&ctx).await.unwrap();
            assert_eq!(owner.step().run_with(&ctx, 9).await.unwrap(), 9);
            assert_eq!(starts.load(Ordering::SeqCst), 1);
        }
        owner.dispose().await.unwrap();
    }
}

#[tokio::test]
async fn nested_concurrency_runs_inside_the_dedicated_worker() {
    let caller = thread::current().id();
    let task = async_step(|n: usize| async move {
        let before = thread::current().id();
        tokio::task::yield_now().await;
        Ok::<_, ()>((n, before, thread::current().id()))
    });
    let nested = concurrent(task)
        .split(|w, n: usize| [w.job(n), w.job(n + 1)])
        .join(|pair| pair);
    let process = pipe(step(|n: usize| n))
        .then(nested)
        .with_plugin(plugin().on_finally(move || {
            assert_ne!(thread::current().id(), caller);
        }));
    let owner = parallel(worker(process))
        .split(|w, n: usize| w.job(n))
        .join(|pair| pair)
        .persistent(Policy::default());
    let run = owner.step();
    let [(a, id, end), (b, other, other_end)] = run(3).await.unwrap();
    assert_eq!((a, b), (3, 4));
    assert_ne!(id, caller);
    assert_eq!([end, other, other_end], [id; 3]);
    assert_eq!(run(7).await.unwrap(), [(7, id, id), (8, id, id)]);
    owner.close().await.unwrap();
}
