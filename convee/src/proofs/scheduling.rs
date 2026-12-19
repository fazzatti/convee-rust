use super::*;

#[kani::proof]
fn only_fresh_occurrences_fit_in_the_plan() {
    let (owner, other, index, limit) = kani::any();
    match occurrence(owner, other, index, limit) {
        Admission::Stale => assert_ne!(owner, other),
        Admission::Full => {
            assert_eq!(owner, other);
            assert!(index >= limit)
        }
        Admission::Accepted => {
            assert_eq!(owner, other);
            assert!(index + 1 <= limit);
            assert_eq!(release(index + 1), index);
        }
    }
}

#[kani::proof]
#[kani::unwind(6)]
fn dispatch_is_fifo_among_eligible_jobs() {
    let eligible: [bool; 5] = kani::any();
    let index = select(eligible, |b| b);
    for pos in 0..5 {
        if eligible[pos] {
            assert!(index.is_some_and(|n| n <= pos))
        }
    }
    if let Some(i) = index {
        assert!(i < 5);
        assert!(eligible[i]);
    }
}

#[kani::proof]
fn moving_from_queue_to_running_and_settling_conserves_occupancy() {
    let (queued, running, local, pending, global, limit): (
        usize,
        usize,
        usize,
        usize,
        usize,
        usize,
    ) = kani::any();
    kani::assume(queued > 0 && local <= running && fits(running, queued, pending));
    if eligible(running, global, local, limit) {
        let next_running = running + 1;
        let next_local = local + 1;
        let next_queued = release(queued);
        assert_eq!(next_running + next_queued, queued + running);
        assert!(next_local <= next_running && next_local <= limit);
        assert!(next_running <= global && next_running + next_queued <= pending);
        assert_eq!(release(next_local), local);
        assert_eq!(release(next_running), running);
        assert_eq!(release(next_running) + next_queued + 1, running + queued);
    }
}

#[kani::proof]
fn cancellation_never_frees_running_capacity_twice() {
    let (queued, running, pending): (usize, usize, usize) = kani::any();
    kani::assume(queued > 0 && fits(queued, running, pending));
    let remaining = release(queued);
    assert!(remaining + running < pending);
    assert_eq!(running + remaining + 1, running + queued);
    assert!(fits(remaining + running, 1, pending));
}

#[kani::proof]
fn batch_resolution_preserves_callback_errors_and_stop_precedence() {
    let (callback, failed, stopped, value): (bool, bool, bool, u8) = kani::any();
    let outcome = if !failed {
        Ok(value)
    } else if callback {
        Err(BatchFailure::Callback(1u8))
    } else {
        Err(BatchFailure::Execution(2))
    };
    let result = resolve_batch(outcome, stopped.then_some(3));
    assert_eq!(
        result,
        if failed && callback {
            Err(1)
        } else if stopped {
            Err(3)
        } else if failed {
            Err(2)
        } else {
            Ok(value)
        }
    );
}

#[kani::proof]
fn shared_context_is_not_a_drain_guarantee() {
    let (linked, parent, requested): (bool, bool, bool) = kani::any();
    let inherited = inherits_drain(linked, parent);
    let created = needs_task(requested, inherited);
    assert_eq!(inherited, linked && parent);
    assert_eq!(created, requested && (!linked || !parent));
    assert!(!(created && inherited));
    assert!(!requested || inherited || created);
    assert!(inherits_drain(true, true));
    assert!(!inherits_drain(false, parent));
}

#[kani::proof]
fn nested_supervision_reuses_an_existing_task() {
    let (parent, first, second): (bool, bool, bool) = kani::any();
    let created = needs_task(first || second, parent);
    assert_eq!(created, !parent && (first || second));
    assert!(!needs_task(first, parent || created));
    assert!(!needs_task(second, parent || created));
}

#[kani::proof]
fn warmup_and_calls_require_a_complete_valid_configuration() {
    let (total, pending, group, timeout): (usize, usize, usize, Option<u128>) = kani::any();
    let allowed = valid_limits(total, pending, group != 0, timeout);
    let positive = total.min(pending).min(group) > 0;
    assert_eq!(allowed, positive && timeout.unwrap_or(1) > 0);
    assert_eq!(valid_limits(total, pending, group != 0, None), positive);
}
