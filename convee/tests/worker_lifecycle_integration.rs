#![cfg(all(feature = "parallel", feature = "tokio"))]

use convee::prelude::*;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering::SeqCst},
};
use std::time::Duration;
use tokio::sync::Notify;

const LIMIT: Duration = Duration::from_secs(10);

#[tokio::test]
async fn close_before_reservation_rejects_the_entire_split_without_starting_workers() {
    for terminal in [false, true] {
        for empty in [false, true] {
            let starts = Arc::new(AtomicUsize::new(0));
            let cleanups = Arc::new(AtomicUsize::new(0));
            let joins = Arc::new(AtomicUsize::new(0));
            let (begin, release, joined) = (starts.clone(), cleanups.clone(), joins.clone());
            let entered = Arc::new(Notify::new());
            let resume = Arc::new(Notify::new());
            let (at_split, blocked) = (entered.clone(), resume.clone());
            let target = worker_with(move || {
                begin.fetch_add(1, SeqCst);
                Ok::<_, ()>(|x: u8, _: &Context| Ok::<_, ()>(x + 1))
            });
            let owner = parallel(target)
                .split_async(move |group, pause: bool| {
                    let (at_split, blocked) = (at_split.clone(), blocked.clone());
                    async move {
                        if pause {
                            at_split.notify_one();
                            blocked.notified().await;
                        }
                        Ok(if pause && empty {
                            vec![]
                        } else {
                            vec![group.job(1)]
                        })
                    }
                })
                .join(move |values| {
                    joined.fetch_add(1, SeqCst);
                    values
                })
                .persistent(Policy::default().reopen_on_use(true));
            let step = owner.step().with_plugin(plugin().on_finally(move || {
                release.fetch_add(1, SeqCst);
            }));
            let run = tokio::spawn(step(true));
            tokio::time::timeout(LIMIT, entered.notified())
                .await
                .unwrap();
            let mut closing = Box::pin(async {
                if terminal {
                    owner.dispose().await
                } else {
                    owner.close().await
                }
            });
            assert!(futures::poll!(&mut closing).is_pending());
            assert_eq!(owner.status().active, 1);
            assert_eq!(starts.load(SeqCst), 0);
            resume.notify_one();
            let failure = tokio::time::timeout(LIMIT, run)
                .await
                .unwrap()
                .unwrap()
                .unwrap_err();
            assert_eq!(failure.domain().unwrap().code, "WRK_CLOSED");
            closing.await.unwrap();
            assert_eq!(starts.load(SeqCst), 0);
            assert_eq!(joins.load(SeqCst), 0);
            assert_eq!(cleanups.load(SeqCst), 1);
            if terminal {
                let error = step(false).await.unwrap_err();
                assert_eq!(error.domain().unwrap().code, "WRK_CLOSED");
                assert_eq!(starts.load(SeqCst), 0);
            } else {
                assert_eq!(step(false).await.unwrap(), [2]);
                assert_eq!(starts.load(SeqCst), 1);
                assert_eq!(joins.load(SeqCst), 1);
            }
            assert_eq!(cleanups.load(SeqCst), 2);
            owner.dispose().await.unwrap();
        }
    }
}

#[tokio::test]
async fn close_after_reservation_drains_queued_jobs_join_and_outer_cleanup() {
    let gates = Arc::new(std::array::from_fn::<_, 4, _>(|_| Notify::new()));
    let visits = Arc::new(std::array::from_fn::<_, 4, _>(|_| Notify::new()));
    let (ready, blocked) = (visits.clone(), gates.clone());
    let inside = async_step(move |n: usize| {
        let (ready, blocked) = (ready.clone(), blocked.clone());
        async move {
            ready[n].notify_one();
            blocked[n].notified().await;
            Ok::<_, ()>(n + 10)
        }
    });
    let (ready, blocked) = (visits.clone(), gates.clone());
    let owner = parallel(worker(inside))
        .max_pending(2)
        .split(|group, _: ()| [group.job(0), group.job(1)])
        .join_async(move |pair| {
            let (ready, blocked) = (ready.clone(), blocked.clone());
            async move {
                ready[2].notify_one();
                blocked[2].notified().await;
                Ok(pair)
            }
        })
        .persistent(Policy::default());
    let (ready, blocked) = (visits.clone(), gates.clone());
    let call = owner
        .step()
        .with_plugin(plugin().async_finally(move |_: Context| {
            let (ready, blocked) = (ready.clone(), blocked.clone());
            async move {
                ready[3].notify_one();
                blocked[3].notified().await;
                Ok::<_, ()>(())
            }
        }));
    let run = tokio::spawn(call(()));
    let mut closing = Box::pin(owner.close());
    for slot in 0..4 {
        tokio::time::timeout(LIMIT, visits[slot].notified())
            .await
            .unwrap();
        assert!(futures::poll!(&mut closing).is_pending());
        assert_eq!(owner.status().active, 1);
        assert_eq!(owner.ready().await.unwrap_err().code, "WRK_CLOSED");
        assert_eq!(
            owner.step()(()).await.unwrap_err().domain().unwrap().code,
            "WRK_CLOSED"
        );
        assert!(!run.is_finished());
        gates[slot].notify_one();
    }
    assert_eq!(run.await.unwrap().unwrap(), [10, 11]);
    closing.await.unwrap();
    assert_eq!(owner.status().active, 0);
    assert_eq!(owner.ready().await.unwrap_err().code, "WRK_CLOSED");
}

struct DropProbe(Arc<Notify>);
impl Drop for DropProbe {
    fn drop(&mut self) {
        self.0.notify_one();
    }
}

#[tokio::test]
async fn unresponsive_startup_loses_its_channel_and_can_never_reopen() {
    let (release, receive) = std::sync::mpsc::channel();
    let gate = std::sync::Mutex::new(receive);
    let signal = Arc::new(std::sync::Mutex::new(None));
    let dropped = Arc::new(Notify::new());
    let entered = Arc::new(Notify::new());
    let calls = Arc::new(AtomicUsize::new(0));
    let starts = Arc::new(AtomicUsize::new(0));
    let (observed, active) = (signal.clone(), entered.clone());
    let (hits, created, removed) = (calls.clone(), starts.clone(), dropped.clone());
    let target = worker_with_signal(move |cancel| {
        *observed.lock().unwrap() = Some(cancel);
        created.fetch_add(1, SeqCst);
        active.notify_one();
        gate.lock().unwrap().recv_timeout(LIMIT).unwrap();
        let probe = DropProbe(removed.clone());
        let hits = hits.clone();
        Ok::<_, ()>(move |n: usize, _: &Context| {
            let _ = &probe;
            hits.fetch_add(1, SeqCst);
            Ok::<_, ()>(n)
        })
    })
    .startup_timeout(Duration::from_millis(60));
    let owner = parallel(target)
        .split(|group, n: usize| group.job(n))
        .join(|v| v)
        .persistent(Policy::default().reopen_on_use(true));
    let result = tokio::time::timeout(Duration::from_secs(3), owner.ready())
        .await
        .expect("startup must settle before the initializer returns");
    assert_eq!(result.unwrap_err().code, "WRK_STARTUP");
    tokio::time::timeout(LIMIT, entered.notified())
        .await
        .unwrap();
    assert!(signal.lock().unwrap().as_ref().unwrap().check().is_err());
    let error = owner.step()(9).await.unwrap_err();
    assert_eq!(error.domain().unwrap().code, "WRK_UNAVAILABLE");
    let shutdown = tokio::time::timeout(Duration::from_secs(3), owner.close())
        .await
        .expect("shutdown must not wait forever for an uncooperative constructor")
        .unwrap_err();
    assert!(shutdown.to_string().contains("unconfirmed"));
    release.send(()).unwrap();
    tokio::time::timeout(LIMIT, dropped.notified())
        .await
        .unwrap();
    assert_eq!(owner.ready().await.unwrap_err().code, "WRK_CLEANUP");
    assert_eq!(owner.dispose().await.unwrap_err(), shutdown);
    assert_eq!(starts.load(SeqCst), 1);
    assert_eq!(calls.load(SeqCst), 0);
}

#[tokio::test]
async fn closing_after_an_abandoned_initializer_limits_the_join_and_preserves_failure() {
    let (release, receive) = std::sync::mpsc::channel();
    let gate = std::sync::Mutex::new(receive);
    let done = Arc::new(Notify::new());
    let dropped = done.clone();
    let target = worker_with_signal(move |token| {
        gate.lock().unwrap().recv_timeout(LIMIT).unwrap();
        assert!(token.check().is_err());
        let probe = DropProbe(dropped.clone());
        Ok::<_, ()>(move |n: u8, _: &Context| {
            let _ = &probe;
            Ok::<_, ()>(n)
        })
    })
    .startup_timeout(Duration::from_millis(50));
    let owner = parallel(target)
        .split(|g, n: u8| g.job(n))
        .join(|n| n)
        .persistent(Policy::default().reopen_on_use(true));
    let mut warm = Box::pin(owner.ready());
    assert!(futures::poll!(&mut warm).is_pending());
    drop(warm);
    let shutdown = tokio::time::timeout(Duration::from_secs(3), owner.close())
        .await
        .unwrap()
        .unwrap_err();
    assert!(shutdown.to_string().contains("unconfirmed"));
    release.send(()).unwrap();
    tokio::time::timeout(LIMIT, done.notified()).await.unwrap();
    assert_eq!(owner.dispose().await.unwrap_err(), shutdown);
}

struct RejectDisposal(Arc<AtomicUsize>);
impl Drop for RejectDisposal {
    fn drop(&mut self) {
        self.0.fetch_add(1, SeqCst);
        panic!("release failure")
    }
}

#[tokio::test]
async fn shutdown_attempts_all_slots_and_preserves_every_group_failure() {
    let ended = Arc::new(AtomicUsize::new(0));
    let worker = |name: &'static str, count| {
        let disposed = ended.clone();
        worker_with(move || {
            let token = RejectDisposal(disposed.clone());
            Ok::<_, ()>(move |n: u8, _: &Context| {
                let _ = &token;
                Ok::<_, ()>(n)
            })
        })
        .named(name)
        .count(count)
    };
    let owner = parallel((worker("left", 2), worker("right", 3)))
        .split(|(a, b), n: u8| (a.job(n), b.job(n)))
        .join(|pair| pair)
        .persistent(Policy::default().reopen_on_use(true));
    owner.ready().await.unwrap();
    owner.ready().await.unwrap();
    assert_eq!(owner.step()(1).await.unwrap(), (1, 1));
    let first = owner.close().await.unwrap_err();
    assert_eq!(ended.load(SeqCst), 5);
    assert_eq!(
        first.to_string().matches("worker thread panicked").count(),
        5
    );
    assert!(first.to_string().contains("left:"));
    assert!(first.to_string().contains("right:"));
    assert_eq!(owner.dispose().await.unwrap_err(), first);
    assert_eq!(owner.ready().await.unwrap_err().code, "WRK_CLEANUP");
    assert_eq!(ended.load(SeqCst), 5);
}

#[tokio::test]
async fn termination_reaches_the_constructor_and_does_not_retry_it() {
    let entered = Arc::new(Notify::new());
    let started = entered.clone();
    let target = worker_with_signal(move |stop| {
        started.notify_one();
        let end = std::time::Instant::now() + LIMIT;
        while stop.check().is_ok() {
            assert!(std::time::Instant::now() < end);
            std::thread::yield_now();
        }
        Ok::<_, ()>(|_: (), _: &Context| Ok::<_, ()>(()))
    });
    let owner = parallel(target)
        .split(|g, _: ()| g.job(()))
        .join(|()| ())
        .persistent(Policy::default().reopen_on_use(true));
    let (ready, terminated) = tokio::time::timeout(LIMIT, async {
        tokio::join!(owner.ready(), async {
            entered.notified().await;
            owner.terminate().await
        })
    })
    .await
    .unwrap();
    assert_eq!(ready.unwrap_err().code, "WRK_UNAVAILABLE");
    terminated.unwrap();
    assert_eq!(owner.ready().await.unwrap_err().code, "WRK_CLOSED");
}

#[tokio::test]
async fn ordinary_and_idle_release_report_cleanup_without_losing_the_job_result() {
    use convee::ownership::Phase as Lifecycle;
    let released = Arc::new(AtomicUsize::new(0));
    let count = released.clone();
    let group = worker_with(move || {
        let resource = RejectDisposal(count.clone());
        Ok::<_, ()>(move |fail: bool, _: &Context| {
            let _ = &resource;
            if fail { Err("domain") } else { Ok(17) }
        })
    });
    let op = parallel(group)
        .split(|w, fail: bool| w.job(fail))
        .join(|v| v);
    for fail in [false, true] {
        let error = op(fail).await.unwrap_err();
        assert_eq!(error.code(), "RT_000");
        assert_eq!(error.cleanup.len(), 1);
        assert_eq!(error.domain().is_some(), fail);
        if fail {
            assert_eq!(
                error.domain().unwrap().failures[0].path,
                Vec::<usize>::new()
            );
        }
    }
    let owner = op.persistent(
        Policy::default()
            .idle_timeout(Duration::from_millis(25))
            .reopen_on_use(true),
    );
    assert_eq!(owner.step()(false).await.unwrap(), 17);
    tokio::time::timeout(LIMIT, async {
        while owner.status().phase != Lifecycle::Closed {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(owner.close().await.is_err());
    assert_eq!(owner.ready().await.unwrap_err().code, "WRK_CLEANUP");
    assert_eq!(released.load(SeqCst), 3);
}

#[tokio::test]
async fn exhausted_budget_cancels_active_siblings_and_rejects_queued_work() {
    let starts = Arc::new(AtomicUsize::new(0));
    let calls = Arc::new(AtomicUsize::new(0));
    let (created, invoked) = (starts.clone(), calls.clone());
    let (send, recv) = std::sync::mpsc::channel();
    let waiting = Arc::new(std::sync::Mutex::new(recv));
    let w = worker_with(move || {
        created.fetch_add(1, SeqCst);
        let (send, waiting, invoked) = (send.clone(), waiting.clone(), invoked.clone());
        Ok::<_, ()>(move |n: u8, ctx: &Context| {
            invoked.fetch_add(1, SeqCst);
            if n == 0 {
                waiting.lock().unwrap().recv_timeout(LIMIT).unwrap();
                panic!("no replacement permitted")
            }
            send.send(()).unwrap();
            let limit = std::time::Instant::now() + LIMIT;
            while ctx.check_cancelled().is_ok() {
                assert!(std::time::Instant::now() < limit);
                std::thread::yield_now();
            }
            Ok::<_, ()>(n)
        })
    })
    .count(2)
    .max_restarts(0);
    let owner = parallel(w)
        .collect()
        .split(|w, _: ()| [w.job(0), w.job(1), w.job(2)])
        .join(|v| v)
        .persistent(Policy::default());
    owner.ready().await.unwrap();
    let results = tokio::time::timeout(LIMIT, owner.step()(()))
        .await
        .unwrap()
        .unwrap();
    let codes = results.map(|r| r.unwrap_err().error.domain().unwrap().code());
    assert_eq!(codes, ["WRK_CRASH", "WRK_UNAVAILABLE", "WRK_UNAVAILABLE"]);
    assert_eq!(
        owner.step()(()).await.unwrap_err().domain().unwrap().code,
        "WRK_UNAVAILABLE"
    );
    assert_eq!(calls.load(SeqCst), 2);
    assert_eq!(starts.load(SeqCst), 2);
    owner.close().await.unwrap();
}

#[tokio::test]
async fn one_synchronous_slot_returns_every_queued_reply_in_order() {
    let op = parallel(worker(step(|n: u32| n + 1)))
        .max_pending(4096)
        .split(|w, _: ()| (0..4096).map(|n| w.job(n)).collect::<Vec<_>>())
        .join(|v| v);
    assert!(op(()).await.unwrap().into_iter().eq(1..=4096));
}
