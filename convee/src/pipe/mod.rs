#![doc = include_str!("README.md")]
use crate::step::Payload;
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
///
/// Its input is the first child's input. Its output is the final child's output. Each
/// additional edge introduces an `Either` alternative for a child failure.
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
    const LEN: usize = 0;
    type Input: Data;
    type Output: Data;
    type Error: Domain;
    type Mode: Mode;
    fn children(&self, ids: &mut Vec<(Arc<str>, String)>);
    fn supervises(&self) -> bool;
}

#[doc(hidden)]
pub trait Execute<S: State>: Chain {
    // Custom executors can inspect the enclosing context. Built-in sequences
    // expose a separate invocation to each child.
    const CHILD_SCOPES_ONLY: bool = false;
    fn sequence(
        &self,
        ctx: Context<S>,
        input: Self::Input,
    ) -> BoxFuture<'static, Outcome<Self::Output, Self::Error>>;

    // Existing custom chains keep their owned signature.
    fn sequence_value(
        &self,
        ctx: Context<S>,
        input: Payload<Self::Input>,
    ) -> BoxFuture<'static, Outcome<Payload<Self::Output>, Self::Error>> {
        self.sequence(ctx, input.take())
            .map(|result| result.map(Payload::Owned))
            .boxed()
    }
}

impl<D: Unit> Chain for First<D> {
    const LEN: usize = 1;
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
    const CHILD_SCOPES_ONLY: bool = true;
    fn sequence(
        &self,
        ctx: Context<S>,
        input: D::Input,
    ) -> BoxFuture<'static, Outcome<D::Output, D::Error>> {
        crate::step::execution::child(&self.0, ctx, Payload::Owned(input))
    }

    fn sequence_value(
        &self,
        ctx: Context<S>,
        input: Payload<D::Input>,
    ) -> BoxFuture<'static, Outcome<Payload<D::Output>, D::Error>> {
        crate::step::execution::forward(&self.0, ctx, input)
    }
}

impl<A: Chain, B: Unit<Input = A::Output>> Chain for Then<A, B>
where
    A::Mode: Merge<B::Mode>,
{
    const LEN: usize = A::LEN + 1;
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
    const CHILD_SCOPES_ONLY: bool = A::CHILD_SCOPES_ONLY;
    fn sequence(
        &self,
        ctx: Context<S>,
        input: A::Input,
    ) -> BoxFuture<'static, Outcome<B::Output, Self::Error>> {
        // Materialize the final value inside the last child's panic and cleanup
        // boundary. A user-defined Clone can unwind when a snapshot survives.
        let first = self.0.sequence_value(ctx.clone(), Payload::Owned(input));
        let next = self.1.clone();
        crate::core::advance(
            async move { first.await.map_err(|e| e.map(Either::Left)) },
            move |value| async move {
                crate::step::execution::child(&next, ctx, value)
                    .await
                    .map_err(|e| e.map(Either::Right))
            },
        )
        .boxed()
    }

    fn sequence_value(
        &self,
        ctx: Context<S>,
        input: Payload<A::Input>,
    ) -> BoxFuture<'static, Outcome<Payload<B::Output>, Self::Error>> {
        let first = self.0.sequence_value(ctx.clone(), input);
        let next = self.1.clone();
        crate::core::advance(
            async move { first.await.map_err(|e| e.map(Either::Left)) },
            move |value| async move {
                crate::step::execution::forward(&next, ctx, value)
                    .await
                    .map_err(|e| e.map(Either::Right))
            },
        )
        .boxed()
    }
}

/// A parent and its direct children must be unambiguous.
///
/// The contained ID is the first direct name that conflicts with the parent or a different
/// definition. Repeated use of one definition is valid.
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
    pub fn from_chain(name: impl Into<Arc<str>>, chain: C) -> Self {
        Self {
            chain,
            id: name.into(),
            identity: crate::context::unique(),
        }
    }
}

impl<C: Chain> Unit for Pipe<C> {
    const KIND: crate::FrameKind = crate::FrameKind::Pipe;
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

// A built-in sequence shares history with its children. An external executor
// also receives the parent's context and can inspect its live payloads.
fn chain_access(child_scopes_only: bool) -> crate::core::Access {
    if child_scopes_only {
        crate::core::Access::History
    } else {
        crate::core::Access::Live
    }
}

impl<C: Chain> crate::step::Base for Pipe<C> {}
impl<C: Execute<S>, S: State> Process<S> for Pipe<C> {
    fn plan(&self) -> Plan<Self::Input, Self::Output, Self::Error, S> {
        let chain = self.chain.clone();
        let mut p = Plan::sequence(self.id(), move |i, c| chain.sequence_value(c, i));
        p.kind = Self::KIND;
        p.access = chain_access(C::CHILD_SCOPES_ONLY);
        p.supervised = self.supervises();
        p.invalid = self.check_ids().err().map(|e| e.0);
        p
    }
}

impl<C: Chain> Step<Pipe<C>> {
    /// Append a child. Incompatible types are rejected by the compiler.
    ///
    /// The returned chain accepts the original pipeline input and yields the appended
    /// child's output. A failed prefix skips the appended child. The caller receives
    /// `Either::Left` for prefix errors or `Either::Right` for the new child's domain
    /// error.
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
    ///
    /// The new name identifies the outer invocation and leaves child names intact. A name
    /// also used by a child fails validation before the pipeline's hooks can run.
    pub fn named(self, id: impl Into<Arc<str>>) -> Self {
        Self::new(Pipe {
            id: id.into(),
            ..self.definition
        })
    }
}

impl<D: Inspect> Step<D> {
    /// Check that the pipeline and its direct children have unambiguous IDs.
    ///
    /// # Errors
    ///
    /// Returns the first conflicting name. Repeated occurrences of the same
    /// definition are allowed. No step or plugin is executed.
    pub fn validate(&self) -> Result<(), DuplicateId> {
        self.definition.check_ids()
    }

    /// Inspect direct child names in execution order, including repetitions.
    /// A nested pipeline occupies one position.
    ///
    /// Use this list to associate positions with names. An ambiguous ID can appear here, so
    /// call `validate()` to check for conflicts.
    pub fn children(&self) -> Vec<Arc<str>> {
        self.definition
            .direct()
            .into_iter()
            .map(|(id, _)| id)
            .collect()
    }
}

/// Compose a nonempty list of steps or nested pipelines.
///
/// Pass the stages in execution order. The macro expands to `pipe(first).then(next)` calls.
/// A mismatched input fails compilation. Execution stops at the first child failure that
/// escapes its recovery hooks.
#[macro_export]
macro_rules! chain {
    ($first:expr $(, $next:expr)* $(,)?) => {
        $crate::pipe($first)$(.then($next))*
    };
}
