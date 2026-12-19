use super::*;

#[kani::proof]
fn last_lease_only_and_no_reopen_on_failed_release() {
    let (active, terminal, reopen, failed) = kani::any();
    kani::assume(active > 0);
    let next = release(active);
    assert_eq!(may_retire(Phase::Closing, next, false), active == 1);
    assert!(!may_retire(Phase::Closing, next, true));
    let phase = after_close(terminal, reopen, failed);
    assert_eq!(phase == Phase::Dormant, !terminal && reopen && !failed);
    assert!(!accepts(phase, true));
}

#[kani::proof]
fn late_idle_events_cannot_retire_renewed_work() {
    let (timer, current, active) = kani::any();
    if idle_matches(timer, current, active) {
        assert_eq!(active, 0);
        assert_eq!(timer, current);
    } else {
        assert!(timer != current || active != 0);
    }
    assert!(!idle_matches(current, current.wrapping_add(1), 0));
}

#[kani::proof]
fn repeated_faults_deplete_the_generation_budget() {
    let (used, limit, failed) = kani::any();
    if let Some(charged) = restart(used, limit, failed) {
        assert!(!failed && charged == used + 1 && charged <= limit);
        assert_eq!(limit - charged, (limit - used) - 1);
        assert_eq!(restart(charged, limit, false).is_none(), charged == limit);
    } else {
        assert!(used >= limit || failed)
    }
}

#[kani::proof]
fn declared_guest_failures_are_the_only_reusable_failures() {
    let (failed, declared, cleanup_failed, value): (bool, bool, bool, u8) = kani::any();
    let cause = (value, None);
    let outcome = if !failed {
        Ok(Ok(value))
    } else if declared {
        Ok(Err(value))
    } else {
        Err(cause)
    };
    let mut calls = 0u8;
    let result = settle_guest(
        outcome,
        || {
            calls += 1;
            if cleanup_failed {
                Err((!value, None))
            } else {
                Ok(())
            }
        },
        |original, release| (original.0, Some(release.0)),
    );
    if failed && !declared {
        assert_eq!(calls, 1);
        assert_eq!(result, Err((value, cleanup_failed.then_some(!value))));
    } else {
        assert_eq!(calls, 0);
        assert_eq!(result, outcome);
    }
}

#[kani::proof]
fn setup_retries_require_a_clean_replacement_inside_budget() {
    let (started, used, limit, rollback) = kani::any();
    let reason = setup_failure(started, used, limit, rollback);
    assert_eq!(reason == SetupFailure::Rollback, rollback);
    assert_eq!(reason == SetupFailure::Initial, !started && !rollback);
    assert_eq!(
        reason == SetupFailure::Exhausted,
        started && !rollback && used >= limit
    );
    assert_eq!(
        reason == SetupFailure::Retry,
        started && restart(used, limit, rollback).is_some()
    );
    if reason == SetupFailure::Retry {
        let next = restart(used, limit, false).unwrap();
        assert!(next <= limit && next > used);
        if next == limit {
            assert_eq!(
                setup_failure(true, next, limit, false),
                SetupFailure::Exhausted
            );
        }
    }
}

#[kani::proof]
#[kani::unwind(34)]
fn source_policy_checks_size_before_integrity_and_preparation() {
    let (size, bound, expected, actual): (usize, usize, Option<[u8; 32]>, [u8; 32]) = kani::any();
    let mut checked = false;
    let result = validate_source(size, bound, expected, || {
        checked = true;
        actual
    });
    assert_eq!(checked, size <= bound && expected.is_some());
    assert_eq!(result == Err(SourceRejection::TooLarge), size > bound);
    if size <= bound {
        let mismatch = expected.is_some() && expected != Some(actual);
        assert_eq!(result.is_ok(), !mismatch);
        assert_eq!(result == Err(SourceRejection::Integrity), mismatch);
    }
}
