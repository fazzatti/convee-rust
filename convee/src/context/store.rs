//! Type-safe, shared values local to an invocation or to an identity.
use super::{Value, lock};
use crate::State;
use std::{
    any::TypeId,
    borrow::Borrow,
    collections::{BTreeMap, HashMap},
    hash::{Hash, Hasher},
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

// Borrowing a tuple of references directly would require storing that tuple. Expose
// the same two parts for owned keys and stack lookups, keeping tuple hashing intact.
trait Key {
    fn parts(&self) -> (TypeId, &str);
}

impl<K: AsRef<str>> Key for (TypeId, K) {
    fn parts(&self) -> (TypeId, &str) {
        (self.0, self.1.as_ref())
    }
}

impl Hash for dyn Key + '_ {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.parts().hash(state)
    }
}

impl PartialEq for dyn Key + '_ {
    fn eq(&self, other: &Self) -> bool {
        self.parts() == other.parts()
    }
}

impl Eq for dyn Key + '_ {}

impl<'a> Borrow<dyn Key + 'a> for (TypeId, Arc<str>) {
    fn borrow(&self) -> &(dyn Key + 'a) {
        self
    }
}

impl Store {
    /// Look up a value of type T. Types with the same name are independent.
    ///
    /// The returned handle shares the stored allocation. An unknown name or missing type
    /// returns `None`.
    pub fn get<T: State>(&self, key: &str) -> Option<Arc<T>> {
        let lookup = (TypeId::of::<T>(), key);
        let entry = lock(&self.0).get(&lookup as &dyn Key).cloned();
        entry.map(typed)
    }

    /// Check for a name and type, including a stored `Option::None`.
    ///
    /// The result describes membership at the time of the call. No payload is cloned.
    pub fn contains_key<T: State>(&self, key: &str) -> bool {
        let lookup = (TypeId::of::<T>(), key);
        lock(&self.0).contains_key(&lookup as &dyn Key)
    }

    /// Take an ordered snapshot of all entries of one concrete type.
    ///
    /// The returned map has its own keys and shares each value through an `Arc`.
    /// Editing the map or replacing a stored value leaves the other container
    /// unchanged. Interior mutations remain visible through existing handles.
    pub fn entries<T: State>(&self) -> BTreeMap<Arc<str>, Arc<T>> {
        let id = TypeId::of::<T>();
        lock(&self.0)
            .iter()
            .filter(|((kind, _), _)| *kind == id)
            .map(|((_, key), value)| (key.clone(), typed(value.clone())))
            .collect()
    }

    /// Replace an entry and return its previous value if it existed.
    ///
    /// The new value is stored under its concrete type and the supplied name. Other types
    /// under the same name remain untouched.
    pub fn set<T: State>(&self, key: impl Into<Arc<str>>, value: T) -> Option<Arc<T>> {
        let key = (TypeId::of::<T>(), key.into());
        let old = lock(&self.0).insert(key, Arc::new(value));
        old.map(typed)
    }

    /// Get a shared value or install a new one. A race can evaluate `make`
    /// more than once, but all callers receive the winning entry.
    ///
    /// The initializer runs outside the store lock. Every successful caller gets an
    /// `Arc<T>` to the selected value.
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
    ///
    /// A missing name or type returns `None`. Existing handles remain valid after removal.
    pub fn remove<T: State>(&self, key: &str) -> Option<Arc<T>> {
        let lookup = (TypeId::of::<T>(), key);
        let old = lock(&self.0).remove(&lookup as &dyn Key);
        old.map(typed)
    }

    /// Number of live entries in this store.
    ///
    /// Each name and type pair counts once. Other threads can update the store immediately
    /// after this read.
    pub fn len(&self) -> usize {
        lock(&self.0).len()
    }

    /// True if all entries have been removed.
    ///
    /// The result describes this instant. Use `get_or_init` to share a value across
    /// concurrent initializers.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Remove all entries. Existing Arc handles remain valid.
    ///
    /// The call drains the entries shared by all clones of this store. It releases the lock
    /// before dropping the removed values.
    pub fn clear(&self) {
        let old = std::mem::take(&mut *lock(&self.0));
        drop(old)
    }
}

fn typed<T: State>(value: Value) -> Arc<T> {
    value.downcast().expect("store keys include the entry type")
}
