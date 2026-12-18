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
