use convee::prelude::*;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

struct Hostile;
impl std::fmt::Debug for Hostile {
    fn fmt(&self, _: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        panic!("formatter bug")
    }
}

#[test]
fn display_panics_never_prevent_cleanup_or_lose_typed_errors() {
    let called = Arc::new(AtomicUsize::new(0));
    let counter = called.clone();
    let failing = try_step(|_: ()| Err::<u8, _>(Hostile)).with_plugin(plugin().try_finally(
        move |_: Context| {
            counter.fetch_add(1, Ordering::Relaxed);
            Err(Hostile)
        },
    ));
    let error = failing(()).unwrap_err();
    assert!(error.domain().is_some());
    assert!(error.cleanup[0].cause::<Hostile>().is_some());
    let report = error.report();
    assert_eq!(report.primary.as_deref(), Some("diagnostic unavailable"));
    assert_eq!(report.cleanup[0].message, "diagnostic unavailable");
    assert_eq!(called.load(Ordering::Relaxed), 1);
    let panic = try_step(|_: ()| -> Result<u8, Hostile> { panic!("intentional") });
    assert!(
        panic(())
            .unwrap_err()
            .report()
            .primary
            .unwrap()
            .contains("RT_PANIC")
    );
}

#[test]
fn the_logging_projection_is_bounded_and_keeps_utf8_intact() {
    let long = "🌍".repeat(4000);
    let basic = try_step(|v: String| Err::<String, _>(v)).named(long.clone());
    let mut failure = basic.with_plugin(
        plugin()
            .named(long.clone())
            .try_finally(|_: Context| Err("fail")),
    )(long)
    .unwrap_err();
    failure.trace.resize(130, failure.trace[0].clone());
    failure.cleanup.resize(120, failure.cleanup[0].clone());
    let report = failure.report();
    assert_eq!(report.code, "RT_000");
    assert_eq!(report.omitted, 50);
    assert_eq!(report.trace.len(), 100);
    assert_eq!(report.cleanup.len(), 100);
    assert_eq!(report.primary.as_ref().unwrap().chars().count(), 1024);
    assert_eq!(report.trace[0].step.chars().count(), 1024);
    assert_eq!(
        report.cleanup[0]
            .frame
            .plugin
            .as_ref()
            .unwrap()
            .chars()
            .count(),
        1024
    );
    assert_eq!(failure.cleanup.len(), 120);
    #[cfg(feature = "serde")]
    {
        let encoded = serde_json::to_value(&report).unwrap();
        assert_eq!(encoded["omitted"], 50);
        assert_eq!(encoded["cleanup"][0]["frame"]["phase"], "Finally");
    }
}

#[test]
fn failed_formatter_without_overflow_produces_a_safe_placeholder() {
    struct Unprintable;
    impl std::fmt::Debug for Unprintable {
        fn fmt(&self, _: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            Err(std::fmt::Error)
        }
    }
    let bad = try_step(|_: ()| Err::<(), _>(Unprintable));
    assert_eq!(
        bad(()).unwrap_err().report().primary.as_deref(),
        Some("diagnostic unavailable")
    );
}

#[test]
fn sdk_errors_support_question_mark_and_typed_source_inspection() {
    use convee::{Cancelled, RuntimeError, ownership::OwnerError, pipe::DuplicateId};
    use std::error::Error;
    fn check(error: &dyn Error, part: &str) {
        assert!(error.to_string().contains(part));
    }
    fn check_cancel(token: &Cancellation) -> Result<(), Box<dyn Error>> {
        token.check()?;
        Ok(())
    }
    let token = Cancellation::default();
    token.cancel();
    let error = check_cancel(&token).unwrap_err();
    assert!(error.downcast_ref::<Cancelled>().is_some());
    check(&*error, "cancelled");
    check(&RuntimeError::Missing, "adapter");
    check(&RuntimeError::Shutdown, "stopped");
    check(&RuntimeError::Rejected("saturated".into()), "saturated");
    check(&OwnerError::Capacity, "capacity");
    check(&OwnerError::Configuration, "limits");
    check(&OwnerError::Closed, "closed");
    check(&OwnerError::Cleanup("dispose".into()), "dispose");
    check(&DuplicateId("child".into()), "child");
    let panic = try_step(|_: ()| -> Result<u8, Hostile> { panic!("body") });
    let error = panic(()).unwrap_err();
    check(error.source().unwrap(), "RT_PANIC");
    let step = try_step(|_: ()| Err::<u8, _>(Hostile));
    let failure = step(()).unwrap_err();
    check(&failure, "diagnostic unavailable");
    assert!(failure.source().is_none());
    let cleanup = step.with_plugin(plugin().try_finally(|_: Context| Err("dispose")));
    let error = cleanup(()).unwrap_err();
    let d = error
        .source()
        .unwrap()
        .downcast_ref::<convee::Diagnostic>()
        .unwrap();
    assert_eq!(d.cause::<&str>(), Some(&"dispose"));
}

#[cfg(feature = "parallel")]
#[test]
fn native_worker_sources_keep_task_diagnostics() {
    use std::error::Error;
    let error = try_step(|_: ()| Err::<(), _>(17))(()).unwrap_err();
    let worker = WorkerError::Task(Box::new(error));
    assert!(worker.to_string().contains("17"));
    assert_eq!(
        worker
            .source()
            .unwrap()
            .downcast_ref::<convee::ConveeError<i32>>()
            .unwrap()
            .domain(),
        Some(&17)
    );
    let start = WorkerError::<i32>::Startup("broken init".into());
    assert!(start.to_string().contains("broken init"));
    assert!(start.source().is_none());
    assert_eq!(WorkerError::<i32>::Timeout.to_string(), "WRK_TIMEOUT");
}

#[cfg(feature = "wasm")]
#[test]
fn guest_errors_link_combined_faults_and_preserve_the_application_payload() {
    use convee::wasm::Fault;
    use std::error::Error;
    let fault = Fault::cleanup(
        Fault::new("WASM_TRAP", "failed execution"),
        Fault::new("DISPOSE", "failed release"),
    );
    let error = WasmError::<Hostile>::from(fault);
    assert!(error.to_string().contains("WASM_CLEANUP"));
    let source = error.source().unwrap().downcast_ref::<Fault>().unwrap();
    assert_eq!(source.causes[1].code, "DISPOSE");
    assert!(source.source().unwrap().to_string().contains("WASM_TRAP"));
    assert!(source.source().unwrap().source().is_none());
    let application = WasmError::Application(Hostile);
    assert!(application.to_string().contains("diagnostic unavailable"));
    assert!(application.source().is_none());
}

#[cfg(feature = "serde")]
#[test]
fn typed_causes_round_trip_as_reports_without_serializing_the_native_payload() {
    use std::{fmt, sync::Weak};

    fn check<T: convee::Domain>(value: T) {
        let original = Arc::new(value);
        let cause = original.clone();
        let inner = try_step(move |_: ()| Err::<(), _>(cause.clone())).named("nested");
        let failure = pipe(inner).named("root")(()).unwrap_err();
        assert!(Arc::ptr_eq(failure.domain().unwrap(), &original));
        let json = serde_json::to_string(&failure.report()).unwrap();
        let report: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(report["code"], "DOMAIN");
        assert_eq!(report["trace"][0]["step"], "nested");
        assert_eq!(report["trace"][1]["step"], "root");
        assert!(report["primary"].as_str().unwrap().chars().count() <= 1024);
        assert_eq!(report["cleanup"], serde_json::json!([]));
        assert!(Arc::ptr_eq(failure.domain().unwrap(), &original));
    }
    struct Node {
        parent: Weak<Node>,
        visits: Arc<AtomicUsize>,
    }
    impl fmt::Debug for Node {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("opaque graph")
        }
    }
    impl serde::Serialize for Node {
        fn serialize<S: serde::Serializer>(&self, _: S) -> Result<S::Ok, S::Error> {
            self.visits.fetch_add(1, Ordering::SeqCst);
            panic!("application serialization is outside the diagnostic boundary")
        }
    }
    let visits = Arc::new(AtomicUsize::new(0));
    let node = Arc::new_cyclic(|parent| Node {
        parent: parent.clone(),
        visits: visits.clone(),
    });
    let weak = node.parent.clone();
    check(node);
    assert!(weak.upgrade().is_none());
    assert_eq!(visits.load(Ordering::SeqCst), 0);
    check(());
    check(None::<u8>);
    check(serde_json::Value::Null);
    check(u128::MAX);
    check(std::any::TypeId::of::<u8>());
    check((|| 3) as fn() -> i32);
    check(std::io::Error::other("failed"));
    check(try_step(|_: ()| Err::<(), _>("nested"))(()).unwrap_err());
    check(serde_json::json!({"code": "custom", "message": "shape"}));
    check((2u128, None::<u8>, "text"));
    check(f64::NAN);
    check(f64::INFINITY);
    check(Hostile);

    let cleanup = step(|_: ()| ()).with_plugin(plugin().try_finally(|_: Context| Err("release")));
    let json = serde_json::to_value(cleanup(()).unwrap_err().report()).unwrap();
    assert!(json["primary"].is_null());
    assert_eq!(json["cleanup"][0]["frame"]["phase"], "Finally");
}

#[test]
fn diagnostic_limits_are_inclusive_per_list_even_with_large_siblings() {
    let base = try_step(|_: ()| Err::<(), _>("domain"))
        .named("body")
        .with_plugin(plugin().named("release").try_finally(|_: Context| Err(7)));
    let original = base(()).unwrap_err();
    for traces in [0usize, 99, 100, 101, 1000] {
        for cleanups in [0usize, 99, 100, 101, 1001] {
            let mut error = original.clone();
            error.trace.resize(traces, original.trace[0].clone());
            error.cleanup.resize(cleanups, original.cleanup[0].clone());
            let report = error.report();
            assert_eq!(report.trace.len(), traces.min(100));
            assert_eq!(report.cleanup.len(), cleanups.min(100));
            assert_eq!(
                report.omitted,
                traces.saturating_sub(100) + cleanups.saturating_sub(100)
            );
            assert_eq!(report.code, if cleanups > 0 { "RT_000" } else { "DOMAIN" });
            assert_eq!(report.primary.as_deref(), Some("\"domain\""));
            assert_eq!(error.trace.len(), traces);
            assert_eq!(error.cleanup.len(), cleanups);
        }
    }
}

#[test]
fn panic_diagnostics_keep_typed_hook_and_target_locations() {
    for named in [false, true] {
        let hook = plugin().on_input(|_: i32| -> i32 { std::panic::panic_any(13) });
        let hook = if named { hook.named("gate") } else { hook };
        let id = hook.id().to_owned();
        let unit = step(|n: i32| n).named("target").with_plugin(hook);
        let failure = unit(3).unwrap_err();
        let cause = failure.runtime_cause().unwrap();
        assert_eq!(cause.code, "RT_PANIC");
        assert_eq!(cause.frame.plugin.as_deref(), Some(id.as_str()));
        assert_eq!(cause.frame.step.as_ref(), "target");
        assert_eq!(cause.frame.phase, Phase::Input);
        assert!(cause.message.contains("non-string panic"));
        assert!(failure.domain().is_none());
        let mapped: ConveeError<()> = failure.map(|source| match source {});
        assert_eq!(mapped.report().trace[0].phase, Phase::Input);
    }
}

#[test]
fn projections_preserve_root_identity_and_distinguish_every_execution_boundary() {
    use convee::FrameKind;
    for policy in [Capture::None, Capture::Outputs, Capture::All] {
        let origin = Context::with_capture((), policy);
        let child = origin.fork((), policy).fork((), policy);
        let root = child.current().frame;
        assert_eq!(root.kind, FrameKind::Root);
        assert_eq!(root.root_run_id, origin.run_id());
        assert_eq!(root.run_id, child.run_id());
        assert_ne!(child.run_id(), origin.run_id());

        let fail = try_step(|_: ()| Err::<(), _>("bad")).named("validate");
        let pipeline = pipe(fail)
            .named("checkout")
            .with_plugin(plugin().named("release").try_finally(|_: Context| Err(7)));
        let error = pipeline.run_with(&child, ()).unwrap_err();
        assert_eq!(error.domain(), Some(&"bad"));
        let report = error.report();
        assert_eq!(report.trace.len(), 2);
        let leaf = &report.trace[0];
        let parent = &report.trace[1];
        let cleanup = &report.cleanup[0].frame;
        assert_eq!(leaf.kind, FrameKind::Step);
        assert_eq!(parent.kind, FrameKind::Pipe);
        assert_eq!(cleanup.kind, FrameKind::Plugin);
        assert_eq!(cleanup.plugin.as_deref(), Some("release"));
        assert_eq!(cleanup.step, "checkout");
        assert_ne!(leaf.invocation_id, parent.invocation_id);
        assert_eq!(parent.invocation_id, cleanup.invocation_id);
        for frame in [leaf, parent, cleanup] {
            assert_eq!(frame.root_run_id, origin.run_id());
            assert_eq!(frame.run_id, child.run_id());
        }
        assert_eq!(child.get("checkout").unwrap().frame.kind, FrameKind::Pipe);
        assert!(origin.all().is_empty());
        #[cfg(feature = "serde")]
        {
            let json = serde_json::to_value(&report).unwrap();
            assert_eq!(json["trace"][0]["root_run_id"], origin.run_id());
            assert_eq!(json["trace"][1]["kind"], "Pipe");
            assert_eq!(json["cleanup"][0]["frame"]["kind"], "Plugin");
        }
    }
}

#[cfg(all(feature = "parallel", feature = "tokio"))]
#[tokio::test]
async fn a_worker_error_report_retains_its_callers_root_after_the_pool_is_gone() {
    let child = pipe(try_step(|_: ()| Err::<(), _>("bad")).named("read")).named("parse");
    let operation = parallel(worker(child))
        .collect()
        .split(|handle, (): ()| handle.job(()))
        .join(|v| v);
    let parent = Context::new(());
    let job = operation.run_with(&parent, ()).await.unwrap().unwrap_err();
    let task = job.error.domain().unwrap().task_error().unwrap();
    let report = task.report();
    assert_eq!(report.trace.len(), 2);
    for frame in &report.trace {
        assert_ne!(frame.run_id, parent.run_id());
        assert_eq!(frame.root_run_id, parent.run_id());
        assert_eq!(frame.run_id, report.trace[0].run_id);
    }
    assert_eq!(report.trace[0].kind, convee::FrameKind::Step);
    assert_eq!(report.trace[1].kind, convee::FrameKind::Pipe);
    assert!(parent.get("read").is_none());
}
