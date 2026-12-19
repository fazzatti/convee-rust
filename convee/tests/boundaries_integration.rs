//! Additional checks at plan capture, recovery, and cleanup boundaries.

use convee::prelude::*;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering::SeqCst},
};
use tokio::sync::Notify;

#[tokio::test]
async fn in_flight_parent_child_and_finalizer_plans_are_immutable() {
    let next = Arc::new(Notify::new());
    let end = Arc::new(Notify::new());
    let first = next.clone();
    let start = async_step(move |n: usize| {
        let first = first.clone();
        async move {
            first.notified().await;
            Ok::<_, ()>(n)
        }
    });
    let calls = Arc::new(AtomicUsize::new(0));
    let (fence, hits) = (end.clone(), calls.clone());
    let cleanup = plugin().named("wait").async_finally(move |_: Context| {
        let (fence, hits) = (fence.clone(), hits.clone());
        async move {
            hits.fetch_add(1, SeqCst);
            fence.notified().await;
            Ok::<_, ()>(())
        }
    });
    let base = pipe(start)
        .then(step(|n: usize| n).named("child"))
        .named("parent")
        .with_plugin(cleanup);
    let mut active = base(1);
    assert!(futures::poll!(&mut active).is_pending());
    let changed = base
        .steps()
        .last()
        .with_plugin(plugin().on_output(|n: usize| n + 10))
        .with_plugin(plugin().on_output(|n: usize| n * 2));
    next.notify_one();
    assert!(futures::poll!(&mut active).is_pending());
    let removed = changed.without_plugin("wait");
    assert_eq!(calls.load(SeqCst), 1);
    next.notify_one();
    assert_eq!(removed(1).await.unwrap(), 22);
    assert!(futures::poll!(&mut active).is_pending());
    end.notify_one();
    assert_eq!(active.await.unwrap(), 1);
    assert_eq!(calls.load(SeqCst), 1);
    next.notify_one();
    end.notify_one();
    assert_eq!(changed(2).await.unwrap(), 24);
    assert_eq!(calls.load(SeqCst), 2);
    assert_eq!(base.plugins().len(), 1);
}

#[tokio::test]
async fn duplicate_rejecting_finalizers_drain_in_registration_then_enclosing_order() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let record = |name: &'static str| {
        let log = seen.clone();
        plugin().named(name).async_finally(move |c: Context| {
            let log = log.clone();
            async move {
                let here = c.current().frame;
                tokio::task::yield_now().await;
                assert_eq!(c.current().frame, here);
                assert_eq!(here.plugin.as_deref(), Some(name));
                log.lock().unwrap().push(here.step);
                Err(name)
            }
        })
    };
    let duplicate = record("repeat");
    let leaf = async_step(|v: u8| async move { Err::<u8, _>(v) })
        .named("leaf")
        .with_plugin(duplicate.clone())
        .with_plugin(duplicate);
    let child = pipe(leaf).named("child").with_plugin(record("child-end"));
    let root = pipe(child).named("root").with_plugin(record("root-end"));
    for n in [3u8, 5] {
        let failure = root(n).await.unwrap_err();
        assert_eq!(failure.domain(), Some(&n));
        assert_eq!(failure.code(), "RT_000");
        assert_eq!(
            failure
                .cleanup
                .iter()
                .map(|d| *d.cause::<&str>().unwrap())
                .collect::<Vec<_>>(),
            ["repeat", "repeat", "child-end", "root-end"]
        );
        let calls = std::mem::take(&mut *seen.lock().unwrap());
        let labels: Vec<&str> = calls.iter().map(AsRef::as_ref).collect();
        assert_eq!(labels, ["leaf", "leaf", "child", "root"]);
    }
}

#[tokio::test]
async fn rejection_and_caller_mutation_cannot_replace_the_original_input() {
    type Pair = (Vec<u8>, Option<String>);
    let ctx = Context::with_capture((), Capture::All);
    let a = plugin().on_error_with_input(|error: u8, input: &Pair| {
        let mut other = input.clone();
        other.0.clear();
        other.1 = None;
        assert_ne!(&other, input);
        Err::<Pair, _>(error + 2)
    });
    let b = plugin().on_error_with_input(|error: u8, input: &Pair| {
        assert_eq!(error, 5);
        assert_eq!(input.0, [1, 2, 3]);
        Ok::<_, u8>(input.clone())
    });
    let body = try_step(|_: Pair| Err::<Pair, _>(3u8));
    let sync = body.with_plugin(a.clone()).with_plugin(b.clone());
    let flow = pipe(body).with_plugin(a).with_plugin(b);
    let sample = (vec![1, 2, 3], Some("unchanged".into()));
    assert_eq!(sync(sample.clone()).unwrap(), sample);
    assert_eq!(flow(sample.clone()).unwrap(), sample);

    let before = plugin().async_input(|v: Pair, _: Context| async move {
        tokio::task::yield_now().await;
        Ok::<_, ()>(v)
    });
    for is_pipe in [false, true] {
        let mut args = sample.clone();
        let mut active = if is_pipe {
            flow.as_async()
                .with_plugin(before.clone())
                .run_with(&ctx, args.clone())
        } else {
            sync.as_async()
                .with_plugin(before.clone())
                .run_with(&ctx, args.clone())
        };
        assert!(futures::poll!(&mut active).is_pending());
        args.0.clear();
        args.1 = None;
        assert_ne!(args, sample);
        assert_eq!(active.await.unwrap(), sample);
        assert_eq!(ctx.previous().unwrap().input::<Pair>(), Some(&sample));
    }
}

#[tokio::test]
async fn flat_and_both_nested_groupings_preserve_each_intermediate_argument() {
    macro_rules! regroup {
        ($value:expr) => {{
            let expected = $value;
            let source = expected.clone();
            let a = step(move |(l, r): (u8, u8)| {
                assert_eq!((l, r), (1, 2));
                source.clone()
            });
            let intermediate = expected.clone();
            let b = step(move |v| {
                assert_eq!(v, intermediate);
                v
            });
            let c = step(|v| v);
            let flat = pipe(a.clone()).then(b.clone()).then(c.clone());
            let left = pipe(pipe(a.clone()).then(b.clone())).then(c.clone());
            let right = pipe(a).then(pipe(b).then(c));
            assert_eq!(flat((1, 2)).unwrap(), expected);
            assert_eq!(left((1, 2)).unwrap(), expected);
            assert_eq!(right((1, 2)).unwrap(), expected);
            assert_eq!(flat.as_async()((1, 2)).await.unwrap(), expected);
            assert_eq!(left.as_async()((1, 2)).await.unwrap(), expected);
            assert_eq!(right.as_async()((1, 2)).await.unwrap(), expected);
        }};
    }
    regroup!(Vec::<u8>::new());
    regroup!(vec![None::<u8>]);
    regroup!(vec![vec![1u8, 2]]);
    regroup!((1u8, 2));
    regroup!(None::<u8>);
    regroup!(4u8);
}
