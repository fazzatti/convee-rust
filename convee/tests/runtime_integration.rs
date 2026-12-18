use convee::{
    prelude::*,
    runtime::{RuntimeError, Task},
};
use futures::FutureExt;
use std::{sync::Arc, time::Duration};

#[test]
fn runtime_discovery_is_optional() {
    let ctx = Context::new(());
    assert!(matches!(ctx.runtime(), Err(RuntimeError::Missing)));
    assert_eq!(step(|n: u8| n)(3).unwrap(), 3);
    let error = step(|n: u8| n)
        .supervised(&ctx, 3)
        .now_or_never()
        .unwrap()
        .unwrap_err();
    assert_eq!(error.code(), "RT_EXECUTOR");
}

struct Reject(bool);
impl Runtime for Reject {
    fn spawn(&self, _: Task) -> Result<(), RuntimeError> {
        if self.0 {
            Err(RuntimeError::Rejected("busy".into()))
        } else {
            Ok(())
        }
    }
    fn sleep(&self, _: Duration) -> Task {
        Box::pin(std::future::pending())
    }
}

#[test]
fn lost_or_rejected_tasks_do_not_hang() {
    for (reject, reason) in [
        (true, RuntimeError::Rejected("busy".into())),
        (false, RuntimeError::Shutdown),
    ] {
        let rt = Arc::new(Reject(reject));
        let ctx = Context::new(())
            .with_shared_runtime(rt)
            .with_timeout(Duration::from_secs(1));
        let failure = step(|x: u8| x)
            .supervised(&ctx, 1)
            .now_or_never()
            .unwrap()
            .unwrap_err();
        let d = failure.runtime_cause().expect("runtime failure");
        assert_eq!(d.cause::<RuntimeError>(), Some(&reason));
    }
}

#[tokio::test]
async fn local_cancellation_does_not_leak_to_siblings() {
    let token = Cancellation::default();
    let a = token.child();
    let b = token.child();
    let ctx = Context::new(()).with_cancellation(a);
    ctx.cancellation().cancel();
    ctx.cancellation().cancelled().await;
    b.check().unwrap();
    tokio::join!(b.cancelled(), async {
        tokio::task::yield_now().await;
        token.cancel()
    });
    b.cancelled().await;
    assert!(b.check().is_err());
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn dropping_waiter_requests_cancellation_and_drains_cleanup() {
    let ctx = Context::new(());
    let rt = ctx.runtime().unwrap();
    rt.sleep(Duration::from_millis(1)).await;
    let start = Arc::new(tokio::sync::Notify::new());
    let finish = Arc::new(tokio::sync::Notify::new());
    let (entered, done) = (start.clone(), finish.clone());
    let unit = async_step(|v: u8| async move { Ok::<_, ()>(v) }).with_plugin(
        plugin()
            .async_input(move |v: u8, c: Context| {
                let entered = entered.clone();
                async move {
                    entered.notify_one();
                    c.cancellation().cancelled().await;
                    Ok::<_, ()>(v)
                }
            })
            .on_finally(move || done.notify_one()),
    );
    let mut waiter = unit.supervised(&ctx, 5);
    tokio::select! {
        _=start.notified()=>{},
        _=&mut waiter=>panic!("unexpected return"),
    }
    drop(waiter);
    tokio::time::timeout(Duration::from_secs(2), finish.notified())
        .await
        .unwrap();
    ctx.check_cancelled().unwrap();
    let success = step(|x: u8| x).with_plugin(plugin().on_output(|x: u8| x + 1));
    assert_eq!(success.supervised(&ctx, 3).await.unwrap(), 4);
}

#[cfg(feature = "smol")]
#[tokio::test]
async fn explicit_smol_executor_overrides_tokio() {
    let ctx = Context::new(()).with_runtime(convee::runtime::Smol);
    ctx.runtime().unwrap().sleep(Duration::from_millis(1)).await;
    let unit = step(|_: ()| std::thread::current().id());
    assert_ne!(
        unit.supervised(&ctx, ()).await.unwrap(),
        std::thread::current().id()
    );
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn running_handles_start_before_await_and_can_be_cancelled_independently() {
    let parent = Context::new(());
    let ready = Arc::new(tokio::sync::Notify::new());
    let started = ready.clone();
    let flow = concurrent(async_step(move |signal: Cancellation| {
        let started = started.clone();
        async move {
            started.notify_one();
            signal.cancelled().await;
            Ok::<_, ()>(1)
        }
    }))
    .split(|task, _: ()| task.job(task.signal()))
    .join(|v| v)
    .with_plugin(
        plugin()
            .named("settle")
            .async_finally(|ctx: Context| async move {
                tokio::task::yield_now().await;
                ctx.local().set("drained", true);
                Ok::<_, ()>(())
            }),
    );
    let handle = flow.start(&parent, ());
    tokio::time::timeout(Duration::from_secs(5), ready.notified())
        .await
        .unwrap();
    let token = handle.cancellation();
    let err = handle.cancel_and_wait().await.unwrap_err();
    assert_eq!(err.domain().unwrap().code, "CNC_ABORTED");
    assert!(token.check().is_err());
    assert_eq!(
        parent
            .plugin_state("settle")
            .get::<bool>("drained")
            .as_deref(),
        Some(&true)
    );
    parent.check_cancelled().unwrap();
    let value = step(|n: u8| n).start(&parent, 5);
    let ok = value.cancellation();
    assert_eq!(value.await.unwrap(), 5);
    ok.check().unwrap();
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn a_supervised_child_preserves_outer_pipeline_finally_when_waiter_is_dropped() {
    let started = Arc::new(tokio::sync::Notify::new());
    let enter = started.clone();
    let done = Arc::new(tokio::sync::Notify::new());
    let signal = done.clone();
    let batch = concurrent(async_step(move |cancel: Cancellation| {
        let enter = enter.clone();
        async move {
            enter.notify_one();
            cancel.cancelled().await;
            Ok::<_, ()>(())
        }
    }))
    .split(|g, _: ()| g.job(g.signal()))
    .join(|v| v);
    let nested = pipe(
        batch
            .with_plugin(plugin().named("x").on_finally(|| {}))
            .without_plugin("x"),
    );
    let flow = pipe(step(|()| ()).as_async())
        .then(nested)
        .with_plugin(plugin().on_finally(move || signal.notify_one()));
    let mut task = flow(());
    tokio::select! {
        _=started.notified()=>{},
        _=&mut task=>panic!("batch unexpectedly returned"),
    }
    drop(task);
    tokio::time::timeout(Duration::from_secs(5), done.notified())
        .await
        .unwrap();
}

#[test]
fn broken_adapter_returns_a_structured_executor_failure() {
    struct Panics;
    impl Runtime for Panics {
        fn spawn(&self, _: Task) -> Result<(), RuntimeError> {
            panic!("not initialized")
        }
        fn sleep(&self, _: Duration) -> Task {
            panic!("not initialized")
        }
    }
    let ctx = Context::new(()).with_runtime(Panics);
    let err = step(|n: u8| n)
        .start(&ctx, 42)
        .now_or_never()
        .unwrap()
        .unwrap_err();
    assert_eq!(err.code(), "RT_EXECUTOR");
    let batch = concurrent(step(|n: u8| n))
        .supervision(false)
        .timeout(Duration::from_secs(1))
        .split(|g, i: u8| g.job(i))
        .join(|x| x);
    let failure = batch.run_with(&ctx, 1).now_or_never().unwrap().unwrap_err();
    assert_eq!(failure.domain().unwrap().code, "RT_EXECUTOR");
}

struct BrokenClock;
impl Runtime for BrokenClock {
    fn spawn(&self, task: Task) -> Result<(), RuntimeError> {
        tokio::spawn(task);
        Ok(())
    }
    fn sleep(&self, _: Duration) -> Task {
        Box::pin(async {
            tokio::task::yield_now().await;
            panic!("reactor lost")
        })
    }
}

#[tokio::test]
async fn a_timer_that_fails_after_polling_still_drains_real_cleanups() {
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
    let ctx = Context::new(()).with_runtime(BrokenClock);
    let calls = Arc::new(AtomicUsize::new(0));
    let (begin, end, outer) = (calls.clone(), calls.clone(), calls.clone());
    let work = async_step_with(move |(): (), c: Context| {
        begin.fetch_add(1, SeqCst);
        async move {
            c.cancellation().cancelled().await;
            Ok::<_, ()>(())
        }
    })
    .with_plugin(plugin().async_finally(move |_: Context| {
        let end = end.clone();
        async move {
            tokio::task::yield_now().await;
            assert_eq!(end.fetch_add(1, SeqCst), 1);
            Ok::<_, ()>(())
        }
    }));
    let batch = concurrent(work)
        .concurrency(1)
        .timeout(Duration::from_secs(1))
        .split(|w, _: ()| [w.job(()), w.job(())])
        .join(|_| -> () { panic!("no join") })
        .with_plugin(plugin().on_finally(move || {
            assert_eq!(outer.fetch_add(1, SeqCst), 2);
        }));
    let e = batch.run_with(&ctx, ()).await.unwrap_err();
    assert_eq!(e.domain().unwrap().code, "RT_EXECUTOR");
    assert!(e.cleanup.is_empty());
    assert_eq!(calls.load(SeqCst), 3);
}

#[test]
fn very_deep_signals_wake_and_drop_without_recursive_polling() {
    let root = Cancellation::default();
    let child = root.child();
    let sibling = root.child();
    let mut deepest = child.clone();
    for _ in 0..16_384 {
        deepest = deepest.child()
    }
    deepest.check().unwrap();
    let mut waiting = deepest.cancelled();
    assert!((&mut waiting).now_or_never().is_none());
    child.cancel();
    child.cancel();
    assert!(waiting.now_or_never().is_some());
    assert!(deepest.check().is_err());
    drop(deepest);
    sibling.check().unwrap();
    root.check().unwrap();
    root.cancel();
    assert!(sibling.child().cancelled().now_or_never().is_some());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn listeners_racing_ancestor_cancellation_never_lose_the_notification() {
    for round in 0..32 {
        let root = Cancellation::default();
        let child = root.child();
        let mut tasks = Vec::new();
        for _ in 0..32 {
            let signal = child.child();
            tasks.push(tokio::spawn(async move {
                signal.cancelled().await;
                assert!(signal.check().is_err());
            }));
        }
        if round % 2 == 0 {
            tokio::task::yield_now().await
        }
        root.cancel();
        tokio::time::timeout(Duration::from_secs(10), async {
            for task in tasks {
                task.await.unwrap()
            }
        })
        .await
        .unwrap();
    }
}

#[tokio::test]
async fn a_retained_context_cannot_suppress_independent_supervision() {
    // The first executor task has finished. A retained context still has the
    // same run identity, but it cannot take ownership of a new future.
    let parent = Context::with_capture((), Capture::None).with_runtime(Counting::default());
    let view = step_with(|(), c: &Context| c.clone())
        .supervised(&parent, ())
        .await
        .unwrap();
    assert_eq!(view.run_id(), parent.run_id());
    assert!(view.try_current().is_none());
    let start = Arc::new(tokio::sync::Notify::new());
    let cleanup = Arc::new(tokio::sync::Notify::new());
    let (entered, drained) = (start.clone(), cleanup.clone());
    let task = async_step_with(move |(), ctx: Context| {
        let entered = entered.clone();
        async move {
            entered.notify_one();
            ctx.cancellation().cancelled().await;
            Ok::<_, ()>(())
        }
    })
    .with_plugin(plugin().async_finally(move |_: Context| {
        let drained = drained.clone();
        async move {
            tokio::task::yield_now().await;
            drained.notify_one();
            Ok::<_, ()>(())
        }
    }));
    let flow = concurrent(task).split(|w, ()| w.job(())).join(|v| v);
    let mut pending = flow.run_with(&view, ());
    tokio::select! {
        _ = start.notified() => {}
        _ = &mut pending => panic!("expected a pending task"),
    }
    drop(pending);
    tokio::time::timeout(Duration::from_secs(5), cleanup.notified())
        .await
        .unwrap();
    parent.check_cancelled().unwrap();
    view.check_cancelled().unwrap();

    let refused = view.with_runtime(Reject(true));
    let err = step(|n: u8| n).supervised(&refused, 0).await.unwrap_err();
    assert_eq!(err.code(), "RT_EXECUTOR");
}

#[derive(Clone, Default)]
struct Counting(Arc<std::sync::atomic::AtomicUsize>);

impl Runtime for Counting {
    fn spawn(&self, task: Task) -> Result<(), RuntimeError> {
        self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        tokio::spawn(task);
        Ok(())
    }

    fn sleep(&self, duration: Duration) -> Task {
        Box::pin(tokio::time::sleep(duration))
    }
}

#[tokio::test]
async fn structural_children_reuse_one_task_but_public_calls_have_their_own() {
    let counter = Counting::default();
    let launches = || counter.0.load(std::sync::atomic::Ordering::SeqCst);
    let parent = Context::new(()).with_runtime(counter.clone());
    let unit = concurrent(step(|n: u8| n + 1))
        .split(|w, n: u8| w.job(n))
        .join(|n| n);
    let pair = pipe(unit.clone()).then(unit.clone());
    let nested = concurrent(pair)
        .split(|w, n: u8| [w.job(n), w.job(n + 2)])
        .join(|[x, y]| x + y);
    assert_eq!(nested.start(&parent, 1).await.unwrap(), 8);
    assert_eq!(launches(), 1);
    let independent = async_step_with(move |n: u8, c: Context| unit.run_with(&c, n));
    assert_eq!(independent.supervised(&parent, 41).await.unwrap(), 42);
    assert_eq!(launches(), 3);
}
