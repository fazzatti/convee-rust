//! A dynamic selection can omit only hooks whose absence preserves the
//! declared error surface. Type-changing plugins can be peeled statically.

use super::{Attach, Decorated, Install, PluginInfo};
use crate::{
    Plan, Process, State, Step, Unit,
    step::{AsAsync, Base},
};
use std::sync::Arc;

impl<D: Unit, P: Attach<D>> Step<Decorated<D, P>> {
    /// Return the definition before the most recent registration. This can
    /// restore a different domain error type. The original remains usable.
    ///
    /// Use this when the last plugin changed the error type. Cloning the previous
    /// definition preserves its IDs and any earlier registrations.
    pub fn without_last_plugin(&self) -> Step<D> {
        Step::new(self.definition.0.clone())
    }
}

/// This definition can drop registrations without changing its public error type.
///
/// The compiler checks every outer registration. A type-changing recovery must be removed
/// by returning to an earlier typed definition.
pub trait Filterable: Unit {}
impl<D: Base> Filterable for D {}
impl<D: Filterable, P: Attach<D, BodyError = D::BodyError, Gates = D::Gates>> Filterable
    for Decorated<D, P>
{
}
impl<D: Filterable> Filterable for AsAsync<D> {}
impl<D: Filterable> Filterable for Filtered<D> {}

/// An immutable local view with selected outer plugins omitted.
///
/// A filter keeps the original definition and the excluded registration ID. Registrations
/// attached to the returned view afterwards remain eligible.
#[derive(Clone)]
pub struct Filtered<D>(pub(crate) D, pub(crate) Arc<str>);

impl<D: Filterable> Step<D> {
    /// Derive a view without any existing registration with this ID.
    /// Subsequent registrations are unaffected. When hooks change the
    /// domain error type, use `without_last_plugin` or keep the base step.
    ///
    /// The original definition stays usable. An unknown ID leaves the effective behavior
    /// unchanged. This filter applies to the current layer. Use a child selector to remove
    /// a policy from an inner step.
    pub fn without_plugin(&self, id: impl Into<Arc<str>>) -> Step<Filtered<D>> {
        Step::new(Filtered(self.definition.clone(), id.into()))
    }
}

impl<D: Unit> Unit for Filtered<D> {
    const KIND: crate::FrameKind = D::KIND;
    type Input = D::Input;
    type Output = D::Output;
    type BodyError = D::BodyError;
    type Gates = D::Gates;
    type Error = D::Error;
    type Mode = D::Mode;
    fn id(&self) -> Arc<str> {
        self.0.id()
    }
    fn identity(&self) -> String {
        self.0.identity()
    }
    fn supervises(&self) -> bool {
        self.0.supervises()
    }
    fn registrations(&self, out: &mut Vec<PluginInfo>) {
        self.0.registrations(out);
        out.retain(|p| crate::core::keep(true, p.id == self.1));
    }
}

trait Select<S: State>: Process<S> {
    fn select(
        &self,
        include: &dyn Fn(&str) -> bool,
    ) -> Plan<Self::Input, Self::Output, Self::BodyError, S, Self::Gates>;
}

impl<D: Base + Process<S>, S: State> Select<S> for D {
    fn select(
        &self,
        _: &dyn Fn(&str) -> bool,
    ) -> Plan<Self::Input, Self::Output, Self::BodyError, S, Self::Gates> {
        self.plan()
    }
}
impl<D: Select<S>, S: State, P: Install<D, S, BodyError = D::BodyError, Gates = D::Gates>> Select<S>
    for Decorated<D, P>
{
    fn select(
        &self,
        include: &dyn Fn(&str) -> bool,
    ) -> Plan<Self::Input, Self::Output, Self::BodyError, S, Self::Gates> {
        let p = self.0.select(include);
        if include(&self.1.info().id) {
            self.1.install(p)
        } else {
            p
        }
    }
}

impl<D: Select<S>, S: State> Select<S> for AsAsync<D> {
    fn select(
        &self,
        include: &dyn Fn(&str) -> bool,
    ) -> Plan<Self::Input, Self::Output, Self::BodyError, S, Self::Gates> {
        self.0.select(include)
    }
}
impl<D: Select<S>, S: State> Select<S> for Filtered<D> {
    fn select(
        &self,
        include: &dyn Fn(&str) -> bool,
    ) -> Plan<Self::Input, Self::Output, Self::BodyError, S, Self::Gates> {
        self.0
            .select(&|id| crate::core::keep(include(id), id == self.1.as_ref()))
    }
}
impl<D: Select<S>, S: State> Process<S> for Filtered<D> {
    fn plan(&self) -> Plan<Self::Input, Self::Output, Self::BodyError, S, Self::Gates> {
        self.select(&|_| true)
    }
}
