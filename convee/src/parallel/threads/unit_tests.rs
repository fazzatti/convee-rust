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
    Threads::new(config, Arc::new(|| Ok(Box::new(|_, _, _| Ok(())))))
}

#[tokio::test]
async fn waiting_for_a_slot_respects_concurrent_warmup() {
    let g = group();
    let guard = g.0.slots[0].lock().await;
    let rt = Arc::new(TestRuntime);
    let mut call = Box::pin(g.call((), Context::new(()), rt));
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
    let result = g.call((), Context::new(()), Arc::new(TestRuntime)).await;
    assert!(matches!(result, Err(WorkerError::Unavailable)));
    assert!(!g.available());
}

#[cfg(feature="tokio")]
#[tokio::test]
async fn thread_state_machine_covers_setup_runtime_and_replacement() {
    use std::time::Duration;
    use crate::parallel::ThreadFactory;
    struct Refused;
    impl ThreadFactory for Refused {
        fn start(&self,_:Box<dyn FnOnce()+Send>)->std::io::Result<std::thread::JoinHandle<()>> {
            Err(std::io::Error::other("cannot start"))
        }
    }
    let rt=crate::runtime::current().unwrap();
    // The signature stays the same as the normal worker loop while each
    // boundary independently loses a resource.
    let setup=||group().0.config.clone();
    let make=|config,f:Factory<(),(),(),()>|Threads::new(config,f);
    let startup_failure=|init:Factory<(),(),(),()>|make(setup(),init);
    let call=|g:Threads<(),(),(),()>|{
        let rt=rt.clone();
        async move{g.call((),Context::new(()),rt).await}
    };
    let denied=make(Config{threads:Arc::new(Refused),..setup()},group().0.factory.clone());
    assert!(matches!(call(denied).await,Err(WorkerError::Startup(_))));
    let panic=startup_failure(Arc::new(||panic!("startup")));
    assert!(matches!(call(panic).await,Err(WorkerError::Crash)));
    let err=startup_failure(Arc::new(||Err("setup".into())));
    assert!(matches!(call(err).await,Err(WorkerError::Startup(_))));
    let slow=make(Config{startup:Duration::from_millis(5),..setup()},Arc::new(||{
        std::thread::sleep(Duration::from_millis(80));
        Ok(Box::new(|_,_,_|Ok(())))
    }));
    assert!(matches!(call(slow).await,Err(WorkerError::StartupTimeout)));
    let domain=make(setup(),Arc::new(||Ok(Box::new(|_,c,_|Err(crate::ConveeError::application((),c.frame))))));
    assert!(matches!(call(domain).await,Err(WorkerError::Task(_))));
    let crash=make(setup(),Arc::new(||Ok(Box::new(|_,_,_|panic!("on worker")))));
    assert!(matches!(call(crash).await,Err(WorkerError::Crash)));
    let wait:Factory<(),(),(),()>=Arc::new(||Ok(Box::new(|_,c,_|{
        while c.check_cancelled().is_ok(){std::thread::yield_now()}
        Ok(())
    })));
    let late=make(Config{timeout:Duration::from_millis(10),..setup()},wait.clone());
    assert!(matches!(call(late).await,Err(WorkerError::Timeout)));
    let cancelled=make(setup(),wait);
    cancelled.0.stop.cancel();
    assert!(matches!(call(cancelled).await,Err(WorkerError::Unavailable)));
    let terminal=group();
    terminal.terminate();
    assert!(matches!(call(terminal).await,Err(WorkerError::Unavailable)));
    let state=std::sync::atomic::AtomicUsize::new(0);
    let replacement=make(Config{restarts:2,..setup()},Arc::new(move||{
        let count=state.fetch_add(1,std::sync::atomic::Ordering::SeqCst);
        if count==1{return Err("failed replacement".into())}
        Ok(Box::new(move|_,_,_|{assert!(count>0);Ok(())}))
    }));
    assert!(matches!(replacement.call((),Context::new(()),rt.clone()).await,Err(WorkerError::Crash)));
    replacement.call((),Context::new(()),rt.clone()).await.unwrap();
    replacement.call((),Context::new(()),rt).await.unwrap();
    replacement.release().unwrap();
}
