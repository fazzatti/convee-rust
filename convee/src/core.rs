//! Pure decisions shared by executors and proof harnesses.
use std::future::Future;

/// Finite owner state machine. A dormant generation reopens on its next admission.
///
/// `Open` and `Dormant` can accept work while the owner is live. `Closing` rejects new
/// calls until cleanup finishes. `Closed` is terminal even when automatic reopening was
/// requested.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// Accepting new invocations.
    Open,
    /// Waiting for admitted lifecycles to finish.
    Closing,
    /// The previous generation is retired and reuse is enabled.
    Dormant,
    /// Permanently retired.
    Closed,
}

pub(crate) fn after_close(terminal: bool, reopen: bool, failed: bool) -> Phase {
    if terminal || !reopen || failed {
        Phase::Closed
    } else {
        Phase::Dormant
    }
}

pub(crate) fn accepts(phase: Phase, terminal: bool) -> bool {
    !terminal && matches!(phase, Phase::Open | Phase::Dormant)
}

pub(crate) fn may_retire(phase: Phase, active: usize, releasing: bool) -> bool {
    phase == Phase::Closing && active == 0 && !releasing
}

#[cfg(any(kani, feature = "parallel", feature = "wasm"))]
pub(crate) fn may_restart(
    used: usize,
    limit: usize,
    initialized: bool,
    failed_cleanup: bool,
) -> bool {
    initialized && !failed_cleanup && used < limit
}

/// No warmup or dispatch is valid with an empty execution budget, a
/// disabled group or a zero deadline. A missing deadline is unbounded.
pub(crate) fn valid_limits(
    total: usize,
    pending: usize,
    groups_ready: bool,
    deadline: Option<u128>,
) -> bool {
    total != 0 && pending != 0 && groups_ready && deadline != Some(0)
}

/// Admission is atomic and counts both queued and running work.
pub(crate) fn fits(used: usize, incoming: usize, bound: usize) -> bool {
    used <= bound && incoming <= bound - used
}

/// Return the exact post-admission count, or reject before acquiring a lease.
pub(crate) fn admitted(used: usize, incoming: usize, bound: usize) -> Option<usize> {
    fits(used, incoming, bound).then(|| used + incoming)
}

/// Queued and running tickets share one pending limit. Prove the intermediate
/// sum fits before adding it, even if either individual count is adversarial.
pub(crate) fn room(queued: usize, running: usize, requested: usize, bound: usize) -> bool {
    fits(queued, running, bound) && fits(queued + running, requested, bound)
}

/// Only consider a queued job eligible when both budgets have room.
pub(crate) fn eligible(active: usize, global: usize, local: usize, limit: usize) -> bool {
    active < global && local < limit
}

/// Account for the selected group after both admission checks succeeded.
pub(crate) fn claim(local: usize) -> usize {
    local.checked_add(1).expect("group capacity validated")
}

/// Capture tags are None=0, Outputs=1 and All=2.
pub(crate) fn retain(tag: u8) -> (bool, bool) {
    (tag == 2, tag == 1 || tag == 2)
}

/// The strongest view a body can expose, before input, output and cleanup hooks.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Access {
    /// A callback may inspect or retain its invocation context.
    Live,
    /// A child may retain the shared history, but cannot see the parent's live values.
    History,
    /// The function has no access to the invocation context.
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Exposure {
    Skip,
    Share,
    Copy,
}

/// Snapshot strategy for an owned value. Existing handles always reuse their allocation.
pub(crate) fn exposure(record: bool, borrows: bool) -> Exposure {
    if !record {
        Exposure::Skip
    } else if borrows {
        Exposure::Share
    } else {
        Exposure::Copy
    }
}

/// The compact driver is equivalent only when there are no callbacks to skip,
/// no pending validation failure, and no resource to acquire or release.
pub(crate) fn direct_call(
    inputs: usize,
    outputs: usize,
    finalizers: usize,
    invalid: bool,
    enter: bool,
    release: bool,
) -> bool {
    (inputs, outputs, finalizers) == (0, 0, 0) && !invalid && !enter && !release
}

/// A context-aware body or any hook may inspect live values independently
/// of the history projection. Only unobserved values can skip those clones.
pub(crate) fn snapshot_needs(
    tag: u8,
    access: Access,
    fresh: bool,
    inputs: usize,
    outputs: usize,
    finalizers: usize,
) -> (bool, bool, bool) {
    let observed = access == Access::Live || inputs != 0 || outputs != 0 || finalizers != 0;
    let history = observed || !fresh || access != Access::None;
    let (input, output) = retain(tag);
    (
        observed || input && history,
        observed || output && history,
        history,
    )
}

/// A hook may own a different diagnostic than the invocation that contains
/// it. Retention applies equally to either source, including on recovery.
pub(crate) fn projected_error<T>(
    current: Option<T>,
    hook: Option<T>,
    keep_error: bool,
) -> Option<T> {
    if keep_error { hook.or(current) } else { None }
}

/// Domain-only recovery cannot acknowledge a child cleanup failure.
/// Err(None) retains a cleanup-only outcome after a successful replacement.
pub(crate) fn typed_recovery<O, E>(
    result: Result<O, E>,
    has_cleanup: bool,
) -> Result<O, Option<E>> {
    match result {
        Ok(value) if !has_cleanup => Ok(value),
        Ok(_) => Err(None),
        Err(next) => Err(Some(next)),
    }
}

/// Strict recovery boundary. A hook can replace the domain error, but
/// an actual hook failure is terminal for this unit.
pub(crate) fn recoverable(failed: bool, hook_failed: bool) -> bool {
    failed && !hook_failed
}

/// Exactly one return path after cleanup.
pub(crate) fn cleanup_overrides(failures: usize) -> bool {
    failures != 0
}

pub(crate) fn ambiguous(parent: bool, previous: bool, same: bool) -> bool {
    parent || (previous && !same)
}

/// Validate direct children in order and return the first ambiguous name.
/// The caller provides storage for a single name-to-identity mapping.
pub(crate) fn check_children<N: Eq, K: Eq>(
    parent: &N,
    children: impl IntoIterator<Item = (N, K)>,
    mut remember: impl FnMut(&N, &K) -> Option<K>,
) -> Result<(), N> {
    for (name, key) in children {
        let previous = remember(&name, &key);
        if ambiguous(
            parent == &name,
            previous.is_some(),
            previous.as_ref() == Some(&key),
        ) {
            return Err(name);
        }
    }
    Ok(())
}

/// Execute input transformations, then the wrapped body with its recovery
/// lane, then output transformations. A failure short-circuits only this
/// sequence. Finalization is outside it on the driver's unconditional path.
pub(crate) async fn run_gates<I, O, E, Input, Body, Output>(
    input: Input,
    body: impl FnOnce(I) -> Body,
    output: impl FnOnce(O) -> Output,
) -> Result<O, E>
where
    Input: Future<Output = Result<I, E>>,
    Body: Future<Output = Result<O, E>>,
    Output: Future<Output = Result<O, E>>,
{
    let effective = input.await?;
    let result = body(effective).await?;
    output(result).await
}

/// A pipeline edge. Pass the value directly and stop at the first failure.
pub(crate) async fn advance<I, O, E, Before, After>(
    previous: Before,
    next: impl FnOnce(I) -> After,
) -> Result<O, E>
where
    Before: Future<Output = Result<I, E>>,
    After: Future<Output = Result<O, E>>,
{
    next(previous.await?).await
}

/// Visit every finalizer once. Its outcome may add a failure and can never
/// terminate the walk or skip a later registration.
pub(crate) async fn finalize<T, E, F>(
    hooks: impl IntoIterator<Item = T>,
    mut call: impl FnMut(T) -> F,
    mut failure: impl FnMut(E),
) where
    F: Future<Output = Result<(), E>>,
{
    for hook in hooks {
        if let Err(e) = call(hook).await {
            failure(e)
        }
    }
}

/// No execution can count as a success when any cleanup operation failed.
pub(crate) fn completed<O, E, F>(
    result: Result<O, E>,
    failures: Vec<F>,
    attach: impl FnOnce(Option<E>, Vec<F>) -> E,
) -> Result<O, E> {
    if cleanup_overrides(failures.len()) {
        Err(attach(result.err(), failures))
    } else {
        result
    }
}

pub(crate) fn keep(accepted: bool, removed: bool) -> bool {
    accepted && !removed
}

/// Do not stop at the first absent value. Each visited leaf can contribute
/// a failure diagnostic, even after success is no longer possible.
pub(crate) fn collect_all<T, O>(
    items: Vec<T>,
    mut project: impl FnMut(T) -> Option<O>,
) -> Option<Vec<O>> {
    let total = items.len();
    let mut values = Vec::with_capacity(total);
    for item in items {
        if let Some(value) = project(item) {
            values.push(value);
        }
    }
    (values.len() == total).then_some(values)
}

/// Select the earliest eligible occurrence, including when earlier groups
/// are saturated. Queue mutation and notification are separate operations.
pub(crate) fn select<T>(
    items: impl IntoIterator<Item = T>,
    eligible: impl FnMut(T) -> bool,
) -> Option<usize> {
    items.into_iter().position(eligible)
}

#[derive(PartialEq, Eq, Debug)]
pub(crate) enum Admission {
    Stale,
    Full,
    Accepted,
}
pub(crate) fn occurrence(owner: u64, split: u64, position: usize, limit: usize) -> Admission {
    if owner != split {
        Admission::Stale
    } else if fits(position, 1, limit) {
        Admission::Accepted
    } else {
        Admission::Full
    }
}

/// A leaving call or ticket always corresponds to one successful admission.
pub(crate) fn release(count: usize) -> usize {
    count.checked_sub(1).expect("unbalanced admission")
}

pub(crate) fn idle_matches(expected: u64, current: u64, active: usize) -> bool {
    expected == current && active == 0
}

#[cfg(any(kani, feature = "parallel", feature = "wasm"))]
pub(crate) fn restart(used: usize, limit: usize, cleanup_failed: bool) -> Option<usize> {
    may_restart(used, limit, true, cleanup_failed).then(|| used + 1)
}

#[cfg(any(kani, feature = "wasm"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SetupFailure {
    Rollback,
    Initial,
    Exhausted,
    Retry,
}

#[cfg(any(kani, feature = "wasmtime"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SourceRejection {
    TooLarge,
    Integrity,
}

/// Decode exactly two canonical lowercase ASCII digits into one asset byte.
#[cfg(any(kani, feature = "wasmtime"))]
pub(crate) fn hex_pair(high: u8, low: u8) -> Option<u8> {
    fn digit(c: u8) -> Option<u8> {
        match c {
            b'0'..=b'9' => Some(c - b'0'),
            b'a'..=b'f' => Some(c - b'a' + 10),
            _ => None,
        }
    }
    Some((digit(high)? << 4) | digit(low)?)
}

/// Reject oversized input before optional integrity verification. Only
/// validated source bytes may cross the compiler boundary.
#[cfg(any(kani, feature = "wasmtime"))]
pub(crate) fn validate_source(
    size: usize,
    bound: usize,
    expected: Option<[u8; 32]>,
    digest: impl FnOnce() -> [u8; 32],
) -> Result<(), SourceRejection> {
    if size > bound {
        return Err(SourceRejection::TooLarge);
    }
    if let Some(value) = expected
        && value != digest()
    {
        return Err(SourceRejection::Integrity);
    }
    Ok(())
}

/// Initialization failures may only retry a replacement. Failed rollback
/// poisons the entire generation at any point in its life.
#[cfg(any(kani, feature = "wasm"))]
pub(crate) fn setup_failure(
    started: bool,
    used: usize,
    limit: usize,
    rollback_failed: bool,
) -> SetupFailure {
    if rollback_failed {
        SetupFailure::Rollback
    } else if !started {
        SetupFailure::Initial
    } else if used >= limit {
        SetupFailure::Exhausted
    } else {
        SetupFailure::Retry
    }
}

#[cfg(any(kani, feature = "wasm"))]
pub(crate) fn settle_guest<T, A, F>(
    result: Result<Result<T, A>, F>,
    retire: impl FnOnce() -> Result<(), F>,
    combine: impl FnOnce(F, F) -> F,
) -> Result<Result<T, A>, F> {
    match result {
        Ok(value) => Ok(value),
        Err(fault) => match retire() {
            Ok(()) => Err(fault),
            Err(release) => Err(combine(fault, release)),
        },
    }
}

/// Only a structurally owned child can inherit its parent's drain guarantee.
/// Sharing run history or cancellation does not confer that guarantee.
pub(crate) fn inherits_drain(linked: bool, parent_drains: bool) -> bool {
    linked && parent_drains
}

/// Only the first supervising boundary needs to own an executor task.
pub(crate) fn needs_task(requested: bool, already_supervised: bool) -> bool {
    requested && !already_supervised
}

/// An explicit split or join failure has precedence over a cancellation
/// that races its callback. Task results yield to the stop request.
pub(crate) enum BatchFailure<E> {
    Callback(E),
    Execution(E),
}
impl<E> From<E> for BatchFailure<E> {
    fn from(value: E) -> Self {
        Self::Execution(value)
    }
}

pub(crate) fn resolve_batch<T, E>(
    result: Result<T, BatchFailure<E>>,
    stopped: Option<E>,
) -> Result<T, E> {
    match (result, stopped) {
        (Err(BatchFailure::Callback(error)), _) => Err(error),
        (_, Some(reason)) => Err(reason),
        (Err(BatchFailure::Execution(error)), None) => Err(error),
        (Ok(value), None) => Ok(value),
    }
}

/// Keep ownership of the running future while cancellation is delivered.
/// Returning the error only after the work settles protects task cleanup.
pub(crate) async fn stop_and_drain<T, E>(
    cancel: impl FnOnce(),
    work: impl Future<Output = Result<T, BatchFailure<E>>>,
    reason: E,
) -> Result<T, E> {
    cancel();
    resolve_batch(work.await, Some(reason))
}

/// An occurrence may override its message, but the identity is exact.
pub(crate) fn same_catalog<T: Eq>(actual: (T, T, T), expected: (T, T, T)) -> bool {
    actual.0 == expected.0 && actual.1 == expected.1 && actual.2 == expected.2
}

/// Project the code without consuming or classifying arbitrary payloads.
pub(crate) fn report_code(runtime: Option<&'static str>, dirty: bool) -> &'static str {
    if dirty {
        "RT_000"
    } else {
        runtime.unwrap_or("DOMAIN")
    }
}

/// Charge one Unicode scalar, never one byte or one formatting call.
pub(crate) fn next_character(remaining: usize) -> Result<usize, std::fmt::Error> {
    remaining.checked_sub(1).ok_or(std::fmt::Error)
}

/// Size of a bounded report and the count of records it omitted.
pub(crate) fn diagnostic_width(total: usize) -> (usize, usize) {
    (total.min(100), total.saturating_sub(100))
}

/// A stopped pool takes precedence over a cached handle. Startup handshakes
/// and outstanding orphan replies must drain before consulting this decision.
#[cfg(any(kani, feature = "parallel"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SlotAction {
    Reject,
    Reuse,
    Create,
    Replace,
}

#[cfg(any(kani, feature = "parallel"))]
pub(crate) fn slot_action(stopped: bool, attached: bool, started: bool) -> SlotAction {
    match (stopped, attached, started) {
        (true, _, _) => SlotAction::Reject,
        (_, true, _) => SlotAction::Reuse,
        (_, _, true) => SlotAction::Replace,
        _ => SlotAction::Create,
    }
}

#[cfg(any(kani, feature = "parallel"))]
pub(crate) fn must_drain(orphan: bool, startup: bool) -> bool {
    orphan || startup
}

/// A deadline cannot confirm the constructor was dropped. If the clock
/// failed before launch or a reply arrived normally, no thread is lost.
#[cfg(any(kani, feature = "parallel"))]
pub(crate) fn abandon_start(launched: bool, expired: bool, clock_failed: bool) -> bool {
    launched && (expired || clock_failed)
}

#[cfg(kani)]
#[path = "proofs/mod.rs"]
mod proofs;

#[cfg(test)]
#[path = "core/unit_tests.rs"]
mod unit_tests;
