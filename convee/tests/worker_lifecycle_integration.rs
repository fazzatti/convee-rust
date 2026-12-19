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
