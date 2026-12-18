#![doc = include_str!("README.md")]
use crate::core::{SetupFailure, setup_failure};
use crate::{
    Async, Data, Domain, Plan, Process, State, Step, Unit,
    context::{lock, unique},
    ownership::{OwnerError, Policy, Pool, Resource, Status},
};
use futures::{
    FutureExt,
    future::{BoxFuture, Shared},
};
use std::{
    cell::RefCell,
    convert::Infallible,
    fmt,
    panic::AssertUnwindSafe,
    sync::{Arc, Mutex, OnceLock},
};

#[cfg(feature = "wasmtime")]
pub mod component;

/// A fault during compilation, instantiation, ABI conversion or execution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fault {
    /// Stable classification for resource and guest execution failures.
    pub code: &'static str,
    /// Bounded detail about this failure.
    pub message: Arc<str>,
    /// Underlying failures, in order. A failed disposal after a trap retains
    /// both the execution fault and the cleanup fault here.
    pub causes: Vec<Fault>,
}
impl Fault {
    /// Make a diagnostic at an adapter boundary.
    pub fn new(code: &'static str, message: impl AsRef<str>) -> Self {
        Self {
            code,
            message: message
                .as_ref()
                .chars()
                .take(1024)
                .collect::<String>()
                .into(),
            causes: vec![],
        }
    }
    /// Report a failed rollback during initialization. This prevents the
    /// persistent owner from ever reusing a potentially leaked resource.
    pub fn cleanup(primary: Self, release: Self) -> Self {
        let mut failure = Self::new("WASM_CLEANUP", "execution and guest cleanup both failed");
        failure.causes = vec![primary, release];
        failure
    }
}
impl fmt::Display for Fault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.code, self.message)
    }
}
impl std::error::Error for Fault {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.causes.first().map(|e| e as _)
    }
}

impl From<OwnerError> for Fault {
    fn from(error: OwnerError) -> Self {
        let code = match &error {
            OwnerError::Closed => "WASM_CLOSED",
            OwnerError::Capacity => "WASM_CAPACITY",
            OwnerError::Configuration => "WASM_CONFIG",
            OwnerError::Cleanup(_) => "WASM_CLEANUP",
        };
        Self::new(code, format!("{error:?}"))
    }
}

/// Domain failures keep a session healthy. All other failures at the guest
/// boundary retire its state before any caller recovery hook.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WasmError<E = Infallible> {
    /// The guest returned the error arm of its declared result.
    Application(E),
    /// The engine or bindings reported a failure.
    Fault(Fault),
}
impl<E: Domain> fmt::Display for WasmError<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Application(value) => write!(
                f,
                "{} {}",
                self.code(),
                crate::error::bounded(format_args!("{value:?}"))
            ),
            Self::Fault(error) => error.fmt(f),
        }
    }
}
impl<E: Domain> std::error::Error for WasmError<E> {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Fault(error) => Some(error),
            Self::Application(_) => None,
        }
    }
}

impl<E> WasmError<E> {
    /// Stable code independent of the Rust error payload.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Application(_) => "WASM_APPLICATION",
            Self::Fault(f) => f.code,
        }
    }
}
impl<E> From<Fault> for WasmError<E> {
    fn from(f: Fault) -> Self {
        Self::Fault(f)
    }
}

/// A synchronous, owned guest session. Implementations own the ABI and imports.
/// Release is called once when the session retires or its generation closes.
pub trait Session: Send + 'static {
    /// Refresh any per-step execution limits. Returning an error retires the session.
    fn begin_call(&mut self) -> Result<(), Fault> {
        Ok(())
    }
    /// Free imported resources. Normal Rust fields are dropped afterwards.
    fn dispose(self) -> Result<(), Fault>
    where
        Self: Sized;
}

/// Component or custom engine binding. Preload prepares code only. Each call
/// to instantiate must construct independently owned mutable guest state.
pub trait Bindings: State {
    /// Shareable, prepared executable code.
    type Prepared: State;
    /// Session state, exclusively borrowed by one guest call at a time.
    type Guest: Session;
    /// Load, verify and prepare the code. A failed attempt can be retried.
    fn prepare(&self) -> Result<Self::Prepared, Fault>;
    /// Create one session, cleaning up partial allocations on failure.
    /// Use Fault::cleanup when the rollback itself fails.
    fn instantiate(&self, prepared: &Self::Prepared) -> Result<Self::Guest, Fault>;
}

type Load<P> = Shared<BoxFuture<'static, Result<Arc<P>, Fault>>>;

struct Code<B: Bindings> {
    id: u64,
    binding: B,
    prepared: OnceLock<Arc<B::Prepared>>,
    pending: Mutex<Option<(u64, Load<B::Prepared>)>>,
}

impl<B: Bindings> Code<B> {
    async fn load(self: &Arc<Self>) -> Result<Arc<B::Prepared>, Fault> {
        Active::check(self.id)?;
        let (id, future) = {
            let mut pending = lock(&self.pending);
            if let Some(prepared) = self.prepared.get() {
                return Ok(prepared.clone());
            }
            pending
                .get_or_insert_with(|| {
                    let weak = Arc::downgrade(self);
                    let promise = async move {
                        let code = weak.upgrade().expect("active preload");
                        let _active = Active::mark(code.id);
                        let prepared = boundary(|| code.binding.prepare())?;
                        Ok(Arc::new(prepared))
                    }
                    .boxed()
                    .shared();
                    (unique(), promise)
                })
                .clone()
        };
        let result = future.await;
        let mut pending = lock(&self.pending);
        if pending.as_ref().is_some_and(|p| p.0 == id) {
            *pending = None;
            if let Ok(code) = &result {
                let _ = self.prepared.set(code.clone());
            }
        }
        result
    }
}

fn boundary<T>(call: impl FnOnce() -> Result<T, Fault>) -> Result<T, Fault> {
    std::panic::catch_unwind(AssertUnwindSafe(call))
        .unwrap_or_else(|_| Err(Fault::new("WASM_TRAP", "guest or adapter panicked")))
}

thread_local! {
    static ACTIVE:RefCell<Vec<u64>>=const{RefCell::new(Vec::new())};
}
struct Active(std::marker::PhantomData<std::rc::Rc<()>>);
impl Active {
    fn check(id: u64) -> Result<(), Fault> {
        if ACTIVE.with(|s| s.borrow().contains(&id)) {
            Err(Fault::new(
                "WASM_REENTRANT",
                "cannot reenter a guest or its own host callbacks",
            ))
        } else {
            Ok(())
        }
    }
    fn mark(id: u64) -> Self {
        ACTIVE.with(|s| s.borrow_mut().push(id));
        Self(std::marker::PhantomData)
    }
}
impl Drop for Active {
    fn drop(&mut self) {
        ACTIVE.with(|s| {
            s.borrow_mut().pop();
        });
    }
}

struct Mutable<G> {
    current: Option<G>,
    started: bool,
    used: usize,
    unavailable: bool,
    cleanup: Option<Fault>,
}

impl<G: Session> Mutable<G> {
    fn retire(&mut self) -> Result<(), Fault> {
        if let Some(guest) = self.current.take()
            && let Err(error) = boundary(|| guest.dispose())
        {
            self.unavailable = true;
            self.cleanup = Some(error);
        }
        self.cleanup.clone().map_or(Ok(()), Err)
    }
}

struct Generation<B: Bindings> {
    owner: u64,
    code: Arc<Code<B>>,
    limit: usize,
    state: async_lock::Mutex<Mutable<B::Guest>>,
}

impl<B: Bindings> Resource for Generation<B> {
    fn release(&self) -> Result<(), OwnerError> {
        let _active = Active::mark(self.owner);
        let mut state = self.state.try_lock().expect("all guest leases drained");
        state.retire().map_err(|e| OwnerError::Cleanup(e.message))
    }
}

impl<B: Bindings> Generation<B> {
    // Replacement starts only prepare the session. Never retry the export.
    fn ensure(&self, state: &mut Mutable<B::Guest>, code: &B::Prepared) -> Result<(), Fault> {
        if state.unavailable {
            return Err(Fault::new(
                "WASM_UNAVAILABLE",
                "this generation has retired",
            ));
        }
        while state.current.is_none() {
            if state.started {
                let Some(next) =
                    crate::core::restart(state.used, self.limit, state.cleanup.is_some())
                else {
                    state.unavailable = true;
                    return Err(Fault::new("WASM_UNAVAILABLE", "restart budget exhausted"));
                };
                state.used = next;
            }
            match boundary(|| self.code.binding.instantiate(code)) {
                Ok(guest) => {
                    state.current = Some(guest);
                    state.started = true;
                }
                Err(error) => {
                    let failure = setup_failure(
                        state.started,
                        state.used,
                        self.limit,
                        error.code == "WASM_CLEANUP",
                    );
                    let error = match failure {
                        SetupFailure::Retry => continue,
                        SetupFailure::Rollback => {
                            state.cleanup = Some(error.clone());
                            error
                        }
                        SetupFailure::Initial => error,
                        SetupFailure::Exhausted => {
                            let mut failure =
                                Fault::new("WASM_UNAVAILABLE", "replacement startup failed");
                            failure.causes.push(error);
                            failure
                        }
                    };
                    state.unavailable = true;
                    return Err(error);
                }
            }
        }
        Ok(())
    }
    async fn invoke<O, E>(
        &self,
        run: impl FnOnce(&mut B::Guest) -> Result<O, WasmError<E>>,
    ) -> Result<O, WasmError<E>> {
        Active::check(self.owner)?;
        let code = self.code.load().await?;
        let mut state = self.state.lock().await;
        let _active = Active::mark(self.owner);
        self.ensure(&mut state, &code)?;
        let guest = state.current.as_mut().expect("initialized session");
        let result = boundary(|| match run(guest) {
            Ok(value) => Ok(Ok(value)),
            Err(WasmError::Application(domain)) => Ok(Err(domain)),
            Err(WasmError::Fault(fault)) => Err(fault),
        });
        crate::core::settle_guest(result, || state.retire(), Fault::cleanup)?
            .map_err(WasmError::Application)
    }
}

/// A cheap-to-clone factory. Resources sharing a factory also share prepared code.
pub struct Module<B: Bindings> {
    code: Arc<Code<B>>,
    limit: usize,
    restarts: usize,
}

impl<B: Bindings> Clone for Module<B> {
    fn clone(&self) -> Self {
        Self {
            code: self.code.clone(),
            limit: self.limit,
            restarts: self.restarts,
        }
    }
}

/// Define a lazy module from an engine adapter.
///
/// The returned handle shares preparation across exports. Choose
/// [`Module::fresh`] for an isolated instance per call or [`Module::persistent`]
/// for a reusable instance. Constructing a module runs no guest code.
///
/// # Errors
///
/// Preparation faults surface during preload, eager preparation or the
/// first call. An export step separates guest application errors from
/// runtime faults using [`WasmError`].
pub fn wasm<B: Bindings>(bindings: B) -> Module<B> {
    Module {
        code: Arc::new(Code {
            id: unique(),
            binding: bindings,
            prepared: OnceLock::new(),
            pending: Mutex::new(None),
        }),
        limit: 1024,
        restarts: 2,
    }
}

impl<B: Bindings> Module<B> {
    /// Bound all calls still in their input, guest, recovery, output or finalizer phases.
    pub fn max_pending(mut self, limit: usize) -> Self {
        self.limit = limit;
        self
    }
    /// Set a per-generation replacement budget. Defaults to two.
    pub fn max_restarts(mut self, count: usize) -> Self {
        self.restarts = count;
        self
    }
    /// Prepare code immediately and return this descriptor without starting a guest.
    pub async fn eager(self) -> Result<Self, Fault> {
        self.preload().await?;
        Ok(self)
    }
    /// Await code preparation. Concurrent callers share the same in-flight request.
    pub async fn preload(&self) -> Result<(), Fault> {
        self.code.load().await.map(drop)
    }
    /// Bind exports to independent, invocation-owned sessions with one shared admission budget.
    pub fn fresh(&self) -> Exports<B> {
        self.build(None)
    }
    /// Bind exports to one reusable, exclusive guest session.
    pub fn persistent(&self, policy: Policy) -> Persistent<B> {
        Persistent {
            exports: self.build(Some(policy)),
        }
    }
    fn build(&self, policy: Option<Policy>) -> Exports<B> {
        let owner = unique();
        let code = self.code.clone();
        let limit = self.restarts;
        let pool = Pool::new(
            move || Generation {
                owner,
                code: code.clone(),
                limit,
                state: async_lock::Mutex::new(Mutable {
                    current: None,
                    started: false,
                    used: 0,
                    unavailable: false,
                    cleanup: None,
                }),
            },
            self.limit,
            policy,
        );
        Exports {
            owner,
            code: self.code.clone(),
            pool,
        }
    }
}

/// Bind one or more exports to ordinary async Convee steps.
pub struct Exports<B: Bindings> {
    owner: u64,
    code: Arc<Code<B>>,
    pool: Arc<Pool<Generation<B>>>,
}

type Call<B, I, O, E> =
    Arc<dyn Fn(&mut <B as Bindings>::Guest, I) -> Result<O, WasmError<E>> + Send + Sync>;

/// The callable definition of one bound component export.
pub struct Export<B: Bindings, I, O, E> {
    name: Arc<str>,
    id: u64,
    pool: Arc<Pool<Generation<B>>>,
    call: Call<B, I, O, E>,
}
impl<B: Bindings, I, O, E> Clone for Export<B, I, O, E> {
    fn clone(&self) -> Self {
        Self {
            name: self.name.clone(),
            id: self.id,
            pool: self.pool.clone(),
            call: self.call.clone(),
        }
    }
}
impl<B: Bindings, I: Data, O: Data, E: Domain> Unit for Export<B, I, O, E> {
    type Input = I;
    type Output = O;
    type BodyError = WasmError<E>;
    type Gates = Infallible;
    type Error = WasmError<E>;
    type Mode = Async;
    fn id(&self) -> Arc<str> {
        self.name.clone()
    }
    fn identity(&self) -> String {
        self.id.to_string()
    }
}

impl<B: Bindings, I: Data, O: Data, E: Domain> crate::step::Base for Export<B, I, O, E> {}
impl<B: Bindings, I: Data, O: Data, E: Domain, S: State> Process<S> for Export<B, I, O, E> {
    fn plan(&self) -> Plan<I, O, WasmError<E>, S> {
        let call = self.call.clone();
        Plan::leased(
            self.name.clone(),
            self.pool.clone(),
            move |input, _, lease| async move {
                let generation = lease.map_err(Fault::from)?;
                generation
                    .invoke(|session| {
                        session.begin_call()?;
                        call(session, input)
                    })
                    .await
            },
        )
    }
}

impl<B: Bindings> Exports<B> {
    /// Preload without allocating guest state.
    pub async fn preload(&self) -> Result<(), Fault> {
        Active::check(self.owner)?;
        self.pool.check()?;
        self.code.load().await.map(drop)
    }

    /// Bind a typed function or adapter closure. Input and result types are
    /// inferred from the function. Execution remains lazy until the step runs.
    pub fn step<I: Data, O: Data, E: Domain>(
        &self,
        name: impl Into<Arc<str>>,
        call: impl Fn(&mut B::Guest, I) -> Result<O, WasmError<E>> + State,
    ) -> Step<Export<B, I, O, E>> {
        Step::new(Export {
            name: name.into(),
            id: unique(),
            pool: self.pool.clone(),
            call: Arc::new(call),
        })
    }
}

/// An explicit owner. Leases include caller hooks and cleanup, while only
/// guest execution is serialized. Dropping this handle permanently closes it.
pub struct Persistent<B: Bindings> {
    exports: Exports<B>,
}
impl<B: Bindings> std::ops::Deref for Persistent<B> {
    type Target = Exports<B>;
    fn deref(&self) -> &Self::Target {
        &self.exports
    }
}

impl<B: Bindings> Persistent<B> {
    /// Current admission count and generation.
    pub fn status(&self) -> Status {
        self.pool.status()
    }
    /// Prepare code and initialize a session without executing a user export.
    pub async fn ready(&self) -> Result<(), Fault> {
        self.ready_with(&crate::Context::new(())).await
    }
    /// Warm using an explicit runtime for idle retirement.
    pub async fn ready_with<S: State>(&self, ctx: &crate::Context<S>) -> Result<(), Fault> {
        Active::check(self.owner)?;
        let ticket = self.pool.enter(ctx.runtime().ok())?;
        let result = ticket.resource().invoke(|_| Ok::<_, WasmError>(())).await;
        ticket.finish()?;
        result.map_err(|e| match e {
            WasmError::Fault(e) => e,
            WasmError::Application(never) => match never {},
        })
    }
    /// Drain calls and release the current session according to the reopen policy.
    pub async fn close(&self) -> Result<(), Fault> {
        Active::check(self.owner)?;
        Active::check(self.code.id)?;
        self.pool.close(false).await.map_err(Fault::from)
    }
    /// Drain and permanently reject further work, including retained steps.
    pub async fn dispose(&self) -> Result<(), Fault> {
        Active::check(self.owner)?;
        Active::check(self.code.id)?;
        self.pool.close(true).await.map_err(Fault::from)
    }
}
impl<B: Bindings> Drop for Persistent<B> {
    fn drop(&mut self) {
        self.exports.pool.dispose()
    }
}
