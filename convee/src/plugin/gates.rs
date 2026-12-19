//! Each fallible gate adds one typed alternative without widening the
//! body's recovery channel. A later body recovery can never consume a gate error.

use crate::{Domain, Either};
use std::convert::Infallible;

/// Project body and hook failures into a single public error type.
///
/// The infallible case preserves the body error unchanged. Each fallible transformation
/// adds one `Either` layer while keeping recovery scoped to the body.
pub trait Gates: Domain + Sized {
    /// Alternatives visible to a caller when the body can still fail with E.
    type Combined<E: Domain>: Domain;
    /// Lift a successful body-error conversion or a rejected gate into the union.
    ///
    /// `Ok(E)` supplies the body error. `Err(Self)` supplies the active gate alternative.
    /// The returned type exposes both possibilities to the caller.
    fn combine<E: Domain>(source: Result<E, Self>) -> Self::Combined<E>;
}

impl Gates for Infallible {
    type Combined<E: Domain> = E;
    fn combine<E: Domain>(source: Result<E, Self>) -> E {
        source.expect("no fallible gates")
    }
}

impl<H: Domain, G: Gates> Gates for Either<H, G> {
    type Combined<E: Domain> = Either<H, G::Combined<E>>;
    fn combine<E: Domain>(source: Result<E, Self>) -> Self::Combined<E> {
        match source {
            Ok(e) => Either::Right(G::combine(Ok(e))),
            Err(Either::Left(h)) => Either::Left(h),
            Err(Either::Right(prior)) => Either::Right(G::combine(Err(prior))),
        }
    }
}
