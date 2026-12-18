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
