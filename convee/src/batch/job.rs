//! Typed inert descriptors. Every occurrence acquires its own ticket.
use super::{BatchError, Failure, GroupSpec, Rejection, Settled, scheduler::Ticket};
use crate::step::Payload;
use crate::{Cancellation, Context, ConveeError, Data, Diagnostic, Domain, Outcome, State};
use futures::{
    FutureExt,
    future::{BoxFuture, join_all},
};
use std::{collections::VecDeque, marker::PhantomData, sync::Arc};

#[doc(hidden)]
pub trait Target: State {
    type Input: Data;
    type Output: Data;
    type Error: Domain;
    type Seed: Data + Default;
}

pub(crate) trait Launch<S: State>: Target {
    fn launch(
        &self,
        ctx: Context<S>,
        input: Payload<Self::Input>,
        seed: Self::Seed,
        capture: crate::Capture,
    ) -> BoxFuture<'static, Outcome<Self::Output, Self::Error>>;
}

/// A split-local builder. Its type determines the input, output and error of every job.
///
/// A handle creates inert descriptions for its group. A descriptor retained from an earlier
/// invocation cannot be submitted by a later split.
pub struct Handle<T: Target> {
    pub(super) group: usize,
    pub(super) split: u64,
    pub(super) signal: Cancellation,
    pub(super) marker: PhantomData<fn() -> T>,
}

impl<T: Target> Handle<T> {
    /// Describe one execution. This neither starts work nor reserves capacity.
    ///
    /// The descriptor owns the input. Each occurrence in the returned tree becomes one
    /// scheduled job after admission. A stale descriptor rejects the whole batch.
    pub fn job(&self, input: T::Input) -> Job<T> {
        self.describe(Payload::Owned(input))
    }

    /// Schedule a reader or editor of an existing shared input.
    ///
    /// Each descriptor keeps one handle to the same allocation. Readers can borrow
    /// it directly. Editors detach on write and by-value bodies obtain an owned
    /// value. Every occurrence still has independent admission, hooks and cleanup.
    pub fn job_shared(&self, input: &Arc<T::Input>) -> Job<T> {
        self.describe(Payload::Shared(input.clone()))
    }

    fn describe(&self, input: Payload<T::Input>) -> Job<T> {
        Job {
            group: self.group,
            split: self.split,
            input,
            seed: Default::default(),
            capture: crate::Capture::None,
            marker: PhantomData,
        }
    }

    /// Describe a batch of inputs for this group in iteration order.
    ///
    /// This eagerly collects a finite iterator by calling [`Self::job`] for each input.
    /// Empty iterators produce no jobs. Bound large sources before calling this
    /// method. The pending limit applies at admission, after building the split
    /// and before starting any work.
    pub fn jobs(&self, inputs: impl IntoIterator<Item = T::Input>) -> Vec<Job<T>> {
        inputs.into_iter().map(|input| self.job(input)).collect()
    }

    /// The invocation signal. Pass a clone to operations supporting cancellation.
    ///
    /// The token observes the invocation's parent and deadline. Cancelling this token
    /// requests cancellation for the entire batch, including sibling groups.
    pub fn signal(&self) -> Cancellation {
        self.signal.clone()
    }
}

/// One occurrence in a job tree. Cloning it schedules another invocation when included.
///
/// The input and group determine the leaf's result type. A job is valid only in its
/// originating split. Native jobs can also specify a context seed.
pub struct Job<T: Target> {
    group: usize,
    split: u64,
    input: Payload<T::Input>,
    pub(crate) seed: T::Seed,
    pub(crate) capture: crate::Capture,
    marker: PhantomData<fn() -> T>,
}

impl<T: Target> Clone for Job<T> {
    fn clone(&self) -> Self {
        Self {
            group: self.group,
            split: self.split,
            input: self.input.clone(),
            seed: self.seed.clone(),
            capture: self.capture,
            marker: PhantomData,
        }
    }
}

// A flat batch needs only an index until a failure has to escape into a report.
pub(super) enum JobPath {
    Index(usize),
    Nested(Vec<usize>),
}

impl From<&[usize]> for JobPath {
    fn from(path: &[usize]) -> Self {
        match path {
            [index] => Self::Index(*index),
            _ => Self::Nested(path.to_vec()),
        }
    }
}

impl JobPath {
    fn take(&mut self) -> Vec<usize> {
        match self {
            Self::Index(i) => vec![*i],
            Self::Nested(path) => std::mem::take(path),
        }
    }
}

pub(super) struct Leaf {
    pub path: JobPath,
    pub group: usize,
}

#[doc(hidden)]
pub struct Validation {
    pub(super) split: u64,
    pub(super) engine: super::Engine,
    pub(super) leaves: Vec<Leaf>,
    pub(super) path: Vec<usize>,
    pub(super) limit: usize,
}

#[doc(hidden)]
pub struct Dispatch<S> {
    pub(super) ctx: Context<S>,
    pub(super) groups: Arc<[GroupSpec]>,
    pub(super) tickets: VecDeque<Ticket>,
}

/// The structural relationship between a split, successful values and collected outcomes.
///
/// Each leaf maps to an output or a typed settled outcome. Tuple positions and collection
/// boundaries are retained regardless of completion order.
pub trait Shape: Send + 'static {
    /// The shape presented to join in all mode.
    type Values: Send + 'static;
    /// The shape presented to join in collect mode.
    type Collected: Send + 'static;
    #[doc(hidden)]
    fn validate(&self, v: &mut Validation) -> Result<(), BatchError>;
    #[doc(hidden)]
    fn values(r: Self::Collected, failures: &mut Vec<Failure>) -> Option<Self::Values>;
}

#[doc(hidden)]
pub trait Run<S: State>: Shape {
    fn dispatch(self, state: &mut Dispatch<S>) -> BoxFuture<'static, Self::Collected>;
}

impl<T: Target> Shape for Job<T> {
    type Values = T::Output;
    type Collected = Settled<T::Output, T::Error>;

    fn validate(&self, v: &mut Validation) -> Result<(), BatchError> {
        use crate::core::{Admission, occurrence};
        match occurrence(v.split, self.split, v.leaves.len(), v.limit) {
            Admission::Stale => {
                return Err(BatchError::new(
                    v.engine.code("CNC_CONFIG", "WRK_CONFIG"),
                    "job belongs to a different split",
                ));
            }
            Admission::Full => return Err(BatchError::capacity(v.engine)),
            Admission::Accepted => {}
        }
        v.leaves.push(Leaf {
            group: self.group,
            path: JobPath::from(v.path.as_slice()),
        });
        Ok(())
    }
    fn values(r: Self::Collected, failures: &mut Vec<Failure>) -> Option<Self::Values> {
        r.map_err(|e| failures.push(e.into())).ok()
    }
}

impl<T: Launch<S>, S: State> Run<S> for Job<T> {
    fn dispatch(self, state: &mut Dispatch<S>) -> BoxFuture<'static, Self::Collected> {
        let mut ticket = state.tickets.pop_front().expect("validated occurrence");
        let groups = state.groups.clone();
        let ctx = state.ctx.clone();
        async move {
            let group = &groups[self.group];
            let target = group
                .target
                .downcast_ref::<T>()
                .expect("split-local handle");
            let result = if ticket.acquire(ctx.cancellation()).await {
                let run = async {
                    target
                        .launch(ctx.clone(), self.input, self.seed, self.capture)
                        .await
                };
                crate::step::execution::guarded(&ctx, run)
                    .await
                    .unwrap_or_else(|e| Err(ConveeError::fault(e)))
            } else {
                Err(ConveeError::fault(Diagnostic::new(
                    "RT_CANCELLED",
                    crate::Cancelled,
                    ctx.frame,
                )))
            };
            result.map_err(|error| {
                Arc::new(Rejection {
                    group: group.name.clone(),
                    path: ticket.leaf.path.take(),
                    error,
                })
            })
        }
        .boxed()
    }
}

impl<T: Shape> Shape for Vec<T> {
    type Values = Vec<T::Values>;
    type Collected = Vec<T::Collected>;
    fn validate(&self, v: &mut Validation) -> Result<(), BatchError> {
        for (index, child) in self.iter().enumerate() {
            v.path.push(index);
            child.validate(v)?;
            v.path.pop();
        }
        Ok(())
    }
    fn values(r: Self::Collected, failures: &mut Vec<Failure>) -> Option<Self::Values> {
        crate::core::collect_all(r, |x| T::values(x, failures))
    }
}
impl<S: State, T: Run<S>> Run<S> for Vec<T> {
    fn dispatch(self, state: &mut Dispatch<S>) -> BoxFuture<'static, Self::Collected> {
        join_all(self.into_iter().map(|item| item.dispatch(state))).boxed()
    }
}

impl<T: Shape, const N: usize> Shape for [T; N] {
    type Values = [T::Values; N];
    type Collected = [T::Collected; N];
    fn validate(&self, v: &mut Validation) -> Result<(), BatchError> {
        for (index, child) in self.iter().enumerate() {
            v.path.push(index);
            child.validate(v)?;
            v.path.pop();
        }
        Ok(())
    }
    fn values(r: Self::Collected, failures: &mut Vec<Failure>) -> Option<Self::Values> {
        <Vec<T>>::values(Vec::from(r), failures).and_then(|v| v.try_into().ok())
    }
}

impl<S: State, T: Run<S>, const N: usize> Run<S> for [T; N] {
    fn dispatch(self, state: &mut Dispatch<S>) -> BoxFuture<'static, Self::Collected> {
        let items = join_all(self.into_iter().map(|item| item.dispatch(state)));
        async move { items.await.try_into().ok().expect("fixed job count") }.boxed()
    }
}

macro_rules! tuples {
    ($(($ty:ident, $name:ident, $index:tt)),+) => {
        impl<$($ty: Shape),+> Shape for ($($ty,)+) {
            type Values = ($($ty::Values,)+);
            type Collected = ($($ty::Collected,)+);

            fn validate(&self, v: &mut Validation) -> Result<(), BatchError> {
                $(
                    v.path.push($index);
                    self.$index.validate(v)?;
                    v.path.pop();
                )+
                Ok(())
            }

            fn values(r: Self::Collected, failures: &mut Vec<Failure>) -> Option<Self::Values> {
                // Visit every position before short-circuiting on the first missing value.
                $(let $name = $ty::values(r.$index, failures);)+
                Some(($($name?,)+))
            }
        }

        impl<S: State, $($ty: Run<S>),+> Run<S> for ($($ty,)+) {
            fn dispatch(self, state: &mut Dispatch<S>) -> BoxFuture<'static, Self::Collected> {
                $(let $name = self.$index.dispatch(state);)+
                async move { futures::join!($($name),+) }.boxed()
            }
        }
    };
}
super::arities!(tuples);
