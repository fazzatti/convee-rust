#![doc = include_str!("README.md")]

mod store;
use crate::{Frame, FrameKind, Phase, Step, Unit};
use std::{
    any::Any,
    collections::BTreeMap,
    sync::{
        Arc, Mutex, MutexGuard, OnceLock,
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
///
/// `Outputs` is the default. Select `All` to retain effective inputs and diagnostics, or
/// `None` to keep only frame metadata. A live callback still sees its current values.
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
///
/// A snapshot may represent a step, a hook or a completed recovery. Check the configured
/// capture policy before relying on an input, output or diagnostic.
#[derive(Clone)]
pub struct Snapshot {
    /// Scope that created this snapshot.
    pub frame: Frame,
    /// Last failure seen, even when subsequently recovered.
    pub error: Option<String>,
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
    ///
    /// The reference borrows this snapshot. A different type or an input excluded by the
    /// capture policy returns `None`.
    pub fn input<T: 'static>(&self) -> Option<&T> {
        self.input.as_ref()?.downcast_ref()
    }

    /// Return the captured output when present and of type T.
    ///
    /// The reference borrows this snapshot. Returns `None` for a type mismatch, a missing
    /// output or a value removed by the capture policy.
    pub fn output<T: 'static>(&self) -> Option<&T> {
        self.output.as_ref()?.downcast_ref()
    }
}

// A step and its hooks share the live values, but each view owns its frame and lease.
// Most calls never ask for an invocation store.
#[derive(Default)]
struct Invocation {
    active: AtomicBool,
    values: Mutex<Live>,
    scoped: OnceLock<Store>,
}

#[derive(Default)]
struct Live {
    error: Option<String>,
    recovery_failed: bool,
    input: Option<Value>,
    output: Option<Value>,
}

#[derive(Default)]
struct History {
    steps: BTreeMap<Arc<str>, Snapshot>,
    plugins: BTreeMap<Arc<str>, Snapshot>,
    last: Option<Arc<str>>,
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
    live: Arc<Invocation>,
    hook_active: Option<Arc<AtomicBool>>,
    pub(crate) cancel: crate::runtime::Cancellation,
    pub(crate) supervised: bool,
    pub(crate) timeout: Option<std::time::Duration>,
    runtime: Option<Arc<dyn crate::runtime::Runtime>>,
}

/// A context constructed by the caller. Child steps receive scoped views.
///
/// `RunContext<S>` is the same type as `Context<S>`. Cloning it shares the root state,
/// history and cancellation signal.
pub type RunContext<S = ()> = Context<S>;

impl<S> Clone for Context<S> {
    fn clone(&self) -> Self {
        Self {
            root: self.root.clone(),
            frame: self.frame.clone(),
            live: self.live.clone(),
            hook_active: self.hook_active.clone(),
            cancel: self.cancel.clone(),
            supervised: self.supervised,
            timeout: self.timeout,
            runtime: self.runtime.clone(),
        }
    }
}

impl<S> Context<S> {
    /// Start a fresh run with typed output capture.
    ///
    /// The returned context owns `state`, an independent run ID and empty history. Reusing
    /// the same context shares state and completed entries across calls.
    pub fn new(state: S) -> Self {
        Self::with_capture(state, Capture::Outputs)
    }

    /// Start a fresh run with a selected retention policy.
    ///
    /// The policy controls which completed values remain available. Live body and hook
    /// frames can still inspect their effective values while executing.
    pub fn with_capture(state: S, capture: Capture) -> Self {
        let id = unique();
        Self::create(state, capture, id, id, Default::default())
    }

    fn create(
        state: S,
        capture: Capture,
        id: u64,
        origin: u64,
        cancel: crate::runtime::Cancellation,
    ) -> Self {
        let frame = Frame {
            root_run_id: origin,
            run_id: id,
            kind: FrameKind::Root,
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
                root: origin,
                history: Mutex::default(),
            }),
            hook_active: None,
            live: Arc::default(),
            frame,
            cancel,
            supervised: false,
            timeout: None,
            runtime: None,
        }
    }

    /// Create an isolated child run. State, history and capture are independent.
    /// Only the root ID, adapter and parent cancellation are linked.
    ///
    /// Pass the child's state and retention policy. The returned run has a distinct ID.
    /// Cancelling it leaves the parent and sibling runs alone.
    pub fn fork<T>(&self, state: T, capture: Capture) -> Context<T> {
        let mut child = Context::create(
            state,
            capture,
            unique(),
            self.root_run_id(),
            self.cancel.child(),
        );
        child.runtime = self.runtime.clone();
        child
    }

    /// Application state shared by all children of this run.
    ///
    /// Returns a shared reference to the state supplied at construction. A mutable resource
    /// must provide its own synchronization when calls overlap.
    pub fn state(&self) -> &S {
        &self.root.state
    }

    /// Identifier shared by ordinary nested steps.
    ///
    /// This value identifies the run that owns the history. Use the frame's `invocation_id`
    /// to distinguish repeated calls to the same definition.
    pub fn run_id(&self) -> u64 {
        self.root.run
    }

    /// Identity of the originating run.
    ///
    /// Forked runs keep this ID even when they create isolated histories. A newly created
    /// root starts with matching run and root IDs.
    pub fn root_run_id(&self) -> u64 {
        self.root.root
    }

    /// How completed snapshots retain data.
    ///
    /// Returns the policy for this run. Fork a new context to retain a different set of
    /// values without changing existing history.
    pub fn capture(&self) -> Capture {
        self.root.capture
    }

    /// Per-step state, shared across invocations of this ID in this run.
    ///
    /// The first lookup creates an empty store. Later lookups for the same name share its
    /// entries. Different steps with the same ID access the same store.
    pub fn step_state(&self, id: impl Into<Arc<str>>) -> Store {
        let id = id.into();
        lock(&self.root.history)
            .step_stores
            .entry(id)
            .or_default()
            .clone()
    }

    /// Per-plugin state, shared across steps with this registration ID.
    ///
    /// Returns the shared store and creates it if absent. Use `invocation()` when a lease
    /// or temporary value belongs to just one call.
    pub fn plugin_state(&self, id: impl Into<Arc<str>>) -> Store {
        let id = id.into();
        lock(&self.root.history)
            .plugin_stores
            .entry(id)
            .or_default()
            .clone()
    }

    /// State for the current plugin or, in a body, the current step.
    ///
    /// The returned handle shares its entries across invocations under the same ID. Use it
    /// for per-definition state such as counters.
    pub fn local(&self) -> Store {
        match &self.frame.plugin {
            Some(id) => self.plugin_state(id.clone()),
            None => self.step_state(self.frame.step.clone()),
        }
    }

    /// One private store for this invocation's input, body, recovery, output and
    /// cleanup. Concurrent calls never share it. It is cleared on scope exit.
    ///
    /// The returned store is shared by all hooks around one body. Read temporary resources
    /// during finalization before the scope is cleared.
    pub fn invocation(&self) -> &Store {
        self.live.scoped.get_or_init(Store::default)
    }

    fn active(&self) -> &AtomicBool {
        self.hook_active.as_deref().unwrap_or(&self.live.active)
    }

    /// Live frame of an executing body or hook. Returns None for a root view
    /// or after this callback or invocation has completed.
    ///
    /// Use the snapshot for observation while the callback runs. A retained context returns
    /// `None` after its scope ends, including on an abandoned future.
    pub fn try_current(&self) -> Option<Snapshot> {
        self.active()
            .load(Ordering::Acquire)
            .then(|| self.current())
    }

    /// Current metadata. Outside execution, data obeys the run capture policy.
    ///
    /// Returns a snapshot for this view. Use `get()` for a completed step's history, since
    /// live payloads are cleared when the invocation ends.
    pub fn current(&self) -> Snapshot {
        self.snapshot(self.frame.clone())
    }

    fn snapshot(&self, frame: Frame) -> Snapshot {
        let live = lock(&self.live.values);
        let mut snap = Snapshot {
            frame,
            input: live.input.clone(),
            output: live.output.clone(),
            error: live.error.clone(),
        };
        drop(live);
        if !self.active().load(Ordering::Acquire) {
            snap.retain(self.capture(), None);
        }
        snap
    }

    /// Most recently completed step across the shared run.
    ///
    /// Returns `None` before any step completes. A concurrent sibling or nested step can
    /// finish most recently, independently of pipeline order.
    pub fn previous(&self) -> Option<Snapshot> {
        let history = lock(&self.root.history);
        history.steps.get(history.last.as_ref()?).cloned()
    }

    /// Latest completed invocation of a named step.
    ///
    /// Pass the exact step ID. Returns `None` before its first completion. A later
    /// completion with that ID replaces the retained entry.
    pub fn get(&self, id: &str) -> Option<Snapshot> {
        lock(&self.root.history).steps.get(id).cloned()
    }

    /// Latest snapshot for each step, sorted by identity.
    ///
    /// The returned vector is empty before the first completion. For completion order use
    /// `previous()` to inspect the most recent entry.
    pub fn all(&self) -> Vec<Snapshot> {
        lock(&self.root.history).steps.values().cloned().collect()
    }

    /// Latest finished hook of a specific plugin.
    ///
    /// Returns `None` when no hook with this ID has completed. A later phase of the same
    /// registration can replace an earlier snapshot.
    pub fn plugin(&self, id: &str) -> Option<Snapshot> {
        lock(&self.root.history).plugins.get(id).cloned()
    }

    /// Latest snapshot for each plugin, sorted by identity.
    ///
    /// The returned vector follows ID order. Use a hook's own frame to inspect live data
    /// from an invocation that is still in progress.
    pub fn plugins(&self) -> Vec<Snapshot> {
        lock(&self.root.history).plugins.values().cloned().collect()
    }

    /// Select a retained output by typed definition.
    ///
    /// Returns an `Arc` to the latest output under the step's ID. A missing entry, a
    /// different output type or a value excluded by capture returns `None`.
    pub fn output_of<D: Unit>(&self, step: &Step<D>) -> Option<Arc<D::Output>> {
        let id = step.id();
        let output = lock(&self.root.history).steps.get(&id)?.output.clone()?;
        output.downcast().ok()
    }

    /// Bind an explicit executor. This takes precedence over runtime detection.
    ///
    /// Returns a context view that uses the supplied executor and timers. State and history
    /// remain shared with earlier clones.
    pub fn with_runtime(mut self, runtime: impl crate::runtime::Runtime) -> Self {
        self.runtime = Some(Arc::new(runtime));
        self
    }

    /// Adopt an existing shared runtime adapter.
    ///
    /// Use this to supply an `Arc<dyn Runtime>` already owned by the application. The
    /// returned view retains a handle to the adapter.
    pub fn with_shared_runtime(mut self, runtime: Arc<dyn crate::runtime::Runtime>) -> Self {
        self.runtime = Some(runtime);
        self
    }

    /// Resolve the explicit adapter or an active Tokio handle with the Tokio feature.
    ///
    /// Returns a shared executor handle. With multiple adapters enabled, explicitly
    /// supplied services win.
    ///
    /// # Errors
    ///
    /// Returns `RuntimeError::Missing` when there is no explicit adapter and Tokio
    /// detection cannot supply one.
    pub fn runtime(
        &self,
    ) -> Result<Arc<dyn crate::runtime::Runtime>, crate::runtime::RuntimeError> {
        self.runtime
            .clone()
            .or_else(crate::runtime::current)
            .ok_or(crate::runtime::RuntimeError::Missing)
    }

    /// Use a caller-owned cancellation token for this view of the run.
    ///
    /// The returned context observes this token and its ancestors. Sending a request is
    /// cooperative. Long-running callbacks must check or await it.
    pub fn with_cancellation(mut self, token: crate::runtime::Cancellation) -> Self {
        self.cancel = token;
        self
    }

    /// Override the timeout of the next batch invoked in this context.
    ///
    /// The duration replaces the configured batch deadline for calls made with this view.
    /// Zero fails validation. An active deadline needs a runtime timer.
    pub fn with_timeout(mut self, duration: std::time::Duration) -> Self {
        self.timeout = Some(duration);
        self
    }

    /// Signal shared by this invocation and its children.
    ///
    /// Returns a borrowed token. Clone it to pass cancellation to a future that outlives
    /// this reference.
    pub fn cancellation(&self) -> &crate::runtime::Cancellation {
        &self.cancel
    }

    /// Check for a cooperative cancellation request.
    ///
    /// Returns `Ok(())` while the signal and its ancestors are live.
    ///
    /// # Errors
    ///
    /// Returns `Cancelled` after a local or inherited cancellation request. An ordinary
    /// step decides whether to recover or propagate it.
    pub fn check_cancelled(&self) -> Result<(), crate::runtime::Cancelled> {
        self.cancel.check()
    }

    /// Attach the current step and plugin location to a hook failure.
    ///
    /// The diagnostic retains the original typed value and a bounded description.
    /// Finalizers receive `PLG_FINALLY`. Other phases receive `PLG_HOOK`.
    pub fn failure<E: crate::Domain>(&self, error: E) -> crate::Diagnostic {
        let code = if self.frame.phase == Phase::Finally {
            "PLG_FINALLY"
        } else {
            "PLG_HOOK"
        };
        crate::Diagnostic::new(code, error, self.frame.clone())
    }

    pub(crate) fn enter(self, id: Arc<str>, kind: FrameKind) -> Self {
        let frame = Frame {
            root_run_id: self.root.root,
            run_id: self.run_id(),
            kind,
            invocation_id: unique(),
            step: id,
            phase: Phase::Run,
            plugin: None,
        };
        Self {
            hook_active: None,
            live: Arc::new(Invocation {
                active: AtomicBool::new(true),
                ..Default::default()
            }),
            frame,
            ..self
        }
    }

    pub(crate) fn hook(&self, id: &Arc<str>, phase: Phase) -> Self {
        self.hook_context(self.hook_frame(id, phase))
    }

    // Context-free hooks need attribution and history, but no escapable lease.
    pub(crate) fn hook_frame(&self, id: &Arc<str>, phase: Phase) -> Frame {
        let mut frame = self.frame.clone();
        frame.kind = FrameKind::Plugin;
        frame.phase = phase;
        frame.plugin = Some(id.clone());
        frame
    }

    pub(crate) fn hook_context(&self, frame: Frame) -> Self {
        Self {
            frame,
            hook_active: Some(Arc::new(AtomicBool::new(true))),
            ..self.clone()
        }
    }

    pub(crate) fn current_input<T: Send + Sync + 'static>(&self) -> Arc<T> {
        lock(&self.live.values)
            .input
            .clone()
            .and_then(|v| v.downcast().ok())
            .expect("recorded input")
    }

    pub(crate) fn recovery_failed(&self) -> bool {
        lock(&self.live.values).recovery_failed
    }
    pub(crate) fn fail_recovery(&self) {
        lock(&self.live.values).recovery_failed = true;
    }

    pub(crate) fn input(&self, v: Value) {
        let old = lock(&self.live.values).input.replace(v);
        drop(old);
    }
    pub(crate) fn output(&self, v: Value) {
        let old = lock(&self.live.values).output.replace(v);
        drop(old);
    }
    pub(crate) fn record_error(&self, e: String) {
        lock(&self.live.values).error = Some(e);
    }

    pub(crate) fn scope(&self) -> Scope<'_, S> {
        Scope(self)
    }

    pub(crate) fn finish(&self, failure: Option<String>) {
        self.finish_frame(self.frame.clone(), failure);
    }

    pub(crate) fn finish_frame(&self, frame: Frame, failure: Option<String>) {
        let mut snap = self.snapshot(frame);
        // A failed hook owns its diagnostic. Sibling cleanup hooks must
        // still see the outcome that triggered the cleanup phase.
        snap.retain(self.capture(), failure);
        let mut h = lock(&self.root.history);
        let (old, last) = if let Some(id) = &snap.frame.plugin {
            (h.plugins.insert(id.clone(), snap), None)
        } else {
            let last = h.last.replace(snap.frame.step.clone());
            (h.steps.insert(snap.frame.step.clone(), snap), last)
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
        ctx.active().store(false, Ordering::Release);
        if ctx.frame.plugin.is_none() {
            let old = std::mem::take(&mut *lock(&ctx.live.values));
            if let Some(scoped) = ctx.live.scoped.get() {
                scoped.clear();
            }
            drop(old);
        }
    }
}
