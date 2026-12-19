use super::*;
use crate::runtime::{RuntimeError, Task};
use futures::FutureExt;

enum Dummy {
    Ordinary,
    Panics,
    Draining(std::sync::mpsc::Sender<std::thread::ThreadId>),
}
impl Resource for Dummy {
    fn needs_drain(&self) -> bool {
        matches!(self, Self::Draining(_))
    }
    fn release(&self) -> Result<(), OwnerError> {
        match self {
            Self::Ordinary => {}
            Self::Panics => panic!("release"),
            Self::Draining(tx) => tx.send(std::thread::current().id()).unwrap(),
        }
        Ok(())
    }
}

struct Refuse;
impl Runtime for Refuse {
    fn spawn(&self, _: Task) -> Result<(), RuntimeError> {
        Err(RuntimeError::Shutdown)
    }
    fn sleep(&self, _: Duration) -> Task {
        Box::pin(future::pending())
    }
}

#[tokio::test]
async fn a_panicked_release_is_terminal() {
    let p = Pool::new(
        || Dummy::Panics,
        1,
        Some(Policy::default().reopen_on_use(true)),
    );
    let lease = p.enter(None).unwrap();
    assert!(matches!(p.enter(None), Err(OwnerError::Capacity)));
    drop(lease);
    assert!(matches!(p.close(false).await, Err(OwnerError::Cleanup(_))));
    assert!(matches!(p.check(), Err(OwnerError::Cleanup(_))));
    assert_eq!(p.status().phase, Phase::Closed);
    assert!(p.close(true).await.is_err());
}

#[tokio::test]
async fn stale_timers_and_missing_services_fail_safely() {
    let p = Pool::new(
        || Dummy::Ordinary,
        1,
        Some(Policy::default().idle_timeout(Duration::from_secs(1))),
    );
    assert!(matches!(p.enter(None), Err(OwnerError::Configuration)));
    let lease = p.enter(Some(Arc::new(Refuse))).unwrap();
    p.begin_close(false, Some(0));
    assert_eq!(p.status().phase, Phase::Open);
    assert_eq!(lease.finish(), Err(OwnerError::Configuration));
    assert_eq!(p.status().phase, Phase::Closed);
}

#[tokio::test]
async fn two_releases_drain_all_waiters_and_terminal_wins() {
    let p = Pool::new(
        || Dummy::Ordinary,
        2,
        Some(Policy::default().reopen_on_use(true)),
    );
    let first = p.enter(None).unwrap();
    let second = p.enter(None).unwrap();
    let (close, dispose, ()) = tokio::join!(p.close(false), p.close(true), async {
        tokio::task::yield_now().await;
        assert_eq!(p.status().phase, Phase::Closing);
        assert_eq!(p.check(), Err(OwnerError::Closed));
        first.finish().unwrap();
        assert_eq!(p.status().active, 1);
        drop(second);
    });
    assert_eq!((close, dispose), (Ok(()), Ok(())));
    assert_eq!(p.status().phase, Phase::Closed);
}

#[cfg(feature = "tokio")]
#[tokio::test(start_paused = true)]
async fn expired_deadline_does_not_retain_or_revive_the_owner() {
    let p = Pool::new(
        || Dummy::Ordinary,
        1,
        Some(Policy::default().idle_timeout(Duration::from_secs(1))),
    );
    let lease = p.enter(crate::runtime::current()).unwrap();
    let weak = Arc::downgrade(&p);
    lease.finish().unwrap();
    drop(p);
    tokio::time::advance(Duration::from_secs(2)).await;
    tokio::task::yield_now().await;
    assert!(weak.upgrade().is_none());
}

#[cfg(feature = "tokio")]
#[tokio::test(start_paused = true)]
async fn ordinary_release_idle_reuse_and_terminal_paths() {
    let fresh = Pool::new(|| Dummy::Ordinary, 1, None);
    let rt = crate::runtime::current();
    fresh.enter(rt.clone()).unwrap().finish().unwrap();
    let p = Pool::new(
        || Dummy::Ordinary,
        1,
        Some(Policy::default().idle_timeout(Duration::from_secs(1))),
    );
    p.enter(rt.clone()).unwrap().finish().unwrap();
    tokio::task::yield_now().await;
    p.enter(rt.clone()).unwrap().finish().unwrap();
    tokio::task::yield_now().await;
    tokio::time::advance(Duration::from_secs(2)).await;
    tokio::task::yield_now().await;
    assert_eq!(p.status().phase, Phase::Closed);
    assert!(matches!(p.enter(rt), Err(OwnerError::Closed)));
}

#[test]
fn reject_zero_capacity_and_zero_idle_delay_before_resource_allocation() {
    for (limit, policy) in [
        (0, None),
        (2, Some(Policy::default().idle_timeout(Duration::ZERO))),
    ] {
        let p = Pool::new(|| Dummy::Ordinary, limit, policy);
        assert!(matches!(
            p.enter(Some(Arc::new(Refuse))),
            Err(OwnerError::Configuration)
        ));
        assert_eq!(p.status().active, 0);
        assert_eq!(p.status().generation, 0);
    }
}

#[tokio::test]
async fn a_waiter_observes_only_the_generation_it_closed() {
    let p = Pool::new(
        || Dummy::Ordinary,
        1,
        Some(Policy::default().reopen_on_use(true)),
    );
    let first = p.enter(None).unwrap();
    let mut old = Box::pin(p.close(false));
    assert!(futures::poll!(&mut old).is_pending());
    first.finish().unwrap();
    let second = p.enter(None).unwrap();
    let mut current = Box::pin(p.close(false));
    assert!(futures::poll!(&mut current).is_pending());
    assert_eq!(old.now_or_never(), Some(Ok(())));
    second.finish().unwrap();
    current.await.unwrap();
}

#[tokio::test]
async fn a_failed_timer_cannot_close_a_later_call() {
    struct Reentrant {
        pool: Arc<Pool<Dummy>>,
        active: Mutex<Option<Lease<Dummy>>>,
    }
    impl Runtime for Reentrant {
        fn spawn(&self, _: Task) -> Result<(), RuntimeError> {
            *lock(&self.active) = Some(self.pool.enter(Some(Arc::new(Refuse))).unwrap());
            Err(RuntimeError::Shutdown)
        }
        fn sleep(&self, _: Duration) -> Task {
            Box::pin(future::pending())
        }
    }
    let p = Pool::new(
        || Dummy::Ordinary,
        1,
        Some(Policy::default().idle_timeout(Duration::from_secs(1))),
    );
    let rt = Arc::new(Reentrant {
        pool: p.clone(),
        active: Mutex::new(None),
    });
    assert_eq!(
        p.enter(Some(rt.clone())).unwrap().finish(),
        Err(OwnerError::Configuration)
    );
    assert_eq!(p.status().active, 1);
    assert_eq!(p.status().phase, Phase::Open);
    p.dispose();
    lock(&rt.active).take().unwrap().finish().unwrap();
    assert_eq!(p.status().phase, Phase::Closed);
}

#[tokio::test]
async fn panicking_idle_timer_permanently_retires_the_owner() {
    struct Timer;
    impl Runtime for Timer {
        fn spawn(&self, task: Task) -> Result<(), RuntimeError> {
            tokio::spawn(task);
            Ok(())
        }
        fn sleep(&self, _: Duration) -> Task {
            Box::pin(async { panic!("missing reactor") })
        }
    }
    let p = Pool::new(
        || Dummy::Ordinary,
        1,
        Some(
            Policy::default()
                .reopen_on_use(true)
                .idle_timeout(Duration::from_secs(1)),
        ),
    );
    p.enter(Some(Arc::new(Timer))).unwrap().finish().unwrap();
    tokio::task::yield_now().await;
    assert_eq!(p.status().phase, Phase::Closed);
}

#[tokio::test]
async fn deferred_cleanup_failure_is_terminal_even_when_reopening_is_enabled() {
    struct Deferred {
        refuse: bool,
    }
    impl Resource for Deferred {
        fn needs_drain(&self) -> bool {
            true
        }
        fn release(&self) -> Result<(), OwnerError> {
            Err(OwnerError::Cleanup("release".into()))
        }
        fn defer(&self, job: Box<dyn FnOnce() + Send>) -> Result<(), OwnerError> {
            if self.refuse {
                Err(drain_error(std::io::Error::other("launch")))
            } else {
                defer(job)
            }
        }
    }
    for refuse in [false, true] {
        let pool = Pool::new(
            move || Deferred { refuse },
            1,
            Some(Policy::default().reopen_on_use(true)),
        );
        pool.enter(None).unwrap().finish().unwrap();
        let expected = OwnerError::Cleanup(if refuse { "launch" } else { "release" }.into());
        assert_eq!(pool.close(false).await, Err(expected.clone()));
        assert_eq!(pool.check(), Err(expected));
        assert_eq!(pool.status().phase, Phase::Closed);
    }
}

#[test]
fn overlap_of_fresh_resources_never_joins_an_abandoned_call_on_the_reactor() {
    let (tx, rx) = std::sync::mpsc::channel();
    let owner = Pool::new(move || Dummy::Draining(tx.clone()), 2, None);
    let first = owner.enter(None).unwrap();
    let second = owner.enter(None).unwrap();
    drop(first);
    assert_eq!(owner.status().active, 1);
    drop(second);
    assert_eq!(owner.status().active, 0);
    for _ in 0..2 {
        let thread = rx.recv_timeout(Duration::from_secs(4)).unwrap();
        assert_ne!(thread, std::thread::current().id());
    }
    assert!(rx.try_recv().is_err());
}
