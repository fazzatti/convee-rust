use super::*;

#[kani::proof]
fn ownership_and_recovery_safety() {
    let (reopen, terminal, failed, active, taken, used, limit, initialized) = kani::any();
    let phase = after_close(terminal, reopen, failed);
    assert_eq!(accepts(phase, terminal), reopen && !terminal && !failed);
    assert!(!accepts(Phase::Closing, terminal));
    assert_eq!(accepts(Phase::Open, terminal), !terminal);
    assert!(!may_retire(Phase::Open, active, taken));
    assert_eq!(
        may_retire(Phase::Closing, active, taken),
        active == 0 && !taken
    );
    if may_restart(used, limit, initialized, failed) {
        assert!(used + 1 <= limit);
        assert!(initialized && !failed);
    } else {
        assert!(!initialized || failed || limit <= used);
    }
}

#[kani::proof]
fn direct_child_routing() {
    let (p, seen, same) = kani::any();
    assert_eq!(!ambiguous(p, seen, same), !p && (!seen || same));
}

#[kani::proof]
fn history_respects_policy() {
    let tag: u8 = kani::any();
    let (input, output) = retain(tag);
    assert!(!input || output);
    assert_eq!(input, tag == 2);
    assert_eq!(output, (1..=2).contains(&tag));
}

#[kani::proof]
fn recovery_and_completion() {
    let failed = kani::any();
    let hook = kani::any();
    let cleanup = kani::any();
    let replay = recoverable(failed, hook);
    assert_eq!(replay, failed && !hook);
    assert_eq!(cleanup_overrides(cleanup), cleanup > 0);
}

#[kani::proof]
fn dispatch_preserves_both_limits() {
    let (a, g, l, q) = kani::any();
    if eligible(a, g, l, q) {
        assert!(a + 1 <= g);
        assert!(l + 1 <= q);
    } else {
        assert!(a >= g || l >= q);
    }
}

#[kani::proof]
fn admission_matches_unbounded_sum() {
    let (used, count, bound): (usize, usize, usize) = kani::any();
    assert_eq!(
        fits(used, count, bound),
        (used as u128 + count as u128) <= bound as u128
    );
}

mod lifecycle;
mod ownership;
mod scheduling;
