#![doc = include_str!("README.md")]

mod store;
use crate::{Frame, Phase, Step, Unit};
use std::{
    any::Any,
    collections::BTreeMap,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};
pub use store::Store;

static SERIAL: AtomicU64 = AtomicU64::new(1);
pub(crate) fn unique() -> u64 {
    SERIAL.fetch_add(1, Ordering::Relaxed)
}

pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// What to keep after each lifecycle completes.
#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub enum Capture {
    /// Only retain metadata.
    None,
    /// Retain outputs for typed lookups.
    #[default]
    Outputs,
    /// Also retain effective inputs and error diagnostics.
    All,
}

type Value = Arc<dyn Any + Send + Sync>;

/// Latest snapshot for one step or plugin. Clones share retained data.
#[derive(Clone)]
pub struct Snapshot {
    /// Scope that created this snapshot.
    pub frame: Frame,
    /// Last failure seen, even when subsequently recovered.
    pub error: Option<String>,
    recovery_failed: bool,
    input: Option<Value>,
    output: Option<Value>,
}

impl Snapshot {
    fn retain(&mut self, policy: Capture, failure: Option<String>) {
        let (input, output) = crate::core::retain(policy as u8);
        self.error = crate::core::projected_error(self.error.take(), failure, input);
        if !input {
            self.input = None;
        }
        if !output {
            self.output = None
        }
    }

    /// Return the captured input when present and of type T.
    pub fn input<T: 'static>(&self) -> Option<&T> {
        self.input.as_ref()?.downcast_ref()
    }

    /// Return the captured output when present and of type T.
    pub fn output<T: 'static>(&self) -> Option<&T> {
        self.output.as_ref()?.downcast_ref()
    }
}

#[derive(Default)]
struct History {
    steps: BTreeMap<Arc<str>, Snapshot>,
    plugins: BTreeMap<Arc<str>, Snapshot>,
    last: Option<Snapshot>,
    step_stores: BTreeMap<Arc<str>, Store>,
    plugin_stores: BTreeMap<Arc<str>, Store>,
}

struct Root<S> {
    state: S,
    run: u64,
    root: u64,
    capture: Capture,
    history: Mutex<History>,
}

/// Context shared by the stages of one invocation tree.
///
/// State can expose capabilities through traits. Use atomics or short, explicit
/// locks for application mutations shared by overlapping invocations.
pub struct Context<S = ()> {
    root: Arc<Root<S>>,
    pub(crate) frame: Frame,
    live: Arc<Mutex<Snapshot>>,
    active: Arc<AtomicBool>,
    scoped: Store,
    pub(crate) cancel: crate::runtime::Cancellation,
    pub(crate) supervised: bool,
    pub(crate) timeout: Option<std::time::Duration>,
    runtime: Option<Arc<dyn crate::runtime::Runtime>>,
}

/// A context constructed by the caller. Child steps receive scoped views.
pub type RunContext<S = ()> = Context<S>;

impl<S> Clone for Context<S> {
    fn clone(&self) -> Self {
        Self {
            root: self.root.clone(),
            frame: self.frame.clone(),
            live: self.live.clone(),
            active: self.active.clone(),
            scoped: self.scoped.clone(),
            cancel: self.cancel.clone(),
            supervised: self.supervised,
            timeout: self.timeout,
            runtime: self.runtime.clone(),
        }
    }
}

impl<S> Context<S> {
    /// Start a fresh run with typed output capture.
    pub fn new(state: S) -> Self {
        Self::with_capture(state, Capture::Outputs)
    }

    /// Start a fresh run with a selected retention policy.
    pub fn with_capture(state: S, capture: Capture) -> Self {
        let id = unique();
        let frame = Frame {
            run_id: id,
            invocation_id: id,
            step: "root".into(),
            phase: Phase::Run,
            plugin: None,
        };
        Self {
            root: Arc::new(Root {
                state,
                capture,
                run: id,
                root: id,
                history: Mutex::default(),
            }),
            active: Arc::new(AtomicBool::new(false)),
            scoped: Store::default(),
            live: Arc::new(Mutex::new(Snapshot {
                frame: frame.clone(),
                recovery_failed: false,
                input: None,
                output: None,
                error: None,
            })),
            frame,
            cancel: Default::default(),
            supervised: false,
            timeout: None,
            runtime: None,
        }
    }

    /// Create an isolated child run. State, history and capture are independent.
    /// Only the root ID, adapter and parent cancellation are linked.
    pub fn fork<T>(&self, state: T, capture: Capture) -> Context<T> {
        let mut child = Context::with_capture(state, capture);
        Arc::get_mut(&mut child.root).expect("new child").root = self.root_run_id();
        child.cancel = self.cancel.child();
        child.runtime = self.runtime.clone();
        child
    }

    /// Application state shared by all children of this run.
    pub fn state(&self) -> &S {
        &self.root.state
    }

    /// Identifier shared by ordinary nested steps.
    pub fn run_id(&self) -> u64 {
        self.root.run
    }

    /// Identity of the originating run.
    pub fn root_run_id(&self) -> u64 {
        self.root.root
    }

    /// How completed snapshots retain data.
    pub fn capture(&self) -> Capture {
        self.root.capture
    }

    /// Per-step state, shared across invocations of this ID in this run.
    pub fn step_state(&self, id: impl Into<Arc<str>>) -> Store {
        let id = id.into();
        lock(&self.root.history)
            .step_stores
            .entry(id)
            .or_default()
            .clone()
    }

    /// Per-plugin state, shared across steps with this registration ID.
    pub fn plugin_state(&self, id: impl Into<Arc<str>>) -> Store {
        let id = id.into();
        lock(&self.root.history)
            .plugin_stores
            .entry(id)
            .or_default()
            .clone()
    }

    /// State for the current plugin or, in a body, the current step.
    pub fn local(&self) -> Store {
        match &self.frame.plugin {
            Some(id) => self.plugin_state(id.clone()),
            None => self.step_state(self.frame.step.clone()),
        }
    }

    /// One private store for this invocation's input, body, recovery, output and
    /// cleanup. Concurrent calls never share it. It is cleared on scope exit.
    pub fn invocation(&self) -> &Store {
        &self.scoped
    }

    /// Live frame of an executing body or hook. Returns None for a root view
    /// or after this callback or invocation has completed.
    pub fn try_current(&self) -> Option<Snapshot> {
        self.active.load(Ordering::Acquire).then(|| self.current())
    }

    /// Current metadata. Outside execution, data obeys the run capture policy.
    pub fn current(&self) -> Snapshot {
        let mut snap = lock(&self.live).clone();
        snap.frame = self.frame.clone();
        if !self.active.load(Ordering::Acquire) {
            snap.retain(self.capture(), None);
        }
        snap
    }

    /// Most recently completed step across the shared run.
    pub fn previous(&self) -> Option<Snapshot> {
        lock(&self.root.history).last.clone()
    }

    /// Latest completed invocation of a named step.
    pub fn get(&self, id: &str) -> Option<Snapshot> {
        lock(&self.root.history).steps.get(id).cloned()
    }

    /// Latest snapshot for each step, sorted by identity.
    pub fn all(&self) -> Vec<Snapshot> {
        lock(&self.root.history).steps.values().cloned().collect()
    }

    /// Latest finished hook of a specific plugin.
    pub fn plugin(&self, id: &str) -> Option<Snapshot> {
        lock(&self.root.history).plugins.get(id).cloned()
    }

    /// Latest snapshot for each plugin, sorted by identity.
    pub fn plugins(&self) -> Vec<Snapshot> {
        lock(&self.root.history).plugins.values().cloned().collect()
    }

    /// Select a retained output by typed definition.
    pub fn output_of<D: Unit>(&self, step: &Step<D>) -> Option<Arc<D::Output>> {
        self.get(&step.id())?.output?.downcast().ok()
    }

    /// Bind an explicit executor. This takes precedence over runtime detection.
    pub fn with_runtime(mut self, runtime: impl crate::runtime::Runtime) -> Self {
        self.runtime = Some(Arc::new(runtime));
        self
    }

    /// Adopt an existing shared runtime adapter.
    pub fn with_shared_runtime(mut self, runtime: Arc<dyn crate::runtime::Runtime>) -> Self {
        self.runtime = Some(runtime);
        self
    }

    /// Resolve the explicit adapter or an active Tokio handle with the Tokio feature.
    pub fn runtime(
        &self,
    ) -> Result<Arc<dyn crate::runtime::Runtime>, crate::runtime::RuntimeError> {
        self.runtime
            .clone()
            .or_else(crate::runtime::current)
            .ok_or(crate::runtime::RuntimeError::Missing)
    }

    /// Use a caller-owned cancellation token for this view of the run.
    pub fn with_cancellation(mut self, token: crate::runtime::Cancellation) -> Self {
        self.cancel = token;
        self
    }

    /// Override the timeout of the next batch invoked in this context.
    pub fn with_timeout(mut self, duration: std::time::Duration) -> Self {
        self.timeout = Some(duration);
        self
    }

    /// Signal shared by this invocation and its children.
    pub fn cancellation(&self) -> &crate::runtime::Cancellation {
        &self.cancel
    }

    /// Check for a cooperative cancellation request.
    pub fn check_cancelled(&self) -> Result<(), crate::runtime::Cancelled> {
        self.cancel.check()
    }

    /// Attach the current step and plugin location to a hook failure.
    pub fn failure<E: crate::Domain>(&self, error: E) -> crate::Diagnostic {
        let code = if self.frame.phase == Phase::Finally {
            "PLG_FINALLY"
        } else {
            "PLG_HOOK"
        };
        crate::Diagnostic::new(code, error, self.frame.clone())
    }

    pub(crate) fn enter(&self, id: Arc<str>) -> Self {
        let frame = Frame {
            run_id: self.run_id(),
            invocation_id: unique(),
            step: id,
            phase: Phase::Run,
            plugin: None,
        };
        Self {
            active: Arc::new(AtomicBool::new(true)),
            scoped: Store::default(),
            live: Arc::new(Mutex::new(Snapshot {
                recovery_failed: false,
                input: None,
                output: None,
                error: None,
                frame: frame.clone(),
            })),
            frame,
            ..self.clone()
        }
    }

    pub(crate) fn hook(&self, id: &Arc<str>, phase: Phase) -> Self {
        let mut ctx = self.clone();
        ctx.active = Arc::new(AtomicBool::new(true));
        ctx.frame.phase = phase;
        ctx.frame.plugin = Some(id.clone());
        ctx
    }

    pub(crate) fn current_input<T: Send + Sync + 'static>(&self) -> Arc<T> {
        lock(&self.live)
            .input
            .clone()
            .and_then(|v| v.downcast().ok())
            .expect("recorded input")
    }

    pub(crate) fn recovery_failed(&self) -> bool {
        lock(&self.live).recovery_failed
    }
    pub(crate) fn fail_recovery(&self) {
        lock(&self.live).recovery_failed = true;
    }

    pub(crate) fn input(&self, v: Value) {
        let old = lock(&self.live).input.replace(v);
        drop(old);
    }
    pub(crate) fn output(&self, v: Value) {
        let old = lock(&self.live).output.replace(v);
        drop(old);
    }
    pub(crate) fn record_error(&self, e: String) {
        lock(&self.live).error = Some(e);
    }

    pub(crate) fn scope(&self) -> Scope<'_, S> {
        Scope(self)
    }

    pub(crate) fn finish(&self, failure: Option<String>) {
        let mut snap = self.current();
        // A failed hook owns its diagnostic. Sibling cleanup hooks must
        // still see the outcome that triggered the cleanup phase.
        snap.retain(self.capture(), failure);
        let mut h = lock(&self.root.history);
        let (old, last) = if let Some(id) = &self.frame.plugin {
            (h.plugins.insert(id.clone(), snap), None)
        } else {
            let last = h.last.replace(snap.clone());
            (h.steps.insert(self.frame.step.clone(), snap), last)
        };
        drop(h);
        drop((old, last));
    }
}

/// Even when an unsupervised future is abandoned, a leaked context clone
/// cannot keep its invocation's live values available against capture policy.
pub(crate) struct Scope<'a, S>(&'a Context<S>);
impl<S> Drop for Scope<'_, S> {
    fn drop(&mut self) {
        let ctx = self.0;
        ctx.active.store(false, Ordering::Release);
        if ctx.frame.plugin.is_none() {
            let old = std::mem::replace(
                &mut *lock(&ctx.live),
                Snapshot {
                    frame: ctx.frame.clone(),
                    input: None,
                    output: None,
                    error: None,
                    recovery_failed: false,
                },
            );
            ctx.scoped.clear();
            drop(old);
        }
    }
}
