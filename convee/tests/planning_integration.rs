//! A Process may prepare a fresh plan on every call. A failed preparation
//! must leave its enclosing call usable and cannot start a partial lifecycle.
use convee::{Immediate, Plan, Process, Unit, prelude::*};
use std::{
    convert::Infallible,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst},
    },
};

#[derive(Clone, Default)]
struct Changing {
    plans: Arc<AtomicUsize>,
    broken_id: Arc<AtomicBool>,
}

impl Unit for Changing {
    type Input = u8;
    type Output = u8;
    type BodyError = ();
    type Gates = Infallible;
    type Error = ();
    type Mode = Immediate;
    fn id(&self) -> Arc<str> {
        assert!(!self.broken_id.load(SeqCst), "missing identity");
        "changing".into()
    }
}

impl Process<()> for Changing {
    fn plan(&self) -> Plan<u8, u8, (), ()> {
        let attempt = self.plans.fetch_add(1, SeqCst);
        assert!(attempt & 1 == 1, "plan {attempt} rejected");
        Plan::domain(self.id(), |n, _| std::future::ready(Ok(n)))
    }
}

fn check(error: ConveeError<()>, name: &str) {
    assert_eq!(error.code(), "RT_PANIC");
    assert_eq!(error.trace.len(), 1);
    assert_eq!(error.trace[0].step.as_ref(), name);
    assert_eq!(error.trace[0].phase, Phase::Run);
    assert!(error.runtime_cause().unwrap().message.contains("rejected"));
    assert!(error.cleanup.is_empty());
}

#[test]
fn direct_and_context_calls_isolate_plan_failures_and_capture_each_attempt_once() {
    let changing = Changing::default();
    let unit = Step::new(changing.clone());
    check(unit(1).unwrap_err(), "changing");
    assert_eq!(unit(2).unwrap(), 2);
    check(unit.run(3).unwrap_err(), "changing");
    assert_eq!(unit.run(4).unwrap(), 4);
    let ctx = Context::with_capture((), Capture::All);
    check(unit.run_with(&ctx, 5).unwrap_err(), "changing");
    let snapshot = ctx.get("changing").unwrap();
    assert!(snapshot.error.unwrap().contains("plan 4 rejected"));
    assert_eq!(unit.run_with(&ctx, 6).unwrap(), 6);
    assert_eq!(ctx.output_of(&unit).as_deref(), Some(&6));
    changing.broken_id.store(true, SeqCst);
    check(unit(7).unwrap_err(), "<unknown>");
    assert_eq!(changing.plans.load(SeqCst), 7);
}

#[test]
fn failed_child_plan_preserves_its_frame_and_only_the_parent_can_finalize_or_recover() {
    let calls = Arc::new(AtomicUsize::new(0));
    let seen = calls.clone();
    let child = Step::new(Changing::default()).with_plugin(plugin().on_finally(move || {
        seen.fetch_add(1, SeqCst);
    }));
    let end = calls.clone();
    let parent = pipe(child)
        .named("parent")
        .with_plugin(plugin().on_finally(move || {
            end.fetch_add(10, SeqCst);
        }));
    let rejected = parent(1).unwrap_err();
    assert_eq!(rejected.trace.len(), 2);
    assert_eq!(rejected.trace[0].step.as_ref(), "changing");
    assert_eq!(rejected.trace[1].step.as_ref(), "parent");
    assert_eq!(calls.load(SeqCst), 10);
    let recovered = parent.with_plugin(plugin().on_failure(|e: ConveeError<()>, _: &u8| {
        assert_eq!(e.code(), "RT_PANIC");
        Ok::<_, ConveeError<()>>(42)
    }));
    assert_eq!(recovered(3).unwrap(), 3);
    assert_eq!(recovered(4).unwrap(), 42);
    assert_eq!(calls.load(SeqCst), 31);

    let tail = pipe(step(|n: u8| n + 1)).then(Step::new(Changing::default()));
    assert_eq!(tail(2).unwrap_err().trace[0].step.as_ref(), "changing");
    assert_eq!(tail(2).unwrap(), 3);
}

#[tokio::test]
async fn async_plans_are_frozen_at_call_but_history_is_written_only_on_poll() {
    let changing = Changing::default();
    let unit = Step::new(changing.clone()).as_async();
    let ctx = Context::with_capture((), Capture::All);
    let first = unit.run_with(&ctx, 1);
    assert_eq!(changing.plans.load(SeqCst), 1);
    assert!(ctx.previous().is_none());
    assert_eq!(unit(2).await.unwrap(), 2);
    check(first.await.unwrap_err(), "changing");
    assert!(ctx.previous().unwrap().error.is_some());
    check(unit(3).await.unwrap_err(), "changing");
    assert_eq!(unit(4).await.unwrap(), 4);
    drop(unit.supervised(&ctx, 5));
    assert_eq!(changing.plans.load(SeqCst), 5);
    assert!(ctx.previous().unwrap().error.unwrap().contains("plan 0"));
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn supervised_and_eager_runs_preserve_planning_panic_instead_of_losing_the_task() {
    let unit = Step::new(Changing::default());
    let ctx = Context::with_capture((), Capture::All);
    check(unit.supervised(&ctx, 1).await.unwrap_err(), "changing");
    assert_eq!(unit.supervised(&ctx, 2).await.unwrap(), 2);
    check(unit.start(&ctx, 3).await.unwrap_err(), "changing");
    assert_eq!(unit.start(&ctx, 4).await.unwrap(), 4);
    assert_eq!(ctx.output_of(&unit).as_deref(), Some(&4));
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn local_jobs_keep_the_plan_failure_at_the_job_and_continue_the_queue() {
    let run = concurrent(Step::new(Changing::default()))
        .collect()
        .concurrency(1)
        .split(|slot, n: u8| [slot.job(n), slot.job(n + 1)])
        .join(|v| v);
    let [bad, good] = run(11).await.unwrap();
    let error = bad.unwrap_err();
    assert_eq!(error.path, [0]);
    assert_eq!(error.error.trace[0].step.as_ref(), "changing");
    assert_eq!(good.unwrap(), 12);
}

#[cfg(all(feature = "tokio", feature = "parallel"))]
#[tokio::test]
async fn a_panicked_worker_plan_retires_the_slot_without_replaying_the_job() {
    let changing = Changing::default();
    let run = parallel(worker(Step::new(changing.clone())))
        .collect()
        .split(|slot, n: u8| [slot.job(n), slot.job(n + 1)])
        .join(|v| v);
    let [bad, good] = run(11).await.unwrap();
    assert_eq!(bad.unwrap_err().error.domain().unwrap().code(), "WRK_CRASH");
    assert_eq!(good.unwrap(), 12);
    assert_eq!(changing.plans.load(SeqCst), 2);
}

#[cfg(all(feature = "tokio", feature = "parallel"))]
#[tokio::test]
async fn caller_setup_panics_release_capacity_before_any_worker_receives_the_job() {
    struct Policy(Arc<AtomicBool>);

    impl Clone for Policy {
        fn clone(&self) -> Self {
            assert!(!self.0.swap(false, SeqCst), "caller setup failed");
            Self(self.0.clone())
        }
    }

    impl Policy {
        fn apply(&self, input: u8) -> u8 {
            assert!(!self.0.load(SeqCst));
            input + 1
        }
    }

    let calls = Arc::new(AtomicUsize::new(0));
    let seen = calls.clone();
    let policy = Policy(Arc::new(AtomicBool::new(true)));
    let group = worker(step(move |n: u8| {
        seen.fetch_add(1, SeqCst);
        n
    }))
    .count(1)
    .max_restarts(0)
    .with_plugin(plugin().on_input(move |n| policy.apply(n)));
    let run = parallel(group)
        .collect()
        .split(|slot, n: u8| [slot.job(n), slot.job(n + 1)])
        .join(|v| v);
    let [bad, good] = run(11).await.unwrap();
    let failure = bad.unwrap_err();
    assert_eq!(failure.path, [0]);
    assert_eq!(failure.error.code(), "RT_PANIC");
    let cause = failure.error.runtime_cause().unwrap();
    assert!(cause.message.contains("caller setup failed"));
    assert_eq!(good.unwrap(), 13);
    assert_eq!(calls.load(SeqCst), 1);
}
