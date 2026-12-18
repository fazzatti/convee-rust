#![doc = include_str!("README.md")]
use crate::{
    Context, Data, Domain, Either, Merge, Mode, Outcome, Plan, Process, State, Step, Unit,
};
use futures::{FutureExt, future::BoxFuture};
use std::sync::Arc;

/// The initial child of a flat chain.
#[doc(hidden)]
#[derive(Clone)]
pub struct First<D>(pub D);
/// A direct child appended after a prefix.
#[doc(hidden)]
#[derive(Clone)]
pub struct Then<A, B>(pub A, pub B);

/// A complete pipeline is itself a single composable execution unit.
#[derive(Clone)]
pub struct Pipe<C> {
    #[doc(hidden)]
    pub chain: C,
    id: Arc<str>,
    identity: u64,
}

/// Start a pipeline with one step, preserving its input and output types.
///
/// Append compatible children with `.then(...)`. Each consumes its
/// predecessor's successful output. Including an async child makes the
/// resulting callable asynchronous.
///
/// # Errors
///
/// Invalid direct identities return `PIP_DUPLICATE` before hooks start.
/// If a child fails, downstream children are skipped and the failure
/// enters pipeline recovery with its original trace.
pub fn pipe<D: Unit>(first: Step<D>) -> Step<Pipe<First<D>>> {
    let identity = crate::context::unique();
    Step::new(Pipe {
        chain: First(first.definition),
        id: format!("pipe-{identity}").into(),
        identity,
    })
}

/// A nonempty sequence whose output becomes the next child's input.
#[doc(hidden)]
pub trait Chain: Data {
    type Input: Data;
    type Output: Data;
    type Error: Domain;
    type Mode: Mode;
    fn children(&self, ids: &mut Vec<(Arc<str>, String)>);
    fn supervises(&self) -> bool;
}

#[doc(hidden)]
pub trait Execute<S: State>: Chain {
    fn sequence(
        &self,
        ctx: Context<S>,
        input: Self::Input,
    ) -> BoxFuture<'static, Outcome<Self::Output, Self::Error>>;
}

impl<D: Unit> Chain for First<D> {
    type Input = D::Input;
    type Output = D::Output;
    type Error = D::Error;
    type Mode = D::Mode;
    fn supervises(&self) -> bool {
        self.0.supervises()
    }
    fn children(&self, ids: &mut Vec<(Arc<str>, String)>) {
        ids.push((self.0.id(), self.0.identity()));
    }
}

impl<D: Process<S>, S: State> Execute<S> for First<D> {
    fn sequence(
        &self,
        ctx: Context<S>,
        input: D::Input,
    ) -> BoxFuture<'static, Outcome<D::Output, D::Error>> {
        self.0.plan().execute(ctx, input)
    }
}

impl<A: Chain, B: Unit<Input = A::Output>> Chain for Then<A, B>
where
    A::Mode: Merge<B::Mode>,
{
    type Input = A::Input;
    type Output = B::Output;
    type Error = Either<A::Error, B::Error>;
    type Mode = <A::Mode as Merge<B::Mode>>::Output;
    fn supervises(&self) -> bool {
        self.0.supervises() || self.1.supervises()
    }
    fn children(&self, ids: &mut Vec<(Arc<str>, String)>) {
        self.0.children(ids);
        ids.push((self.1.id(), self.1.identity()));
    }
}

impl<A: Execute<S>, B: Process<S, Input = A::Output>, S: State> Execute<S> for Then<A, B>
where
    A::Mode: Merge<B::Mode>,
{
    fn sequence(
        &self,
        ctx: Context<S>,
        input: A::Input,
    ) -> BoxFuture<'static, Outcome<B::Output, Self::Error>> {
        let first = self.0.sequence(ctx.clone(), input);
        let next = self.1.clone();
        crate::core::advance(
            async move { first.await.map_err(|e| e.map(Either::Left)) },
            move |value| async move {
                next.plan()
                    .execute(ctx, value)
                    .await
                    .map_err(|e| e.map(Either::Right))
            },
        )
        .boxed()
    }
}

/// A parent and its direct children must be unambiguous.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DuplicateId(pub Arc<str>);

impl std::fmt::Display for DuplicateId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ambiguous pipeline identifier '{}'", self.0)
    }
}
impl std::error::Error for DuplicateId {}

mod selection;
pub use selection::*;

impl<C: Chain> Pipe<C> {
    #[doc(hidden)]
    pub fn from_chain(name: &'static str, chain: C) -> Self {
        Self {
            chain,
            id: name.into(),
            identity: crate::context::unique(),
        }
    }
    fn validate(&self) -> Result<(), DuplicateId> {
        let mut ids = vec![];
        self.chain.children(&mut ids);
        let mut seen = std::collections::BTreeMap::new();
        for (id, key) in ids {
            let previous = seen.insert(id.clone(), key.clone());
            if crate::core::ambiguous(
                self.id == id,
                previous.is_some(),
                previous.as_ref() == Some(&key),
            ) {
                return Err(DuplicateId(id));
            }
        }
        Ok(())
    }
}

impl<C: Chain> Unit for Pipe<C> {
    type Input = C::Input;
    type Output = C::Output;
    type BodyError = C::Error;
    type Gates = ::std::convert::Infallible;
    type Error = C::Error;
    type Mode = C::Mode;
    fn supervises(&self) -> bool {
        self.chain.supervises()
    }
    fn id(&self) -> Arc<str> {
        self.id.clone()
    }
    fn identity(&self) -> String {
        self.identity.to_string()
    }
}

impl<C: Chain> crate::step::Base for Pipe<C> {}
impl<C: Execute<S>, S: State> Process<S> for Pipe<C> {
    fn plan(&self) -> Plan<Self::Input, Self::Output, Self::Error, S> {
        let chain = self.chain.clone();
        let mut p = Plan::new(self.id(), move |i, c| chain.sequence(c, i));
        p.supervised = self.supervises();
        p.invalid = self.validate().err().map(|e| e.0);
        p
    }
}

impl<C: Chain> Step<Pipe<C>> {
    /// Append a child. Incompatible types are rejected by the compiler.
    pub fn then<B: Unit<Input = C::Output>>(self, next: Step<B>) -> Step<Pipe<Then<C, B>>>
    where
        C::Mode: Merge<B::Mode>,
    {
        let Pipe {
            chain,
            id,
            identity,
        } = self.definition;
        Step::new(Pipe {
            chain: Then(chain, next.definition),
            id,
            identity,
        })
    }

    /// Provide a stable name for this pipeline.
    pub fn named(self, id: impl Into<Arc<str>>) -> Self {
        Self::new(Pipe {
            id: id.into(),
            ..self.definition
        })
    }

    /// Check for identity conflicts without executing the pipeline.
    pub fn validate(&self) -> Result<(), DuplicateId> {
        self.definition.validate()
    }

    /// Inspect direct child names in execution order.
    pub fn children(&self) -> Vec<Arc<str>> {
        let mut ids = vec![];
        self.definition.chain.children(&mut ids);
        ids.into_iter().map(|(id, _)| id).collect()
    }
}

/// Compose a nonempty list of steps or nested pipelines.
#[macro_export]
macro_rules! chain {
    ($first:expr $(, $next:expr)* $(,)?) => {
        $crate::pipe($first)$(.then($next))*
    };
}
