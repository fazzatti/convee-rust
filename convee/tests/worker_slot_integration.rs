#![cfg(all(feature = "parallel", feature = "tokio"))]

use convee::{parallel::ThreadFactory, prelude::*};
use std::sync::{Arc, Mutex};

struct NamedThreads(Arc<Mutex<Vec<WorkerSlot>>>);

impl ThreadFactory for NamedThreads {
    fn start(&self, _: Box<dyn FnOnce() + Send>) -> std::io::Result<std::thread::JoinHandle<()>> {
        panic!("expected a slot-aware launch")
    }

    fn start_slot(
        &self,
        slot: &WorkerSlot,
        run: Box<dyn FnOnce() + Send>,
    ) -> std::io::Result<std::thread::JoinHandle<()>> {
        self.0.lock().unwrap().push(slot.clone());
        std::thread::Builder::new()
            .name(format!("{}-{}-{}", slot.group, slot.index, slot.id))
            .spawn(run)
    }
}

#[tokio::test]
async fn worker_slot_metadata_matches_both_sides_of_each_launch() {
    let launches = Arc::new(Mutex::new(Vec::new()));
    let initialized = Arc::new(Mutex::new(Vec::new()));
    let seen = initialized.clone();
    let group = worker_with_slot(move |slot| {
        let name = format!("{}-{}-{}", slot.group, slot.index, slot.id);
        assert_eq!(std::thread::current().name(), Some(name.as_str()));
        assert!(slot.signal.check().is_ok());
        seen.lock().unwrap().push(slot.clone());
        Ok::<_, ()>(move |(): (), _: &Context| Ok::<_, ()>(slot.id))
    })
    .named("parse")
    .count(2)
    .thread_factory(NamedThreads(launches.clone()));
    let owner = parallel(group)
        .split(|w, (): ()| w.job(()))
        .join(|v| v)
        .persistent(Policy::default());
    owner.ready().await.unwrap();
    owner.ready().await.unwrap();
    let mut slots = launches.lock().unwrap().clone();
    slots.sort_by_key(|s| s.index);
    assert_eq!(slots.len(), 2);
    assert_ne!(slots[0].id, slots[1].id);
    let threads = initialized.lock().unwrap().clone();
    assert_eq!(threads.len(), 2);
    for (index, slot) in slots.iter().enumerate() {
        assert_eq!(slot.group.as_ref(), "parse");
        assert_eq!((slot.index, slot.restart), (index, 0));
        assert!(threads.iter().any(|other| other.id == slot.id));
    }
    let id = owner.step()(()).await.unwrap();
    assert!(slots.iter().any(|slot| slot.id == id));
    assert!(slots.iter().all(|slot| slot.signal.check().is_ok()));
    owner.close().await.unwrap();
    assert!(threads.iter().all(|slot| slot.signal.check().is_err()));
    assert!(slots.iter().all(|slot| slot.signal.check().is_err()));
}

#[tokio::test]
async fn replacements_keep_the_index_and_reopening_resets_the_attempt() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let initialized = seen.clone();
    let group = worker_with_slot(move |slot| {
        initialized.lock().unwrap().push(slot.clone());
        Ok::<_, ()>(move |crash: bool, ctx: &Context| {
            assert!(!crash, "retire this thread");
            assert!(ctx.check_cancelled().is_ok());
            Ok::<_, ()>((slot.id, slot.index, slot.restart))
        })
    })
    .max_restarts(2);
    let owner = parallel(group)
        .collect()
        .split(|w, crash: bool| w.job(crash))
        .join(|v| v)
        .persistent(Policy::default().reopen_on_use(true));
    let run = owner.step();
    let mut previous = run(false).await.unwrap().unwrap();
    assert_eq!((previous.1, previous.2), (0, 0));
    for attempt in 1..=2 {
        let failure = run(true).await.unwrap().unwrap_err();
        assert_eq!(failure.error.domain().unwrap().code(), "WRK_CRASH");
        let next = run(false).await.unwrap().unwrap();
        assert_ne!(next.0, previous.0);
        assert_eq!((next.1, next.2), (0, attempt));
        assert_eq!(run(false).await.unwrap().unwrap(), next);
        previous = next;
    }
    owner.close().await.unwrap();
    assert_eq!(seen.lock().unwrap().len(), 3);
    let fresh = run(false).await.unwrap().unwrap();
    assert_ne!(fresh.0, previous.0);
    assert_eq!((fresh.1, fresh.2), (0, 0));
    owner.terminate().await.unwrap();
    let all = seen.lock().unwrap();
    assert_eq!(all.len(), 4);
    assert!(all.iter().all(|s| s.signal.check().is_err()));
}

#[tokio::test]
async fn empty_worker_names_fail_before_the_first_thread_starts() {
    for name in ["", " \t"] {
        let launches = Arc::new(Mutex::new(Vec::new()));
        let group = worker(step(|i: u8| i))
            .named(name)
            .thread_factory(NamedThreads(launches.clone()));
        let owner = parallel(group)
            .split(|w, n: u8| w.job(n))
            .join(|v| v)
            .persistent(Policy::default());
        assert_eq!(owner.ready().await.unwrap_err().code, "WRK_CONFIG");
        let error = owner.step()(1).await.unwrap_err();
        assert_eq!(error.domain().unwrap().code, "WRK_CONFIG");
        owner.dispose().await.unwrap();
        assert!(launches.lock().unwrap().is_empty());
    }
}

#[tokio::test]
async fn a_rejected_launch_cancels_the_slot_seen_by_the_factory() {
    struct Refuse(Arc<Mutex<Option<WorkerSlot>>>);

    impl ThreadFactory for Refuse {
        fn start(
            &self,
            _: Box<dyn FnOnce() + Send>,
        ) -> std::io::Result<std::thread::JoinHandle<()>> {
            Err(std::io::Error::other("thread unavailable"))
        }

        fn start_slot(
            &self,
            slot: &WorkerSlot,
            run: Box<dyn FnOnce() + Send>,
        ) -> std::io::Result<std::thread::JoinHandle<()>> {
            self.0.lock().unwrap().replace(slot.clone());
            self.start(run)
        }
    }

    let observed = Arc::new(Mutex::new(None));
    let target = worker(step(|v: u8| v)).thread_factory(Refuse(observed.clone()));
    let owner = parallel(target)
        .split(|w, i: u8| w.job(i))
        .join(|v| v)
        .persistent(Policy::default());
    assert_eq!(owner.ready().await.unwrap_err().code, "WRK_STARTUP");
    let slot = observed.lock().unwrap().take().unwrap();
    assert!(slot.signal.check().is_err());
    owner.dispose().await.unwrap();
}
