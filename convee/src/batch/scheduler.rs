//! Whole-batch admission and FIFO selection among jobs with available capacity.
use super::{BatchError, Engine, Generation, GroupSpec, Leaf};
use crate::{
    Cancellation,
    context::{lock, unique},
    ownership::Pool,
};
use futures::{
    channel::oneshot,
    future::{self, Either},
};
use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex},
};

struct Waiting {
    id: u64,
    group: usize,
    send: oneshot::Sender<()>,
}

pub(super) struct Limits {
    pub global: usize,
    pub pending: usize,
    pub groups: Arc<[GroupSpec]>,
    pub engine: Engine,
}

#[derive(Default)]
struct Queue {
    waiting: VecDeque<Waiting>,
    running: HashMap<u64, usize>,
    counts: Vec<usize>,
}

impl Queue {
    fn dispatch(&mut self, limits: &Limits) -> Vec<oneshot::Sender<()>> {
        let mut ready = vec![];
        while self.running.len() < limits.global {
            let Some(pos) = crate::core::select(&self.waiting, |w| {
                crate::core::eligible(
                    self.running.len(),
                    limits.global,
                    self.counts[w.group],
                    limits.groups[w.group].limit,
                )
            }) else {
                break;
            };
            let next = self.waiting.remove(pos).expect("selected queue position");
            self.counts[next.group] = crate::core::claim(self.counts[next.group]);
            self.running.insert(next.id, next.group);
            ready.push(next.send);
        }
        ready
    }
}

fn notify(ready: Vec<oneshot::Sender<()>>) {
    for send in ready {
        let _ = send.send(());
    }
}

pub(super) struct Scheduler {
    pub(super) limits: Limits,
    queue: Mutex<Queue>,
}

/// The ticket releases admission on every exit, including dropped futures.
pub(super) struct Ticket {
    scheduler: Arc<Scheduler>,
    id: u64,
    ready: oneshot::Receiver<()>,
    pub leaf: Leaf,
}

impl Ticket {
    pub async fn acquire(&mut self, token: &Cancellation) -> bool {
        // A permit granted before the first poll needs no cancellation future.
        // Cancellation must still win if it raced with dispatch.
        if self.ready.try_recv() == Ok(Some(())) {
            return token.check().is_ok();
        }
        matches!(
            future::select(&mut self.ready, token.cancelled()).await,
            Either::Left(_)
        ) && token.check().is_ok()
    }
}

impl Drop for Ticket {
    fn drop(&mut self) {
        let mut queue = lock(&self.scheduler.queue);
        let cancelled = if let Some(group) = queue.running.remove(&self.id) {
            queue.counts[group] = crate::core::release(queue.counts[group]);
            None
        } else {
            let index = crate::core::select(&queue.waiting, |w| w.id == self.id)
                .expect("admitted ticket is running or queued");
            queue.waiting.remove(index)
        };
        let ready = queue.dispatch(&self.scheduler.limits);
        drop(queue);
        // Dropping a sender can synchronously run an executor's wake callback.
        drop(cancelled);
        notify(ready);
    }
}

impl Scheduler {
    pub fn new(limits: Limits) -> Self {
        let counts = vec![0; limits.groups.len()];
        Self {
            limits,
            queue: Mutex::new(Queue {
                counts,
                ..Default::default()
            }),
        }
    }

    pub fn admit(
        self: &Arc<Self>,
        leaves: Vec<Leaf>,
        owner: &Pool<Generation>,
    ) -> Result<VecDeque<Ticket>, BatchError> {
        let mut queue = lock(&self.queue);
        // The outer lease keeps this generation alive during an async split.
        // Reserve only if it is still open at this point. Later closes drain
        // every ticket in the batch, including those waiting for a slot.
        owner.check().map_err(BatchError::worker_admission)?;
        if !crate::core::room(
            queue.waiting.len(),
            queue.running.len(),
            leaves.len(),
            self.limits.pending,
        ) {
            return Err(BatchError::capacity(self.limits.engine));
        }
        for leaf in &leaves {
            let spec = &self.limits.groups[leaf.group];
            if !(spec.available)() {
                return Err(BatchError::unavailable(spec.name.clone()));
            }
        }
        let mut tickets = VecDeque::with_capacity(leaves.len());
        queue.waiting.reserve(leaves.len());
        for leaf in leaves {
            let id = unique();
            let (send, ready) = oneshot::channel();
            queue.waiting.push_back(Waiting {
                id,
                group: leaf.group,
                send,
            });
            tickets.push_back(Ticket {
                scheduler: self.clone(),
                id,
                ready,
                leaf,
            });
        }
        let ready = queue.dispatch(&self.limits);
        drop(queue);
        notify(ready);
        Ok(tickets)
    }
}

#[cfg(test)]
mod unit_tests;
