//! Pure decisions shared by executors and proof harnesses.

/// Admission is atomic and counts both queued and running work.
pub(crate) fn fits(used: usize, incoming: usize, bound: usize) -> bool {
    used <= bound && incoming <= bound - used
}

/// Only consider a queued job eligible when both budgets have room.
pub(crate) fn eligible(active:usize, global:usize, local:usize, limit:usize) -> bool {
    active < global && local < limit
}

/// Capture tags are None=0, Outputs=1 and All=2.
pub(crate) fn retain(tag: u8) -> (bool, bool) {
    (tag == 2, tag == 1 || tag == 2)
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

pub(crate) fn ambiguous(parent:bool,previous:bool,same:bool)->bool{
    parent || (previous && !same)
}

#[cfg(kani)]
mod proofs {
    use super::*;

    #[kani::proof]
    fn direct_child_routing() {
        let (p,seen,same) = kani::any();
        assert_eq!(!ambiguous(p,seen,same), !p && (!seen || same));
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
        let (a,g,l,q) = kani::any();
        if eligible(a,g,l,q) {
            assert!(a+1<=g);
            assert!(l+1<=q);
        }else{
            assert!(a>=g||l>=q);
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
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    #[test]
    fn admission_handles_zero_full_and_overflow() {
        assert!(fits(0, 0, 0));
        assert!(fits(2, 2, 4));
        assert!(!fits(3, 2, 4));
        assert!(!fits(4, 0, 3));
        assert!(!fits(1, usize::MAX, usize::MAX));
    }
}
