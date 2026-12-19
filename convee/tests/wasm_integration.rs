#![cfg(feature = "wasm")]

use convee::{
    prelude::*,
    wasm::{Bindings, Fault, Session},
};
use futures::FutureExt;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst},
};

#[test]
fn adapter_faults_limit_characters_without_splitting_unicode() {
    for count in [0, 1023, 1024, 1025, 5000] {
        let detail = "界".repeat(count);
        let fault = Fault::new("WASM_LOAD", &detail);
        assert_eq!(fault.message.as_ref(), "界".repeat(count.min(1024)));
        assert!(fault.causes.is_empty());
    }
}

#[tokio::test]
async fn binding_can_move_an_owned_buffer_without_copying_into_history() {
    #[derive(Debug)]
    struct Payload(Arc<AtomicUsize>);

    impl Clone for Payload {
        fn clone(&self) -> Self {
            self.0.fetch_add(1, SeqCst);
            Self(self.0.clone())
        }
    }

    let module = wasm(Counts::default());
    let owner = module.persistent(Policy::default());
    let fresh = module.fresh();
    for exports in [&fresh, &*owner] {
        let echo = exports.step::<Payload, Payload, ()>("echo", |_, v| Ok(v));
        let ctx = Context::with_capture((), Capture::None);
        let value = echo.run_with(&ctx, Payload(Arc::default())).await.unwrap();
        assert_eq!(value.0.load(SeqCst), 0);
        let observed = echo.with_plugin(plugin().on_input_with(|v: Payload, c: &Context| {
            assert!(c.current().input::<Payload>().is_some());
            v
        }));
        let value = observed.run_with(&ctx, value).await.unwrap();
        assert_eq!(value.0.load(SeqCst), 3);
        assert!(ctx.output_of(&echo).is_none());
    }
    owner.close().await.unwrap();
}

#[derive(Clone, Default)]
struct Counts {
    loads: Arc<AtomicUsize>,
    starts: Arc<AtomicUsize>,
    disposals: Arc<AtomicUsize>,
    fail_load: Arc<AtomicBool>,
    during_load: Option<Arc<dyn Fn() + Send + Sync>>,
    during_start: Option<Arc<dyn Fn() + Send + Sync>>,
    fail_begin: Arc<AtomicBool>,
    fail_cleanup: Arc<AtomicBool>,
    fail_start: Arc<AtomicBool>,
    fail_release: Arc<AtomicBool>,
}

struct Instance {
    counts: Counts,
    value: u8,
}

impl Bindings for Counts {
    type Prepared = ();
    type Guest = Instance;
    fn prepare(&self) -> Result<(), Fault> {
        self.loads.fetch_add(1, SeqCst);
        if let Some(f) = &self.during_load {
            f()
        }
        if self.fail_load.swap(false, SeqCst) {
            return Err(Fault::new("WASM_LOAD", "transient"));
        }
        Ok(())
    }
    fn instantiate(&self, _: &()) -> Result<Instance, Fault> {
        self.starts.fetch_add(1, SeqCst);
        if let Some(f) = &self.during_start {
            f()
        }
        if self.fail_cleanup.swap(false, SeqCst) {
            return Err(Fault::cleanup(
                Fault::new("START", "init"),
                Fault::new("ROLLBACK", "unreleased"),
            ));
        }
        if self.fail_start.swap(false, SeqCst) {
            return Err(Fault::new("WASM_STARTUP", "setup"));
        }
        Ok(Instance {
            counts: self.clone(),
            value: 0,
        })
    }
}
impl Session for Instance {
    fn begin_call(&mut self) -> Result<(), Fault> {
        if self.counts.fail_begin.swap(false, SeqCst) {
            return Err(Fault::new("WASM_BUDGET", "budget"));
        }
        Ok(())
    }
    fn dispose(self) -> Result<(), Fault> {
        self.counts.disposals.fetch_add(1, SeqCst);
        if self.counts.fail_release.load(SeqCst) {
            return Err(Fault::new("WASM_CLEANUP", "dispose"));
        }
        Ok(())
    }
}

fn add(s: &mut Instance, delta: u8) -> Result<u8, WasmError<u8>> {
    match delta {
        0 => Err(WasmError::Application(0)),
        254 => panic!("unexpected exception"),
        255 => Err(Fault::new("WASM_TRAP", "invalid memory").into()),
        _ => {
            s.value += delta;
            Ok(s.value)
        }
    }
}

#[tokio::test]
async fn code_preparation_is_shared_but_fresh_guests_are_not() {
    let c = Counts::default();
    let module = wasm(c.clone());
    assert_eq!(c.loads.load(SeqCst), 0);
    c.fail_load.store(true, SeqCst);
    let failure = module.clone().eager().await.err().unwrap();
    assert_eq!(failure.to_string(), "WASM_LOAD transient");
    let a = module.fresh();
    let b = module.clone().fresh();
    let (one, two) = tokio::join!(a.preload(), b.preload());
    one.unwrap();
    two.unwrap();
    assert_eq!(c.starts.load(SeqCst), 0);
    assert_eq!(c.loads.load(SeqCst), 2);
    let increment = a.step("increment", add);
    let observed = c.clone();
    let version = increment.with_plugin(plugin().on_finally(move || {
        assert!(observed.disposals.load(SeqCst) < observed.starts.load(SeqCst))
    }));
    for n in 1..=5 {
        assert_eq!(version(n).await.unwrap(), n);
        assert_eq!(c.disposals.load(SeqCst), usize::from(n));
    }
    let trap = b.step("trap", add);
    assert_eq!(
        trap(255).await.unwrap_err().domain().unwrap().code(),
        "WASM_TRAP"
    );
    assert_eq!(c.disposals.load(SeqCst), 6);
    assert_eq!(c.loads.load(SeqCst), 2);
}

#[tokio::test]
async fn persistent_guest_uses_typed_application_errors_and_finite_restart_budget() {
    let c = Counts::default();
    let owner = wasm(c.clone())
        .max_restarts(2)
        .persistent(Policy::default().reopen_on_use(true));
    owner.ready().await.unwrap();
    let inc = owner.step("add", add);
    let second = owner.step("second", add);
    assert_eq!(inc(2).await.unwrap(), 2);
    assert_eq!(second(1).await.unwrap(), 3);
    assert_eq!(
        inc(0).await.unwrap_err().domain(),
        Some(&WasmError::Application(0))
    );
    assert_eq!(
        inc(0).await.unwrap_err().domain().unwrap().code(),
        "WASM_APPLICATION"
    );
    assert_eq!(inc(1).await.unwrap(), 4);
    let recovered = inc.with_plugin(plugin().recover(|_: WasmError<u8>| 42));
    assert_eq!(recovered(254).await.unwrap(), 42);
    assert_eq!(c.disposals.load(SeqCst), 1);
    c.fail_start.store(true, SeqCst);
    // A failed replacement consumes a start, with no replay of the failed export.
    assert_eq!(inc(1).await.unwrap(), 1);
    assert_eq!(c.starts.load(SeqCst), 3);
    assert_eq!(
        inc(255).await.unwrap_err().domain().unwrap().code(),
        "WASM_TRAP"
    );
    assert_eq!(
        inc(1).await.unwrap_err().domain().unwrap().code(),
        "WASM_UNAVAILABLE"
    );
    assert_eq!(
        inc(1).await.unwrap_err().domain().unwrap().code(),
        "WASM_UNAVAILABLE"
    );
    owner.close().await.unwrap();
    assert_eq!(inc(1).await.unwrap(), 1);
    assert_eq!(owner.status().generation, 2);
    owner.dispose().await.unwrap();
    assert_eq!(
        inc(1).await.unwrap_err().domain().unwrap().code(),
        "WASM_CLOSED"
    );
    assert_eq!(owner.preload().await.unwrap_err().code, "WASM_CLOSED");
    assert_eq!(owner.ready().await.unwrap_err().code, "WASM_CLOSED");
}

#[tokio::test]
async fn startup_failure_cleanup_and_terminal_disposal() {
    let c = Counts::default();
    let module = wasm(c.clone());
    c.fail_start.store(true, SeqCst);
    let owner = module.persistent(Policy::default().reopen_on_use(true));
    assert_eq!(owner.ready().await.unwrap_err().code, "WASM_STARTUP");
    assert_eq!(owner.ready().await.unwrap_err().code, "WASM_UNAVAILABLE");
    owner.close().await.unwrap();
    let call = owner.step("increment", add);
    assert_eq!(call(1).await.unwrap(), 1);
    c.fail_release.store(true, SeqCst);
    let err = call(255).await.unwrap_err();
    let WasmError::Fault(failure) = err.domain().unwrap() else {
        panic!()
    };
    assert_eq!(failure.code, "WASM_CLEANUP");
    assert_eq!(failure.causes[0].code, "WASM_TRAP");
    assert_eq!(failure.causes[1].code, "WASM_CLEANUP");
    assert_eq!(owner.close().await.unwrap_err().code, "WASM_CLEANUP");
    assert_eq!(
        call(1).await.unwrap_err().domain().unwrap().code(),
        "WASM_CLEANUP"
    );
    let fresh = module.fresh().step("increment", add);
    assert_eq!(fresh(1).await.unwrap_err().code(), "RT_000");
    assert_eq!(fresh(255).await.unwrap_err().code(), "RT_000");
    let invalid = module.max_pending(0).persistent(Policy::default());
    assert_eq!(invalid.ready().await.unwrap_err().code, "WASM_CONFIG");
}

#[tokio::test]
async fn own_host_callbacks_cannot_reenter_guest() {
    let owner = Arc::new(wasm(Counts::default()).persistent(Policy::default()));
    let other = owner.clone();
    let nested = owner.step("nested", add);
    let outer = owner.step("reentry", move |_: &mut Instance, _: ()| {
        let fail = nested(1).now_or_never().unwrap().unwrap_err();
        assert_eq!(fail.domain().unwrap().code(), "WASM_REENTRANT");
        assert_eq!(
            other.ready().now_or_never().unwrap().unwrap_err().code,
            "WASM_REENTRANT"
        );
        assert_eq!(
            other.close().now_or_never().unwrap().unwrap_err().code,
            "WASM_REENTRANT"
        );
        assert_eq!(
            other.dispose().now_or_never().unwrap().unwrap_err().code,
            "WASM_REENTRANT"
        );
        assert_eq!(
            other.preload().now_or_never().unwrap().unwrap_err().code,
            "WASM_REENTRANT"
        );
        Ok::<_, WasmError<u8>>(1)
    });
    assert_eq!(outer(()).await.unwrap(), 1);
    owner.dispose().await.unwrap();
}

#[tokio::test]
async fn shared_capacity_spans_outer_hooks_and_close_waits_for_finalizers() {
    let owner = wasm(Counts::default())
        .max_pending(1)
        .persistent(Policy::default());
    let ready = Arc::new(tokio::sync::Notify::new());
    let gate = Arc::new(tokio::sync::Notify::new());
    let (entered, proceed) = (ready.clone(), gate.clone());
    let other = owner.step("other", add);
    let blocked = owner
        .step("blocked", add)
        .with_plugin(plugin().async_finally(move |_: Context| {
            let (a, b) = (entered.clone(), proceed.clone());
            async move {
                a.notify_one();
                b.notified().await;
                Ok::<_, ()>(())
            }
        }));
    let running = tokio::spawn(blocked(1));
    ready.notified().await;
    assert_eq!(
        other(2).await.unwrap_err().domain().unwrap().code(),
        "WASM_CAPACITY"
    );
    let mut close = Box::pin(owner.close());
    assert!(futures::poll!(&mut close).is_pending());
    assert_eq!(
        other(1).await.unwrap_err().domain().unwrap().code(),
        "WASM_CLOSED"
    );
    gate.notify_one();
    assert_eq!(running.await.unwrap().unwrap(), 1);
    close.await.unwrap();
    assert_eq!(owner.status().active, 0);
}

#[test]
fn retained_step_observes_drop_without_reopening() {
    let retained = {
        let owner = wasm(Counts::default()).persistent(Policy::default().reopen_on_use(true));
        owner.step("run", add)
    };
    let e = retained(1).now_or_never().unwrap().unwrap_err();
    assert_eq!(e.domain().unwrap().code(), "WASM_CLOSED");
}

#[tokio::test]
async fn first_call_load_and_startup_errors_preserve_recovery_boundary() {
    let c = Counts::default();
    let module = wasm(c.clone());
    c.fail_load.store(true, SeqCst);
    let owner = module.persistent(Policy::default().reopen_on_use(true));
    let inc = owner.step("add", add);
    assert_eq!(
        inc(1).await.unwrap_err().domain().unwrap().code(),
        "WASM_LOAD"
    );
    module.eager().await.unwrap();
    c.fail_start.store(true, SeqCst);
    assert_eq!(
        inc(1).await.unwrap_err().domain().unwrap().code(),
        "WASM_STARTUP"
    );
    assert_eq!(
        inc(2).await.unwrap_err().domain().unwrap().code(),
        "WASM_UNAVAILABLE"
    );
    owner.close().await.unwrap();
    assert_eq!(inc(2).await.unwrap(), 2);
}

#[tokio::test]
async fn idle_timer_failure_during_ready_retires_the_guest() {
    struct Broken;
    impl Runtime for Broken {
        fn spawn(&self, _: convee::runtime::Task) -> Result<(), convee::RuntimeError> {
            Err(convee::RuntimeError::Shutdown)
        }
        fn sleep(&self, _: std::time::Duration) -> convee::runtime::Task {
            Box::pin(std::future::pending())
        }
    }
    let c = Counts::default();
    let owner = wasm(c.clone())
        .persistent(Policy::default().idle_timeout(std::time::Duration::from_secs(1)));
    let err = owner
        .ready_with(&Context::new(()).with_runtime(Broken))
        .await
        .unwrap_err();
    assert_eq!(err.code, "WASM_CONFIG");
    assert_eq!(c.disposals.load(SeqCst), 1);
    assert_eq!(owner.ready().await.unwrap_err().code, "WASM_CLOSED");
}

#[test]
fn preparation_callback_cannot_wait_on_its_own_loader_or_owner() {
    type Owner = convee::wasm::Persistent<Counts>;
    let handle = Arc::new(std::sync::OnceLock::<std::sync::Weak<Owner>>::new());
    let observe = handle.clone();
    let load = Counts {
        during_load: Some(Arc::new(move || {
            let o = observe.get().unwrap().upgrade().unwrap();
            assert_eq!(
                o.close().now_or_never().unwrap().unwrap_err().code,
                "WASM_REENTRANT"
            );
            assert_eq!(
                o.dispose().now_or_never().unwrap().unwrap_err().code,
                "WASM_REENTRANT"
            );
            assert_eq!(
                o.preload().now_or_never().unwrap().unwrap_err().code,
                "WASM_REENTRANT"
            );
        })),
        ..Counts::default()
    };
    let module = wasm(load);
    let owner = Arc::new(module.persistent(Policy::default()));
    handle.set(Arc::downgrade(&owner)).unwrap();
    owner.ready().now_or_never().unwrap().unwrap();
}

#[tokio::test]
async fn overlapping_preloads_share_both_success_and_error_and_can_retry() {
    use std::sync::Barrier;
    for fail in [false, true] {
        let barrier = Arc::new(Barrier::new(2));
        let b = barrier.clone();
        let once = AtomicBool::new(true);
        let c = Counts {
            during_load: Some(Arc::new(move || {
                if once.swap(false, SeqCst) {
                    b.wait();
                    b.wait();
                }
            })),
            ..Counts::default()
        };
        c.fail_load.store(fail, SeqCst);
        let module = wasm(c.clone());
        let first = module.clone();
        let handle = std::thread::spawn(move || first.preload().now_or_never().unwrap());
        barrier.wait();
        let mut second = Box::pin(module.preload());
        assert!(futures::poll!(&mut second).is_pending());
        barrier.wait();
        let result = handle.join().unwrap();
        assert_eq!(result.is_err(), fail);
        assert_eq!(second.await, result);
        assert_eq!(c.loads.load(SeqCst), 1);
        module.preload().await.unwrap();
        assert_eq!(c.loads.load(SeqCst), if fail { 2 } else { 1 });
    }
}

#[tokio::test]
async fn a_failed_last_replacement_exhausts_the_budget() {
    let c = Counts::default();
    let owner = wasm(c.clone())
        .max_restarts(1)
        .persistent(Policy::default());
    let run = owner.step("increment", add);
    assert_eq!(
        run(255).await.unwrap_err().domain().unwrap().code(),
        "WASM_TRAP"
    );
    c.fail_start.store(true, SeqCst);
    let err = run(1).await.unwrap_err();
    let WasmError::Fault(failure) = err.domain().unwrap() else {
        panic!()
    };
    assert_eq!(failure.code, "WASM_UNAVAILABLE");
    assert_eq!(failure.causes[0].code, "WASM_STARTUP");
    assert_eq!(
        run(2).await.unwrap_err().domain().unwrap().code(),
        "WASM_UNAVAILABLE"
    );
    assert_eq!(c.starts.load(SeqCst), 2);
    owner.close().await.unwrap();
}

#[tokio::test]
async fn a_failed_call_budget_retires_before_entering_the_guest() {
    let c = Counts::default();
    let owner = wasm(c.clone()).persistent(Policy::default());
    let inc = owner.step("inc", add);
    assert_eq!(inc(4).await.unwrap(), 4);
    c.fail_begin.store(true, SeqCst);
    // Readiness only establishes a session. It must never spend a call's budget.
    owner.ready().await.unwrap();
    assert_eq!(
        inc(3).await.unwrap_err().domain().unwrap().code(),
        "WASM_BUDGET"
    );
    assert_eq!(c.disposals.load(SeqCst), 1);
    assert_eq!(inc(3).await.unwrap(), 3);
    owner.dispose().await.unwrap();
    assert_eq!(c.disposals.load(SeqCst), 2);
}

#[test]
fn a_custom_session_needs_no_metering_adapter() {
    struct Host;
    impl Session for Host {
        fn dispose(self) -> Result<(), Fault> {
            Ok(())
        }
    }
    let mut host = Host;
    host.begin_call().unwrap();
    host.dispose().unwrap();
}

#[tokio::test]
async fn failed_startup_rollback_prevents_every_future_generation() {
    let c = Counts::default();
    for after_trap in [false, true] {
        let owner = wasm(c.clone()).persistent(Policy::default().reopen_on_use(true));
        let run = owner.step("increment", add);
        if after_trap {
            assert_eq!(
                run(255).await.unwrap_err().domain().unwrap().code(),
                "WASM_TRAP"
            );
        }
        c.fail_cleanup.store(true, SeqCst);
        let err = run(1).await.unwrap_err();
        let WasmError::Fault(failure) = err.domain().unwrap() else {
            panic!()
        };
        assert_eq!(failure.code, "WASM_CLEANUP");
        assert_eq!(failure.causes[0].code, "START");
        assert_eq!(failure.causes[1].code, "ROLLBACK");
        assert_eq!(owner.close().await.unwrap_err().code, "WASM_CLEANUP");
        assert_eq!(owner.status().phase, convee::ownership::Phase::Closed);
        assert_eq!(owner.ready().await.unwrap_err().code, "WASM_CLEANUP");
    }
    assert_eq!(c.starts.load(SeqCst), 3);
}

#[tokio::test]
async fn persistent_exports_release_all_owned_results_before_shutdown() {
    let counts = Counts::default();
    let owner = wasm(counts.clone()).persistent(Policy::default());
    let bytes = owner.step("bytes", |_: &mut Instance, n: u32| {
        Ok::<_, WasmError<()>>(Arc::new(n.to_le_bytes().to_vec()))
    });
    let mut references = Vec::new();
    for n in 0..1000 {
        let value = bytes(n).await.unwrap();
        assert_eq!(value.as_slice(), n.to_le_bytes());
        references.push(Arc::downgrade(&value));
    }
    assert_eq!(counts.starts.load(SeqCst), 1);
    assert_eq!(counts.disposals.load(SeqCst), 0);
    assert!(references.iter().all(|r| r.upgrade().is_none()));
    owner.dispose().await.unwrap();
    assert_eq!(counts.disposals.load(SeqCst), 1);
}

#[tokio::test]
async fn blank_names_fail_before_loading_imports_or_claiming_an_owner() {
    let c = Counts::default();
    let module = wasm(c.clone());
    let owner = module.persistent(Policy::default());
    for name in ["", " ", "\n\t", "\u{2003}"] {
        let err = owner.step(name, add)(1).await.unwrap_err();
        assert_eq!(err.domain().unwrap().code(), "WASM_CONFIG");
        assert_eq!(owner.status().active, 0);
        assert_eq!(owner.status().generation, 0);
        let err = module.fresh().step(name, add)(1).await.unwrap_err();
        assert_eq!(err.domain().unwrap().code(), "WASM_CONFIG");
    }
    assert_eq!(c.loads.load(SeqCst), 0);
    assert_eq!(c.starts.load(SeqCst), 0);
    assert_eq!(owner.step("works", add)(2).await.unwrap(), 2);
    owner.dispose().await.unwrap();
}

#[tokio::test]
async fn caller_gate_failures_release_admission_without_retiring_a_healthy_guest() {
    let c = Counts::default();
    let owner = wasm(c.clone()).max_pending(1).persistent(Policy::default());
    let inc = owner.step("counter", add);
    let rejected = inc.with_plugin(plugin().try_input(|_: u8| Err::<u8, _>("input")));
    assert_eq!(
        rejected(1).await.unwrap_err().domain(),
        Some(&Either::Left("input"))
    );
    assert_eq!(owner.status().active, 0);
    assert_eq!(c.loads.load(SeqCst), 0);
    assert_eq!(inc(1).await.unwrap(), 1);
    let output = inc.with_plugin(plugin().try_output(|_: u8| Err::<u8, _>("output")));
    assert_eq!(
        output(2).await.unwrap_err().domain(),
        Some(&Either::Left("output"))
    );
    let release = inc.with_plugin(plugin().try_finally(|_: Context| Err("hook")));
    assert_eq!(release(3).await.unwrap_err().code(), "RT_000");
    assert_eq!(inc(1).await.unwrap(), 7);
    assert_eq!(c.disposals.load(SeqCst), 0);
    assert_eq!(c.starts.load(SeqCst), 1);
    let fallback = inc.with_plugin(plugin().recover(|e: WasmError<u8>| {
        assert_eq!(e, WasmError::Application(0));
        41
    }));
    assert_eq!(fallback(0).await.unwrap(), 41);
    assert_eq!(inc(1).await.unwrap(), 8);
    assert_eq!(owner.status().active, 0);
    owner.dispose().await.unwrap();
    assert_eq!(c.disposals.load(SeqCst), 1);
}

#[tokio::test]
async fn fresh_session_cleanup_retains_the_application_failure_and_all_hook_failures() {
    let c = Counts::default();
    c.fail_release.store(true, SeqCst);
    let fresh = wasm(c.clone()).fresh();
    let call = fresh
        .step("counter", add)
        .with_plugin(plugin().named("outer").try_finally(|_: Context| Err(42u16)));
    let error = call(0).await.unwrap_err();
    assert_eq!(error.domain(), Some(&WasmError::Application(0)));
    assert_eq!(error.code(), "RT_000");
    assert_eq!(error.cleanup.len(), 2);
    assert_eq!(error.cleanup[0].cause::<u16>(), Some(&42));
    assert_eq!(error.cleanup[1].code, "RT_RELEASE");
    assert_eq!(c.disposals.load(SeqCst), 1);
}

#[cfg(feature = "tokio")]
#[tokio::test(start_paused = true)]
async fn guest_idle_retirement_waits_for_output_then_cleanup_and_terminal_disposal_wins() {
    use std::time::Duration;
    use tokio::sync::Notify;
    use tokio::time::advance;

    let c = Counts::default();
    let owner = wasm(c.clone()).max_pending(1).persistent(
        Policy::default()
            .idle_timeout(Duration::from_secs(5))
            .reopen_on_use(true),
    );
    let inc = owner.step("counter", add);
    owner.ready().await.unwrap();
    let output = Arc::new(Notify::new());
    let cleanup = Arc::new(Notify::new());
    let first = output.clone();
    let second = cleanup.clone();
    let held = inc.with_plugin(
        plugin()
            .async_output(move |n: u8, _: Context| {
                let gate = first.clone();
                async move {
                    gate.notified().await;
                    Ok::<_, ()>(n)
                }
            })
            .async_finally(move |_: Context| {
                let gate = second.clone();
                async move {
                    gate.notified().await;
                    Ok::<_, ()>(())
                }
            }),
    );
    let mut run = Box::pin(held(1));
    for gate in [&output, &cleanup] {
        assert!(futures::poll!(&mut run).is_pending());
        advance(Duration::from_secs(10)).await;
        assert_eq!(c.disposals.load(SeqCst), 0);
        assert_eq!(
            inc(1).await.unwrap_err().domain().unwrap().code(),
            "WASM_CAPACITY"
        );
        gate.notify_one();
    }
    assert_eq!(run.await.unwrap(), 1);
    tokio::task::yield_now().await;
    advance(Duration::from_secs(6)).await;
    for _ in 0..100 {
        if c.disposals.load(SeqCst) == 1 {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert_eq!(c.disposals.load(SeqCst), 1);
    owner.close().await.unwrap();
    assert_eq!(inc(1).await.unwrap(), 1);
    let mut active = Box::pin(held(1));
    assert!(futures::poll!(&mut active).is_pending());
    let mut close = Box::pin(owner.close());
    assert!(futures::poll!(&mut close).is_pending());
    let mut dispose = Box::pin(owner.dispose());
    assert!(futures::poll!(&mut dispose).is_pending());
    output.notify_one();
    cleanup.notify_one();
    active.await.unwrap();
    close.await.unwrap();
    dispose.await.unwrap();
    assert_eq!(
        inc(1).await.unwrap_err().domain().unwrap().code(),
        "WASM_CLOSED"
    );
    assert_eq!(c.disposals.load(SeqCst), 2);
}

#[tokio::test]
async fn close_during_guest_startup_drains_warmup_and_all_admitted_calls() {
    use std::{sync::mpsc, time::Duration};

    let (entered, active) = mpsc::sync_channel(1);
    let (release, released) = mpsc::sync_channel(1);
    let released = std::sync::Mutex::new(released);
    let c = Counts {
        during_start: Some(Arc::new(move || {
            entered.send(()).unwrap();
            released
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(5))
                .unwrap();
        })),
        ..Counts::default()
    };
    let owner = Arc::new(wasm(c.clone()).persistent(Policy::default()));
    let warm = owner.clone();
    let thread = std::thread::spawn(move || warm.ready().now_or_never().unwrap());
    active.recv_timeout(Duration::from_secs(5)).unwrap();
    let inc = owner.step("counter", add);
    let mut run = Box::pin(inc(1));
    assert!(futures::poll!(&mut run).is_pending());
    assert_eq!(owner.status().active, 2);
    let mut close = Box::pin(owner.close());
    assert!(futures::poll!(&mut close).is_pending());
    assert_eq!(owner.ready().await.unwrap_err().code, "WASM_CLOSED");
    assert_eq!(c.disposals.load(SeqCst), 0);
    release.send(()).unwrap();
    thread.join().unwrap().unwrap();
    assert_eq!(run.await.unwrap(), 1);
    close.await.unwrap();
    owner.close().await.unwrap();
    assert_eq!(owner.status().active, 0);
    assert_eq!(c.starts.load(SeqCst), 1);
    assert_eq!(c.disposals.load(SeqCst), 1);
    assert_eq!(
        inc(1).await.unwrap_err().domain().unwrap().code(),
        "WASM_CLOSED"
    );
}

#[cfg(feature = "tokio")]
#[tokio::test(start_paused = true)]
async fn idle_close_defaults_to_terminal_and_failed_disposal_is_sticky() {
    use std::time::Duration;

    for fails in [false, true] {
        let c = Counts::default();
        c.fail_release.store(fails, SeqCst);
        let owner = wasm(c.clone()).persistent(
            Policy::default()
                .idle_timeout(Duration::from_millis(5))
                .reopen_on_use(fails),
        );
        owner.ready().await.unwrap();
        tokio::task::yield_now().await;
        tokio::time::advance(Duration::from_millis(6)).await;
        for _ in 0..100 {
            if c.disposals.load(SeqCst) == 1 {
                break;
            }
            tokio::task::yield_now().await;
        }
        assert_eq!(c.disposals.load(SeqCst), 1);
        let expected = if fails { "WASM_CLEANUP" } else { "WASM_CLOSED" };
        assert_eq!(owner.ready().await.unwrap_err().code, expected);
        if fails {
            assert_eq!(owner.close().await.unwrap_err().code, expected);
            assert_eq!(owner.dispose().await.unwrap_err().code, expected);
        } else {
            owner.close().await.unwrap();
            owner.dispose().await.unwrap();
        }
        assert_eq!(c.starts.load(SeqCst), 1);
        assert_eq!(c.disposals.load(SeqCst), 1);
    }
}

#[tokio::test]
async fn eager_and_cold_shutdown_never_allocate_a_session() {
    let counts = Counts::default();
    let module = wasm(counts.clone()).eager().await.unwrap();
    module.preload().await.unwrap();
    assert_eq!(counts.loads.load(SeqCst), 1);
    let owner = module.persistent(Policy::default().reopen_on_use(true));
    owner.close().await.unwrap();
    owner.dispose().await.unwrap();
    assert_eq!(owner.ready().await.unwrap_err().code, "WASM_CLOSED");
    let cold = wasm(counts.clone()).persistent(Policy::default());
    cold.dispose().await.unwrap();
    assert_eq!(cold.preload().await.unwrap_err().code, "WASM_CLOSED");
    assert_eq!(counts.loads.load(SeqCst), 1);
    assert_eq!(counts.starts.load(SeqCst), 0);
    assert_eq!(counts.disposals.load(SeqCst), 0);
}
