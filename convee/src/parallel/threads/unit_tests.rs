use super::*;
use crate::{RuntimeError, parallel::StandardThreads, runtime::Task};
struct TestRuntime;
impl Runtime for TestRuntime {
    fn spawn(&self, _: Task) -> Result<(), RuntimeError> {
        Err(RuntimeError::Shutdown)
    }
    fn sleep(&self, _: std::time::Duration) -> Task {
        Box::pin(future::pending())
    }
}

fn group() -> Threads<(), (), (), ()> {
    let config = Config {
        name: "group".into(),
        count: 1,
        timeout: std::time::Duration::from_secs(1),
        startup: std::time::Duration::from_secs(1),
        restarts: 1,
        threads: Arc::new(StandardThreads),
    };
    Threads::new(config, Arc::new(|_| Ok(Box::new(|_, _, _| Ok(())))))
}

#[tokio::test]
async fn waiting_for_a_slot_respects_concurrent_warmup() {
    let g = group();
    let guard = g.0.slots[0].lock().await;
    let rt = Arc::new(TestRuntime);
    let mut call = Box::pin(g.call(Payload::Owned(()), Context::new(()), rt));
    assert!(futures::poll!(&mut call).is_pending());
    drop(guard);
    call.await.unwrap();
    g.release().unwrap();
}

#[tokio::test]
async fn replacement_budget_is_checked_again_after_another_slot_spends_it() {
    let g = group();
    {
        let mut state = g.0.slots[0].lock().await;
        state.initialized = true;
        lock(&g.0.budget).used = 1;
    }
    let result = g
        .call(Payload::Owned(()), Context::new(()), Arc::new(TestRuntime))
        .await;
    assert!(matches!(result, Err(WorkerError::Unavailable)));
    assert!(!g.available());
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn thread_state_machine_covers_setup_runtime_and_replacement() {
    use crate::parallel::ThreadFactory;
    use std::time::Duration;
    struct Refused;
    impl ThreadFactory for Refused {
        fn start(
            &self,
            _: Box<dyn FnOnce() + Send>,
        ) -> std::io::Result<std::thread::JoinHandle<()>> {
            Err(std::io::Error::other("cannot start"))
        }
    }
    let rt = crate::runtime::current().unwrap();
    // The signature stays the same as the normal worker loop while each
    // boundary independently loses a resource.
    let setup = || group().0.config.clone();
    let make = |config, f: Factory<(), (), (), ()>| Threads::new(config, f);
    let startup_failure = |init: Factory<(), (), (), ()>| make(setup(), init);
    let call = |g: Threads<(), (), (), ()>| {
        let rt = rt.clone();
        async move { g.call(Payload::Owned(()), Context::new(()), rt).await }
    };
    let denied = make(
        Config {
            threads: Arc::new(Refused),
            ..setup()
        },
        group().0.factory.clone(),
    );
    assert!(matches!(call(denied).await, Err(WorkerError::Startup(_))));
    let panic = startup_failure(Arc::new(|_| panic!("startup")));
    assert!(matches!(call(panic).await, Err(WorkerError::Crash)));
    let err = startup_failure(Arc::new(|_| Err("setup".into())));
    assert!(matches!(call(err).await, Err(WorkerError::Startup(_))));
    let slow = make(
        Config {
            startup: Duration::from_millis(5),
            ..setup()
        },
        Arc::new(|_| {
            std::thread::sleep(Duration::from_millis(80));
            Ok(Box::new(|_, _, _| Ok(())))
        }),
    );
    assert!(matches!(call(slow).await, Err(WorkerError::StartupTimeout)));
    let domain = make(
        setup(),
        Arc::new(|_| {
            Ok(Box::new(|_, c, _| {
                Err(crate::ConveeError::application((), c.frame))
            }))
        }),
    );
    assert!(matches!(call(domain).await, Err(WorkerError::Task(_))));
    let crash = make(
        setup(),
        Arc::new(|_| Ok(Box::new(|_, _, _| panic!("on worker")))),
    );
    assert!(matches!(call(crash).await, Err(WorkerError::Crash)));
    let wait: Factory<(), (), (), ()> = Arc::new(|_| {
        Ok(Box::new(|_, c, _| {
            while c.check_cancelled().is_ok() {
                std::thread::yield_now()
            }
            Ok(())
        }))
    });
    let late = make(
        Config {
            timeout: Duration::from_millis(10),
            ..setup()
        },
        wait.clone(),
    );
    assert!(matches!(call(late).await, Err(WorkerError::Timeout)));
    let cancelled = make(setup(), wait);
    cancelled.ready(rt.clone()).await.unwrap();
    cancelled.0.stop.cancel();
    assert!(matches!(
        call(cancelled).await,
        Err(WorkerError::Unavailable)
    ));
    let terminal = group();
    terminal.terminate();
    assert!(matches!(
        call(terminal).await,
        Err(WorkerError::Unavailable)
    ));
    let state = std::sync::atomic::AtomicUsize::new(0);
    let replacement = make(
        Config {
            restarts: 2,
            ..setup()
        },
        Arc::new(move |_| {
            let count = state.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if count == 1 {
                return Err("failed replacement".into());
            }
            Ok(Box::new(move |_, _, _| {
                assert!(count > 0);
                Ok(())
            }))
        }),
    );
    assert!(matches!(
        replacement
            .call(Payload::Owned(()), Context::new(()), rt.clone())
            .await,
        Err(WorkerError::Crash)
    ));
    replacement
        .call(Payload::Owned(()), Context::new(()), rt.clone())
        .await
        .unwrap();
    replacement
        .call(Payload::Owned(()), Context::new(()), rt)
        .await
        .unwrap();
    replacement.release().unwrap();
}

#[tokio::test]
async fn abandoned_warmup_retains_its_original_startup_result() {
    let (release, rx) = std::sync::mpsc::channel();
    let gate = Mutex::new(rx);
    let bad = Threads::<(), (), (), ()>::new(
        group().0.config.clone(),
        Arc::new(move |_| {
            lock(&gate).recv().unwrap();
            Err("interrupted setup".into())
        }),
    );
    let mut ready = bad.ready(Arc::new(TestRuntime));
    assert!(futures::poll!(&mut ready).is_pending());
    drop(ready);
    assert!(bad.needs_drain());
    release.send(()).unwrap();
    assert_eq!(
        bad.ready(Arc::new(TestRuntime)).await.unwrap_err().code,
        "WRK_STARTUP"
    );
    assert!(!bad.available());
    bad.release().unwrap();
}

#[tokio::test]
async fn dropped_calls_cancel_and_quarantine_remote_work() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let starts = Arc::new(AtomicUsize::new(0));
    let counter = starts.clone();
    let ready = Arc::new(tokio::sync::Notify::new());
    let wake = ready.clone();
    let g = Threads::<(), (), (), ()>::new(
        group().0.config.clone(),
        Arc::new(move |_| {
            let initial = counter.fetch_add(1, Ordering::SeqCst) == 0;
            let wake = wake.clone();
            Ok(Box::new(move |_, ctx, _| {
                if initial {
                    wake.notify_one();
                    while ctx.check_cancelled().is_ok() {
                        std::thread::yield_now()
                    }
                }
                Ok(())
            }))
        }),
    );
    let rt = Arc::new(TestRuntime);
    let ctx = Context::new(());
    let mut run = Box::pin(g.call(Payload::Owned(()), ctx.clone(), rt.clone()));
    tokio::select! {
        _=ready.notified()=>{},
        _=&mut run=>panic!("job must still be active"),
    }
    drop(run);
    assert!(g.needs_drain());
    assert!(ctx.check_cancelled().is_err());
    g.call(Payload::Owned(()), Context::new(()), rt)
        .await
        .unwrap();
    assert_eq!(starts.load(Ordering::SeqCst), 2);
    assert!(!g.needs_drain());
    g.release().unwrap();
}

#[tokio::test]
async fn runtime_panic_inside_the_step_retires_the_slot() {
    let g = Threads::<(), (), (), ()>::new(
        group().0.config.clone(),
        Arc::new(|_| {
            Ok(Box::new(|_, ctx, _| {
                Err(crate::ConveeError::fault(crate::Diagnostic::new(
                    "RT_PANIC",
                    (),
                    ctx.frame,
                )))
            }))
        }),
    );
    let result = g
        .call(Payload::Owned(()), Context::new(()), Arc::new(TestRuntime))
        .await;
    assert!(matches!(result, Err(WorkerError::Crash)));
    g.release().unwrap();
}

#[tokio::test]
async fn panicking_adapters_do_not_leave_half_ready_slots() {
    use crate::parallel::ThreadFactory;
    struct Panics;
    impl ThreadFactory for Panics {
        fn start(&self, _: Box<dyn FnOnce() + Send>) -> std::io::Result<thread::JoinHandle<()>> {
            panic!("denied")
        }
    }
    impl Runtime for Panics {
        fn spawn(&self, _: Task) -> Result<(), RuntimeError> {
            Err(RuntimeError::Shutdown)
        }
        fn sleep(&self, _: std::time::Duration) -> Task {
            panic!("unavailable")
        }
    }
    let g = Threads::new(
        Config {
            threads: Arc::new(Panics),
            ..group().0.config.clone()
        },
        group().0.factory.clone(),
    );
    assert_eq!(
        g.ready(Arc::new(TestRuntime)).await.unwrap_err().code,
        "WRK_STARTUP"
    );
    let g = Threads::new(
        Config {
            threads: Arc::new(Panics),
            ..group().0.config.clone()
        },
        group().0.factory.clone(),
    );
    // A factory call here would surface as WRK_STARTUP.
    assert_eq!(
        g.ready(Arc::new(Panics)).await.unwrap_err().code,
        "RT_EXECUTOR"
    );
    let g = group();
    g.ready(Arc::new(TestRuntime)).await.unwrap();
    assert!(matches!(
        g.call(Payload::Owned(()), Context::new(()), Arc::new(Panics))
            .await,
        Err(WorkerError::Runtime)
    ));
    g.call(Payload::Owned(()), Context::new(()), Arc::new(TestRuntime))
        .await
        .unwrap();
    g.release().unwrap();
}

#[tokio::test]
async fn termination_during_initial_start_cannot_publish_a_ready_worker() {
    let (release, rx) = std::sync::mpsc::channel();
    let gate = Mutex::new(rx);
    let g = Threads::<(), (), (), ()>::new(
        group().0.config.clone(),
        Arc::new(move |_| {
            lock(&gate).recv().unwrap();
            Ok(Box::new(|_, _, _| Ok(())))
        }),
    );
    let mut ready = g.ready(Arc::new(TestRuntime));
    assert!(futures::poll!(&mut ready).is_pending());
    g.terminate();
    release.send(()).unwrap();
    assert_eq!(ready.await.unwrap_err().code, "WRK_UNAVAILABLE");
    g.release().unwrap();
}

#[tokio::test]
async fn panicking_deadline_poll_disconnects_setup_and_drains_active_work() {
    struct BadClock;
    impl Runtime for BadClock {
        fn spawn(&self, _: Task) -> Result<(), RuntimeError> {
            Err(RuntimeError::Shutdown)
        }
        fn sleep(&self, _: std::time::Duration) -> Task {
            Box::pin(async { panic!("lost timer") })
        }
    }
    let started = Arc::new(tokio::sync::Notify::new());
    let phase = started.clone();
    let (go, rx) = std::sync::mpsc::channel();
    let rx = Mutex::new(rx);
    let g = Threads::<(), (), (), ()>::new(
        group().0.config.clone(),
        Arc::new(move |_| {
            phase.notify_one();
            lock(&rx).recv().unwrap();
            Ok(Box::new(|_, _, _| Ok(())))
        }),
    );
    // Losing the timer mid-setup must settle even if the initializer
    // cannot return until the caller resumes.
    let warm = tokio::time::timeout(
        std::time::Duration::from_secs(3),
        g.ready(Arc::new(BadClock)),
    )
    .await
    .unwrap();
    assert_eq!(warm.unwrap_err().code, "RT_EXECUTOR");
    started.notified().await;
    assert!(!g.available());
    assert!(matches!(g.release(), Err(OwnerError::Cleanup(_))));
    go.send(()).unwrap();
    let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let flag = done.clone();
    let g = Threads::<(), (), (), ()>::new(
        group().0.config.clone(),
        Arc::new(move |_| {
            let flag = flag.clone();
            Ok(Box::new(move |_, ctx, _| {
                while ctx.check_cancelled().is_ok() {
                    std::thread::yield_now()
                }
                flag.store(true, std::sync::atomic::Ordering::SeqCst);
                Ok(())
            }))
        }),
    );
    g.ready(Arc::new(TestRuntime)).await.unwrap();
    assert!(matches!(
        g.call(Payload::Owned(()), Context::new(()), Arc::new(BadClock))
            .await,
        Err(WorkerError::Runtime)
    ));
    assert!(done.load(std::sync::atomic::Ordering::SeqCst));
    g.release().unwrap();
}
