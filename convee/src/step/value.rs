//! Transport for one invocation. No cache, downcast or type-based size heuristic.
//! Keep an owned value until a reader needs it in more than one place.
use super::Data;
use crate::{Context, Phase, core::Exposure};
use std::sync::Arc;

/// Private protocol shared by the driver, generated code and structural children.
#[derive(Clone)]
#[doc(hidden)]
pub enum Payload<T> {
    Owned(T),
    Shared(Arc<T>),
}

impl<T> From<T> for Payload<T> {
    fn from(value: T) -> Self {
        Self::Owned(value)
    }
}

impl<T> Payload<T> {
    pub fn view(&self) -> &T {
        match self {
            Self::Owned(value) => value,
            Self::Shared(value) => value,
        }
    }

    pub(crate) fn share(self) -> Arc<T> {
        match self {
            Self::Owned(value) => Arc::new(value),
            Self::Shared(value) => value,
        }
    }
}

impl<T: Data> Payload<T> {
    pub fn edit(&mut self) -> &mut T {
        match self {
            Self::Owned(value) => value,
            Self::Shared(value) => Arc::make_mut(value),
        }
    }

    pub(crate) fn take(self) -> T {
        match self {
            Self::Owned(value) => value,
            Self::Shared(value) => Arc::unwrap_or_clone(value),
        }
    }

    // Keep the original allocation for a by-value consumer whenever we still own it.
    // A shared value already has a stable snapshot, even at a consuming boundary.
    pub(super) fn record<S>(self, ctx: &Context<S>, phase: Phase, exposure: Exposure) -> Self {
        let (next, snapshot) = match (exposure, self) {
            (Exposure::Skip, value) => return value,
            (Exposure::Copy, Self::Owned(value)) => {
                let saved = Arc::new(value.clone());
                (Self::Owned(value), saved)
            }
            (_, value) => {
                let saved = value.share();
                (Self::Shared(saved.clone()), saved)
            }
        };
        match phase {
            Phase::Input => ctx.input(snapshot),
            _ => ctx.output(snapshot),
        }
        next
    }
}

// Convert inside the lifecycle guard, before cleanup. A user's Clone can panic.
pub(super) trait Delivery<T: Data>: 'static {
    type Output: Send + 'static;
    const BORROWS: bool;
    fn finish(value: Payload<T>) -> Self::Output;
}

pub(super) enum Return {}
pub(super) enum Forward {}
pub(super) enum Share {}

impl<T: Data> Delivery<T> for Share {
    type Output = Arc<T>;
    const BORROWS: bool = true;
    fn finish(result: Payload<T>) -> Self::Output {
        result.share()
    }
}

impl<T: Data> Delivery<T> for Return {
    type Output = T;
    const BORROWS: bool = false;
    fn finish(value: Payload<T>) -> T {
        value.take()
    }
}

impl<T: Data> Delivery<T> for Forward {
    type Output = Payload<T>;
    const BORROWS: bool = true;
    fn finish(value: Payload<T>) -> Self::Output {
        value
    }
}
