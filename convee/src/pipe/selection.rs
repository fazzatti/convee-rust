//! Rebuild edited child paths inside out. Outer plugins are re-checked
//! against the new error type, even when the inner edit changes that type.
use super::{Chain, DuplicateId, First, Pipe, Then};
use crate::{
    Merge, Step, Unit,
    plugin::{Attach, Decorated, Filterable, Filtered},
    step::AsAsync,
};
use std::sync::Arc;

/// Inspect direct child identities without building or executing a plan.
#[doc(hidden)]
pub trait Inspect: Unit {
    fn direct(&self) -> Vec<(Arc<str>, String)>;

    fn check_ids(&self) -> Result<(), DuplicateId> {
        let parent = self.id();
        let children = self.direct();
        let pairs = children.iter().map(|(id, key)| (id, key.as_str()));
        let mut seen = std::collections::BTreeMap::new();
        crate::core::check_children(&&parent, pairs, |id, key| seen.insert(*id, *key))
            .map_err(|id| DuplicateId(id.clone()))
    }
}

impl<C: Chain> Inspect for Pipe<C> {
    fn direct(&self) -> Vec<(Arc<str>, String)> {
        let mut ids = Vec::with_capacity(C::LEN);
        self.chain.children(&mut ids);
        ids
    }
}
impl<D: Inspect, P: Attach<D>> Inspect for Decorated<D, P> {
    fn direct(&self) -> Vec<(Arc<str>, String)> {
        self.0.direct()
    }
}
impl<D: Inspect> Inspect for AsAsync<D> {
    fn direct(&self) -> Vec<(Arc<str>, String)> {
        self.0.direct()
    }
}
impl<D: Inspect> Inspect for Filtered<D> {
    fn direct(&self) -> Vec<(Arc<str>, String)> {
        self.0.direct()
    }
}

/// Provides typed access to the direct children of a pipeline.
///
/// A manually assembled chain exposes positions. The `pipe` attribute generates named
/// accessors that preserve the concrete type at each position.
pub trait Selectable<R>: Unit {
    /// Named or positional accessors for this exact pipeline.
    type Selection;
    /// Remember the outer layers that will be replayed after the edit.
    ///
    /// The returned selector retains this reconstruction path. Each child accessor can use
    /// it to return the edited outer pipeline.
    fn select(&self, rebuild: R) -> Self::Selection;
}

/// A path back to the outermost pipeline after replacing a selected step.
///
/// The edited child must still fit its neighbors. The associated `Derived` type includes
/// compatible plugins, filters and any asynchronous promotion.
pub trait Rebuild<D: Unit> {
    /// Full definition after restoring the outer layers.
    type Derived: Unit;
    /// Assemble the edited child and restore compatible wrappers.
    ///
    /// Takes the replacement step by value and returns the whole derived pipeline. If the
    /// replacement breaks a connection or policy, the edit fails at compile time.
    fn rebuild(self, child: Step<D>) -> Step<Self::Derived>;
}

/// Complete an edit when there are no remaining outer layers.
///
/// The rebuilt value is the supplied child. This is the initial return path used by
/// `steps()`.
pub struct End;
impl<D: Unit> Rebuild<D> for End {
    type Derived = D;
    fn rebuild(self, child: Step<D>) -> Step<D> {
        child
    }
}

impl<D: Unit> Step<D> {
    /// Inspect or derive the direct children of a pipeline. Named pipes
    /// provide an accessor per child. A manual chain uses last and previous.
    /// Any existing outer plugins must also accept the edited pipeline.
    pub fn steps(&self) -> <D as Selectable<End>>::Selection
    where
        D: Selectable<End>,
    {
        self.definition.select(End)
    }
}

/// Restore a registered plugin on the edited definition.
///
/// The compiler checks the plugin against the new signature before producing the enclosing
/// pipeline. A recovery hook tied to the previous error type can reject an incompatible
/// edit.
pub struct Layer<P, R>(P, R);
impl<D: Unit, P: Attach<D>, R: Rebuild<Decorated<D, P>>> Rebuild<D> for Layer<P, R> {
    type Derived = R::Derived;
    fn rebuild(self, child: Step<D>) -> Step<Self::Derived> {
        self.1.rebuild(child.with_plugin(self.0))
    }
}
impl<D: Selectable<Layer<P, R>>, P: Attach<D>, R> Selectable<R> for Decorated<D, P> {
    type Selection = D::Selection;
    fn select(&self, rebuild: R) -> Self::Selection {
        self.0.select(Layer(self.1.clone(), rebuild))
    }
}

/// Restore an explicit asynchronous call boundary.
///
/// Rebuilding applies `as_async()` to the edited child so any outer async registrations
/// remain valid.
pub struct Lift<R>(R);
impl<D: Unit, R: Rebuild<AsAsync<D>>> Rebuild<D> for Lift<R> {
    type Derived = R::Derived;
    fn rebuild(self, child: Step<D>) -> Step<Self::Derived> {
        self.0.rebuild(child.as_async())
    }
}
impl<D: Selectable<Lift<R>>, R> Selectable<R> for AsAsync<D> {
    type Selection = D::Selection;
    fn select(&self, rebuild: R) -> Self::Selection {
        self.0.select(Lift(rebuild))
    }
}

/// Restore an immutable filter on outer registrations.
///
/// Rebuilding applies the stored exclusion to the edited pipeline. The edited registration
/// chain must still support type-preserving removal.
pub struct Omit<R>(Arc<str>, R);
impl<D: Filterable, R: Rebuild<Filtered<D>>> Rebuild<D> for Omit<R> {
    type Derived = R::Derived;
    fn rebuild(self, child: Step<D>) -> Step<Self::Derived> {
        self.1.rebuild(child.without_plugin(self.0))
    }
}
impl<D: Selectable<Omit<R>>, R> Selectable<R> for Filtered<D> {
    type Selection = D::Selection;
    fn select(&self, rebuild: R) -> Self::Selection {
        self.0.select(Omit(self.1.clone(), rebuild))
    }
}

/// Select a direct child from the end of a manual pipeline.
///
/// Start at `last()` and use `previous()` to move toward the first stage. Selecting a
/// position never executes the pipeline.
pub struct Positions<C, R>(Pipe<C>, R);
impl<C: Chain, R> Selectable<R> for Pipe<C> {
    type Selection = Positions<C, R>;
    fn select(&self, rebuild: R) -> Self::Selection {
        Positions(self.clone(), rebuild)
    }
}

/// One position within a manual pipeline, including the return path.
///
/// Call `get()` for a standalone step or `edit()` to obtain the entire derived pipeline.
/// Moving the cursor consumes the current position.
pub struct Cursor<C, R>(Pipe<C>, R);
impl<C: Chain, R> Positions<C, R> {
    /// Select the last direct child of a manually constructed pipeline.
    ///
    /// Returns a typed cursor for the final position. Chains are nonempty, so the cursor
    /// always identifies a child.
    pub fn last(self) -> Cursor<C, R> {
        Cursor(self.0, self.1)
    }
}

/// Reattach the original suffix after editing a prefix.
///
/// The stored child must still accept the prefix output. Any change in the prefix error
/// type is reflected in the resulting chain.
pub struct Append<B, R>(B, R);
impl<A: Chain, B: Unit<Input = A::Output>, R: Rebuild<Pipe<Then<A, B>>>> Rebuild<Pipe<A>>
    for Append<B, R>
where
    A::Mode: Merge<B::Mode>,
{
    type Derived = R::Derived;
    fn rebuild(self, prefix: Step<Pipe<A>>) -> Step<Self::Derived> {
        self.1.rebuild(prefix.then(Step::new(self.0)))
    }
}

impl<A: Chain, B: Unit<Input = A::Output>, R> Cursor<Then<A, B>, R>
where
    A::Mode: Merge<B::Mode>,
{
    /// Move one direct child toward the start of the pipeline.
    ///
    /// The returned cursor retains the skipped suffix for reconstruction. The first
    /// position has no `previous()` method.
    pub fn previous(self) -> Cursor<A, Append<B, R>> {
        let Pipe {
            chain: Then(a, b),
            id,
            identity,
        } = self.0;
        Cursor(
            Pipe {
                chain: a,
                id,
                identity,
            },
            Append(b, self.1),
        )
    }
    /// Copy this child into an independent step.
    ///
    /// The returned step preserves that occurrence's identity and policies. It can be
    /// invoked independently without running the enclosing pipeline.
    pub fn get(self) -> Step<B> {
        Step::new(self.0.chain.1)
    }
    /// Return a new whole pipeline with a plugin added to this position.
    ///
    /// The supplied registration must fit the selected child's input, output and error
    /// types. Only this position changes, even if the same definition appears elsewhere.
    pub fn with_plugin<P: Attach<B>>(self, p: P) -> Step<R::Derived>
    where
        Then<A, Decorated<B, P>>: Chain,
        R: Rebuild<Pipe<Then<A, Decorated<B, P>>>>,
    {
        self.edit(|child| child.with_plugin(p))
    }
    /// Remove all matching type-preserving registrations at this position.
    ///
    /// Returns the full derived pipeline. An unmatched ID leaves behavior unchanged. Other
    /// occurrences and outer registrations remain intact.
    pub fn without_plugin(self, id: impl Into<Arc<str>>) -> Step<R::Derived>
    where
        B: Filterable,
        Then<A, Filtered<B>>: Chain,
        R: Rebuild<Pipe<Then<A, Filtered<B>>>>,
    {
        self.edit(|child| child.without_plugin(id))
    }
    /// Apply a typed edit and return the rebuilt pipeline. The child must
    /// retain its input and output. Error types are recomputed.
    ///
    /// The callback takes the current step and returns a compatible replacement. Outer
    /// layers are reapplied and checked against its new error and execution types. The
    /// original pipeline is unchanged.
    pub fn edit<T>(self, change: impl FnOnce(Step<B>) -> Step<T>) -> Step<R::Derived>
    where
        T: Unit<Input = B::Input, Output = B::Output>,
        Then<A, T>: Chain,
        R: Rebuild<Pipe<Then<A, T>>>,
    {
        let Pipe {
            chain: Then(a, b),
            id,
            identity,
        } = self.0;
        self.1.rebuild(Step::new(Pipe {
            chain: Then(a, change(Step::new(b)).definition),
            id,
            identity,
        }))
    }
}

impl<D: Unit, R> Cursor<First<D>, R> {
    /// Copy the first child into an independent step.
    ///
    /// The returned step preserves that occurrence's identity and policies. It can be
    /// invoked independently without running the enclosing pipeline.
    pub fn get(self) -> Step<D> {
        Step::new(self.0.chain.0)
    }
    /// Add a plugin to the first child and restore the remaining stages.
    ///
    /// The supplied registration must fit the selected child's input, output and error
    /// types. Only this position changes, even if the same definition appears elsewhere.
    pub fn with_plugin<P: Attach<D>>(self, p: P) -> Step<R::Derived>
    where
        R: Rebuild<Pipe<First<Decorated<D, P>>>>,
    {
        self.edit(|child| child.with_plugin(p))
    }
    /// Remove all matching type-preserving registrations at this position.
    ///
    /// Returns the full derived pipeline. An unmatched ID leaves behavior unchanged. Other
    /// occurrences and outer registrations remain intact.
    pub fn without_plugin(self, id: impl Into<Arc<str>>) -> Step<R::Derived>
    where
        D: Filterable,
        R: Rebuild<Pipe<First<Filtered<D>>>>,
    {
        self.edit(|child| child.without_plugin(id))
    }
    /// Apply a typed edit while keeping the input and output of the first child.
    ///
    /// The callback takes the current step and returns a compatible replacement. Outer
    /// layers are reapplied and checked against its new error and execution types. The
    /// original pipeline is unchanged.
    pub fn edit<T>(self, change: impl FnOnce(Step<D>) -> Step<T>) -> Step<R::Derived>
    where
        T: Unit<Input = D::Input, Output = D::Output>,
        R: Rebuild<Pipe<First<T>>>,
    {
        let Pipe {
            chain: First(d),
            id,
            identity,
        } = self.0;
        self.1.rebuild(Step::new(Pipe {
            chain: First(change(Step::new(d)).definition),
            id,
            identity,
        }))
    }
}
