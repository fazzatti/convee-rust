use super::*;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Wake, Waker};

/// An executor can schedule another batch immediately in wake(). Even the
/// sender for a cancelled, never-dispatched ticket can wake the receiver.
struct Probe(Arc<Scheduler>, AtomicBool);

impl Wake for Probe {
    fn wake(self: Arc<Self>) {
        assert!(self.0.queue.try_lock().is_ok(), "woken with queue locked");
        self.1.store(true, Ordering::Release);
    }
}

#[test]
fn cancelled_tickets_wake_outside_the_scheduler_lock_and_skip_no_siblings() {
    let scheduler = Arc::new(Scheduler::new(Limits {
        global: 1,
        pending: 3,
        engine: Engine::Concurrent,
        groups: super::super::Generation::register(&crate::step(|n: u8| n)),
    }));
    let leaves = (0..3)
        .map(|n| Leaf {
            group: 0,
            path: [n].as_slice().into(),
        })
        .collect();
    let owner = Pool::new(|| unreachable!(), 1, None);
    let mut tickets = scheduler.admit(leaves, &owner).unwrap();
    let first = tickets.pop_front().unwrap();
    let mut second = tickets.pop_front().unwrap();
    let mut third = tickets.pop_front().unwrap();
    let probe = Arc::new(Probe(scheduler.clone(), false.into()));
    let waker = Waker::from(probe.clone());
    let mut cx = Context::from_waker(&waker);
    let token = Cancellation::default();
    assert!(
        std::pin::pin!(second.acquire(&token))
            .poll(&mut cx)
            .is_pending()
    );
    assert!(
        std::pin::pin!(third.acquire(&token))
            .poll(&mut cx)
            .is_pending()
    );
    drop(second);
    assert!(probe.1.swap(false, Ordering::AcqRel));
    assert_eq!(lock(&scheduler.queue).waiting.len(), 1);
    drop(first);
    assert!(probe.1.load(Ordering::Acquire));
    assert_eq!(third.ready.try_recv(), Ok(Some(())));
    drop(third);
    let q = lock(&scheduler.queue);
    assert!(q.waiting.is_empty() && q.running.is_empty());
    assert_eq!(q.counts, [0]);
}

#[cfg(feature = "parallel")]
#[test]
fn reservation_checks_close_before_capacity_and_group_availability() {
    let owner = Pool::new(|| unreachable!(), 1, None);
    let mut groups = Generation::register(&crate::step(|n: u8| n));
    let ready = Arc::new(AtomicBool::new(true));
    let flag = ready.clone();
    Arc::get_mut(&mut groups).unwrap()[0].available =
        Arc::new(move || flag.load(Ordering::Acquire));
    let scheduler = Arc::new(Scheduler::new(Limits {
        global: 1,
        pending: 1,
        engine: Engine::Parallel,
        groups,
    }));
    let take = || {
        scheduler.admit(
            vec![Leaf {
                group: 0,
                path: [].as_slice().into(),
            }],
            &owner,
        )
    };
    let active = take().unwrap();
    ready.store(false, Ordering::Release);
    assert_eq!(take().err().unwrap().code, "WRK_CAPACITY");
    drop(active);
    assert_eq!(take().err().unwrap().code, "WRK_UNAVAILABLE");
    owner.dispose();
    assert_eq!(take().err().unwrap().code, "WRK_CLOSED");
    ready.store(true, Ordering::Release);
    assert_eq!(take().err().unwrap().code, "WRK_CLOSED");
    let q = lock(&scheduler.queue);
    assert!(q.waiting.is_empty() && q.running.is_empty());
    assert_eq!(q.counts, [0]);
}

#[test]
fn cancellation_after_dispatch_still_rejects_an_immediate_permit() {
    let scheduler = Arc::new(Scheduler::new(Limits {
        global: 1,
        pending: 1,
        engine: Engine::Concurrent,
        groups: super::super::Generation::register(&crate::step(|n: u8| n)),
    }));
    let owner = Pool::new(|| unreachable!(), 1, None);
    let leaf = Leaf {
        group: 0,
        path: [].as_slice().into(),
    };
    let mut tickets = scheduler.admit(vec![leaf], &owner).unwrap();
    let token = Cancellation::default();
    token.cancel();
    let mut ticket = tickets.pop_front().unwrap();
    let mut cx = Context::from_waker(Waker::noop());
    assert_eq!(
        std::pin::pin!(ticket.acquire(&token)).poll(&mut cx),
        std::task::Poll::Ready(false)
    );
    drop(ticket);
    assert!(lock(&scheduler.queue).running.is_empty());
}

#[test]
fn release_debits_one_running_job_and_never_the_whole_group() {
    let mut groups = super::super::Generation::register(&crate::step(|n: u8| n));
    Arc::get_mut(&mut groups).unwrap()[0].limit = 2;
    let scheduler = Arc::new(Scheduler::new(Limits {
        global: 4,
        pending: 4,
        engine: Engine::Concurrent,
        groups,
    }));
    let owner = Pool::new(|| unreachable!(), 1, None);
    let leaves = (0..4)
        .map(|n| Leaf {
            group: 0,
            path: [n].as_slice().into(),
        })
        .collect();
    let mut tickets = scheduler.admit(leaves, &owner).unwrap();
    let snapshot = || {
        let q = lock(&scheduler.queue);
        (q.running.len(), q.waiting.len(), q.counts[0])
    };
    assert_eq!(snapshot(), (2, 2, 2));
    for expected in [(2, 1, 2), (2, 0, 2), (1, 0, 1), (0, 0, 0)] {
        drop(tickets.pop_front().unwrap());
        assert_eq!(snapshot(), expected);
    }
}
