use convee::prelude::*;
use std::sync::{Arc, Mutex};

#[test]
fn effective_input_recovery_and_order() {
    let base = try_step(|n: i32| Err::<i32, _>(n)).named("start");
    let before = plugin().on_input(|n: i32| n + 1).named("increment");
    let after = plugin().on_output(|n: i32| n * 3);
    let ctx = Context::with_capture((), Capture::All);
    let configured = base
        .with_plugin(before)
        .with_plugin(plugin().on_error(|n: i32| Err::<i32, _>(n.to_string())))
        .with_plugin(plugin().on_error_with_input(|e: String, i: &i32| {
            assert_eq!(e, "6");
            Ok::<_, ()>(*i + 1)
        }))
        .with_plugin(after);
    assert_eq!(configured.run_with(&ctx, 5).unwrap(), 21);
    assert_eq!(base(5).unwrap_err().domain(), Some(&5));
    assert_eq!(ctx.get("start").unwrap().input::<i32>(), Some(&6));
    assert_eq!(ctx.output_of(&base).as_deref(), Some(&21));
    assert!(ctx.previous().unwrap().error.is_some());
}

#[test]
fn cleanup_keeps_the_first_error_and_runs_skipped_registrations() {
    let log = Arc::new(Mutex::new(vec![]));
    let cleanup = |id: usize| {
        let log = log.clone();
        plugin().try_finally(move |_: Context| {
            log.lock().unwrap().push(id);
            Err(id)
        })
    };
    let step = step(|v: i32| v)
        .with_plugin(cleanup(1))
        .with_plugin(plugin().try_input(|_: i32| Err::<i32, _>("input")))
        .with_plugin(cleanup(2));
    let error = step(5).unwrap_err();
    assert_eq!(error.code(), "RT_000");
    assert_eq!(error.cleanup.len(), 2);
    assert_eq!(error.cleanup[0].cause::<usize>(), Some(&1));
    assert_eq!(*log.lock().unwrap(), vec![1, 2]);
    assert_eq!(error.trace[0].phase, Phase::Input);
}

#[tokio::test]
async fn async_driver_preserves_hook_order() {
    let task = async_step(|n: i32| async move { Ok::<_, ()>(n + 3) }).with_plugin(
        plugin()
            .async_input(|n: i32, _: Context| async move { Ok::<_, ()>(n * 2) })
            .async_output(|n: i32, _: Context| async move { Ok::<_, ()>(n * 3) })
            .async_finally(|_: Context| async {
                tokio::task::yield_now().await;
                Ok::<_, ()>(())
            }),
    );
    assert_eq!(task(3).await.unwrap(), 27);
}
