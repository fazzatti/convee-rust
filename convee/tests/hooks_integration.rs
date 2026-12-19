use convee::prelude::*;
use std::convert::Infallible;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

#[test]
fn plugin_inspection_and_snapshots() {
    let base = step(|x: i32| x).named("identity");
    let audit = plugin()
        .named("inspect")
        .on_input(|x: i32| x + 1)
        .on_output(|x: i32| x * 2)
        .on_finally(|| {});
    assert_eq!(audit.id(), "inspect");
    assert!(audit.info().supports(Phase::Output));
    assert!(!audit.has_error());
    let derived = base.with_plugin(audit.clone()).with_plugin(audit);
    assert!(base.plugins().is_empty());
    assert_eq!(derived.plugins().len(), 2);
    for policy in [Capture::None, Capture::Outputs, Capture::All] {
        let ctx = Context::with_capture((), policy);
        assert_eq!(ctx.run_id(), ctx.root_run_id());
        assert_eq!(derived.run_with(&ctx, 2).unwrap(), 16);
        let snapshot = ctx.previous().unwrap();
        assert_eq!(snapshot.output::<i32>().is_some(), policy != Capture::None);
        assert_eq!(snapshot.input::<i32>().is_some(), policy == Capture::All);
        assert_eq!(ctx.all().len(), 1);
        assert_eq!(ctx.plugins().len(), 1);
        assert_eq!(ctx.plugin("inspect").unwrap().frame.phase, Phase::Finally);
        assert_eq!(ctx.plugins()[0].frame.phase, Phase::Finally);

        // Force both values to exist while the call is active. Capture must
        // filter them from completed step and plugin history independently.
        let inspect = plugin().named("live").on_finally_with(|view: &Context| {
            let now = view.current();
            assert_eq!(now.input::<i32>(), Some(&4));
            assert_eq!(now.output::<i32>(), Some(&16));
        });
        let live = derived.with_plugin(inspect);
        assert_eq!(live.run_with(&ctx, 2).unwrap(), 16);
        for saved in [ctx.previous().unwrap(), ctx.plugin("live").unwrap()] {
            assert_eq!(saved.input::<i32>().is_some(), policy == Capture::All);
            assert_eq!(saved.output::<i32>().is_some(), policy != Capture::None);
        }
    }
}

#[test]
fn output_failure_skips_recovery_and_keeps_its_source() {
    let bad = plugin()
        .try_output(|_: i32| Err::<i32, _>("rejected"))
        .recover(|_: Infallible| 42);
    let unit = step(|x: i32| x).with_plugin(bad);
    let e = pipe(unit).run(42).unwrap_err();
    assert_eq!(e.code(), "DOMAIN");
    assert_eq!(e.domain(), Some(&Either::Left("rejected")));
    assert_eq!(e.trace.len(), 2);
    assert_eq!(e.trace[0].phase, Phase::Output);
}

#[test]
fn panicked_recovery_cannot_be_recovered_by_another_hook_of_same_unit() {
    let unit = try_step(|v: u32| Err::<u32, _>(v))
        .with_plugin(plugin().on_error(|_: u32| -> Result<u32, u32> { panic!("abort this lane") }))
        .with_plugin(plugin().recover(|_: u32| 5));
    // A typed recovery cannot consume framework failures anyway. A sibling
    // with access to the whole failure *could* recover this panic, so check
    // directly that the engine never even enters it.
    let calls = Arc::new(AtomicUsize::new(0));
    let observed = calls.clone();
    let unit = unit.with_plugin(plugin().named("sibling").on_failure(
        move |_: ConveeError<Infallible>, _: &u32| {
            observed.fetch_add(1, Ordering::SeqCst);
            Ok::<_, ConveeError<()>>(17)
        },
    ));
    let ctx = Context::with_capture((), Capture::All);
    let e = unit.run_with(&ctx, 8).unwrap_err();
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert!(ctx.plugin("sibling").is_none());
    let parent = pipe(unit).with_plugin(plugin().on_failure(|e: ConveeError<()>, n: &u32| {
        assert_eq!(e.code(), "RT_PANIC");
        Ok::<_, ConveeError<()>>(n + 10)
    }));
    assert_eq!(parent(8).unwrap(), 18);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert_eq!(e.code(), "RT_PANIC");
    assert_eq!(e.trace.first().unwrap().phase, Phase::Error);
    let bad = try_step(|_: u32| -> Result<u32, u32> { std::panic::panic_any(0u8) })
        .with_plugin(plugin().recover(|_: u32| 3));
    assert_eq!(bad(0).unwrap_err().code(), "RT_PANIC");
}

#[test]
fn failed_finalizers_remain_visible_to_parent() {
    let cleanup = plugin().try_finally(|_: Context| Err("released"));
    let leaf = step(|x: u8| x).with_plugin(cleanup.clone());
    let parent = pipe(leaf).with_plugin(plugin().recover(|_: Infallible| 9));
    assert_eq!(parent(3).unwrap_err().code(), "RT_000");
    let recovered = parent.with_plugin(plugin().on_failure(
        |e: ConveeError<Infallible>, input: &u8| {
            assert_eq!(e.cleanup.len(), 1);
            Ok::<_, ConveeError<()>>(*input)
        },
    ));
    assert_eq!(recovered(3).unwrap(), 3);
    let child = try_step(|x: u8| Err::<u8, _>(x)).with_plugin(cleanup);
    let flow = pipe(child).with_plugin(plugin().recover(|_: u8| 5));
    assert_eq!(flow(1).unwrap_err().code(), "RT_000");
}

#[tokio::test]
async fn asynchronous_cleanup_and_recovery_use_current_run() {
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let ctx = Context::new(());
    let token = ctx.cancellation().clone();
    assert!(ctx.check_cancelled().is_ok());
    let waiter = async { token.cancelled().await };
    let cancel = async {
        tokio::task::yield_now().await;
        ctx.cancellation().cancel()
    };
    tokio::join!(waiter, cancel);
    token.cancelled().await;
    assert!(ctx.check_cancelled().is_err());
    let fail = async_step(|x: u8| async move { Err::<u8, u8>(x) }).with_plugin(
        plugin()
            .async_error(|e: ConveeError<u8>, i: Arc<u8>| async move {
                assert_eq!(e.domain(), Some(&*i));
                Ok::<_, ConveeError<u16>>(11)
            })
            .on_finally(move || {
                count.fetch_add(1, Ordering::SeqCst);
            }),
    );
    assert_eq!(fail(9).await.unwrap(), 11);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn async_hook_failure_diagnostics() {
    let fail = async_step(|x: u8| async move { Ok::<_, ()>(x) }).with_plugin(
        plugin()
            .async_output(|_: u8, _: Context| async move { Err::<u8, _>("bad") })
            .async_finally(|_: Context| async { Err("cleanup") }),
    );
    let e = fail(0).await.unwrap_err();
    assert_eq!(e.code(), "RT_000");
    assert_eq!(e.cleanup[0].cause::<&str>(), Some(&"cleanup"));
    let unit = pipe(step(|x: u8| x)).then(try_step(|x: u8| Err::<u8, _>(x)));
    assert_eq!(unit(3).unwrap_err().domain(), Some(&Either::Right(3)));
    let hook = plugin().on_input(|_: u8| -> u8 { panic!("{}", String::from("bad")) });
    let error = unit.with_plugin(hook)(1).unwrap_err();
    assert_eq!(error.code(), "RT_PANIC");
    assert_eq!(error.map(|_| 0).code(), "RT_PANIC");
    let nested = pipe(
        try_step(|_: u8| Err::<u8, _>(1u8))
            .with_plugin(plugin().try_finally(|_: Context| Err("end"))),
    )
    .with_plugin(plugin().on_error(|v: u8| Err::<u8, _>(u16::from(v))));
    assert_eq!(nested(1).unwrap_err().domain(), Some(&1u16));
}

#[tokio::test]
async fn panic_in_async_finalizer_is_isolated() {
    let unit = async_step(|x: u8| async move { Ok::<_, ()>(x) })
        .with_plugin(plugin().on_finally(|| panic!("panic in cleanup")))
        .with_plugin(plugin().async_finally(|_: Context| async move { Err("and fail after") }));
    let e = unit(4).await.unwrap_err();
    assert_eq!(e.cleanup.len(), 2);
    assert_eq!(e.cleanup[0].code, "RT_PANIC");
    let replace = try_step(|_: ()| Err::<u8, _>("bad"))
        .with_plugin(plugin().on_error(|_: &str| Ok::<u8, ()>(2)))
        .with_plugin(plugin().on_error(|_: ()| Err::<u8, _>("unreachable")));
    assert_eq!(replace(()).unwrap(), 2);
}

#[test]
fn unavailable_snapshots_and_cleanup_only_faults() {
    let unit = step(|v: usize| v);
    let ctx = Context::with_capture((), Capture::None);
    assert!(ctx.output_of(&unit).is_none());
    assert_eq!(unit.run_with(&ctx, 1).unwrap(), 1);
    assert!(ctx.output_of(&unit).is_none());
    let e = unit.with_plugin(plugin().try_finally(|_: Context| Err("cleanup")))(3).unwrap_err();
    assert!(e.domain().is_none());
}

#[test]
fn a_panicking_snapshot_clone_cannot_skip_cleanup() {
    struct Fragile;
    impl Clone for Fragile {
        fn clone(&self) -> Self {
            panic!("snapshot")
        }
    }
    let calls = Arc::new(AtomicUsize::new(0));
    let cleanup = calls.clone();
    let unit = step(|_: Fragile| ()).with_plugin(plugin().on_finally(move || {
        cleanup.fetch_add(1, Ordering::SeqCst);
    }));
    let ctx = Context::with_capture((), Capture::All);
    let failure = unit.run_with(&ctx, Fragile).unwrap_err();
    assert_eq!(failure.runtime_cause().unwrap().code, "RT_PANIC");
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    unit(Fragile).unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}

#[test]
fn fallible_gates_widen_errors_without_entering_recovery() {
    #[derive(Debug, PartialEq)]
    struct Authorization;
    #[derive(Debug, PartialEq)]
    struct Arithmetic;
    #[derive(Debug, PartialEq)]
    struct Limit;
    let base = try_step(|x: u8| 100u8.checked_div(x).ok_or(Arithmetic));
    let secured = base
        .with_plugin(plugin().try_input(|v: u8| if v == 1 { Err(Authorization) } else { Ok(v) }))
        .with_plugin(plugin().try_output(|v: u8| if v > 10 { Err(Limit) } else { Ok(v) }));
    let divide: Outcome<u8, Either<Limit, Either<Authorization, Arithmetic>>> = secured(0);
    assert_eq!(
        divide.unwrap_err().domain(),
        Some(&Either::Right(Either::Right(Arithmetic)))
    );
    assert_eq!(
        secured(1).unwrap_err().domain(),
        Some(&Either::Right(Either::Left(Authorization)))
    );
    assert_eq!(secured(2).unwrap_err().domain(), Some(&Either::Left(Limit)));
    let recovered = secured.with_plugin(plugin().recover(|_: Arithmetic| 7));
    assert_eq!(recovered(0).unwrap(), 7);
    assert_eq!(
        recovered(1).unwrap_err().domain(),
        Some(&Either::Right(Either::Left(Authorization)))
    );
    assert_eq!(
        recovered(2).unwrap_err().domain(),
        Some(&Either::Left(Limit))
    );
    assert_eq!(recovered(10).unwrap(), 10);
    assert_eq!(base(1).unwrap(), 100);
    assert_eq!(base(0).unwrap_err().domain(), Some(&Arithmetic));
}

#[test]
fn scoped_hooks_share_invocation_state_and_retain_only_explicit_state() {
    struct Config {
        limit: u8,
        released: AtomicUsize,
    }
    let ctx = Context::new(Config {
        limit: 9,
        released: AtomicUsize::new(0),
    });
    let rules = plugin()
        .named("rules")
        .on_input_with(|v: u8, c: &Context<Config>| {
            assert_eq!(c.current().frame.phase, Phase::Input);
            assert!(c.invocation().is_empty());
            c.invocation().set("received", v);
            v.saturating_add(1)
        })
        .on_error_with(|e: &str, i: &u8, c: &Context<Config>| {
            assert_eq!(c.current().frame.phase, Phase::Error);
            assert_eq!(e, "over");
            assert_eq!(*i, *c.invocation().get::<u8>("received").unwrap() + 1);
            if *i == 10 {
                Ok(c.state().limit)
            } else {
                Err(*i)
            }
        })
        .on_output_with(|n: u8, c: &Context<Config>| {
            assert_eq!(c.current().frame.phase, Phase::Output);
            c.local().set("last", n);
            n * 2
        })
        .on_finally_with(|c: &Context<Config>| {
            assert_eq!(c.current().frame.phase, Phase::Finally);
            assert!(c.invocation().remove::<u8>("received").is_some());
            c.state().released.fetch_add(1, Ordering::SeqCst);
        });
    let unit = try_step_with(|v: u8, c: &Context<Config>| {
        if v > c.state().limit {
            Err("over")
        } else {
            Ok(v)
        }
    })
    .with_plugin(rules.clone());
    assert_eq!(unit.run_with(&ctx, 1).unwrap(), 4);
    assert_eq!(unit.run_with(&ctx, 9).unwrap(), 18);
    assert_eq!(unit.run_with(&ctx, 10).unwrap_err().domain(), Some(&11));
    assert_eq!(
        ctx.plugin_state(rules.id()).get::<u8>("last").as_deref(),
        Some(&9)
    );
    assert_eq!(ctx.state().released.load(Ordering::SeqCst), 3);
    assert_eq!(unit.plugins()[0].phases.len(), 4);
}

#[test]
fn unwinding_recovery_preserves_child_cleanup_and_enclosing_cleanup() {
    let child = try_step(|_: ()| Err::<u8, _>("bad"))
        .named("decode")
        .with_plugin(plugin().try_finally(|_: Context| Err("child")));
    let parent = pipe(child)
        .named("parent")
        .with_plugin(
            plugin()
                .named("broken")
                .on_error(|_: &str| -> Result<u8, ()> { panic!("unexpected recovery failure") }),
        )
        .with_plugin(plugin().recover(|_: ()| panic!("no sibling recovery")))
        .with_plugin(plugin().try_finally(|_: Context| Err("parent")));
    let err = parent(()).unwrap_err();
    assert_eq!(err.code(), "RT_000");
    assert_eq!(
        err.runtime_cause().unwrap().frame.plugin.as_deref(),
        Some("broken")
    );
    assert_eq!(err.trace[0].phase, Phase::Error);
    assert_eq!(err.trace[1].step.as_ref(), "decode");
    assert_eq!(err.trace[2].step.as_ref(), "parent");
    let causes: Vec<_> = err
        .cleanup
        .iter()
        .map(|d| *d.cause::<&str>().unwrap())
        .collect();
    assert_eq!(causes, ["child", "parent"]);
}
