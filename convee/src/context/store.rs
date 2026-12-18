//! Type-safe, shared values local to an invocation or to an identity.
use super::{Value, lock};
use crate::State;
use std::{
    any::TypeId,
    collections::HashMap,
    sync::{Arc, Mutex},
};

/// A set of typed entries for one step, plugin or invocation.
///
/// The key is the pair of a name and the concrete Rust type. Clones share
/// entries. Mutating a value in place requires explicit interior mutability.
/// No lock is held while calling user initialization or dropping old entries.
#[derive(Clone, Default)]
pub struct Store(Arc<Mutex<Entries>>);
type Entries = HashMap<(TypeId, Arc<str>), Value>;

impl Store {
    /// Look up a value of type T. Types with the same name are independent.
    pub fn get<T: State>(&self, key: &str) -> Option<Arc<T>> {
        let entry = lock(&self.0).get(&(TypeId::of::<T>(), key.into())).cloned();
        entry.map(typed)
    }

    /// Replace an entry and return its previous value if it existed.
    pub fn set<T: State>(&self, key: impl Into<Arc<str>>, value: T) -> Option<Arc<T>> {
        let key = (TypeId::of::<T>(), key.into());
        let old = lock(&self.0).insert(key, Arc::new(value));
        old.map(typed)
    }

    /// Get a shared value or install a new one. A race can evaluate `make`
    /// more than once, but all callers receive the winning entry.
    pub fn get_or_init<T: State>(&self, key: &str, make: impl FnOnce() -> T) -> Arc<T> {
        if let Some(value) = self.get(key) {
            return value;
        }
        let new = Arc::new(make());
        let key = (TypeId::of::<T>(), Arc::from(key));
        let winner = lock(&self.0)
            .entry(key)
            .or_insert_with(|| new.clone())
            .clone();
        typed(winner)
    }

    /// Remove one entry of the given name and type.
    pub fn remove<T: State>(&self, key: &str) -> Option<Arc<T>> {
        let old = lock(&self.0).remove(&(TypeId::of::<T>(), key.into()));
        old.map(typed)
    }

    /// Number of live entries in this store.
    pub fn len(&self) -> usize {
        lock(&self.0).len()
    }

    /// True if all entries have been removed.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Remove all entries. Existing Arc handles remain valid.
    pub fn clear(&self) {
        let old = std::mem::take(&mut *lock(&self.0));
        drop(old)
    }
}

fn typed<T: State>(value: Value) -> Arc<T> {
    value.downcast().expect("store keys include the entry type")
}
