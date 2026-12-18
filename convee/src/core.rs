//! Pure decisions shared by executors and proof harnesses.

/// Admission is atomic and counts both queued and running work.
pub(crate) fn fits(used: usize, incoming: usize, bound: usize) -> bool {
    used <= bound && incoming <= bound - used
}

#[cfg(kani)]
mod proofs {
    use super::*;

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
