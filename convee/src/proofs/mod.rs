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
#[kani::unwind(6)]
fn first_conflict_wins_and_repeated_definitions_are_valid() {
    let names: [(u8, u8); 4] = kani::any();
    let parent = kani::any();
    let mut visits = 0;
    let actual = check_children(&parent, names, |name, key| {
        assert_eq!((*name, *key), names[visits]);
        let mut prior = None;
        for other in &names[..visits] {
            if other.0 == *name {
                prior = Some(other.1);
            }
        }
        visits += 1;
        prior
    });
    for i in 0..names.len() {
        let (name, key) = names[i];
        let mut conflict = parent == name;
        for j in 0..i {
            conflict |= names[j].0 == name && names[j].1 != key;
        }
        if conflict {
            assert_eq!(actual, Err(name));
            assert_eq!(visits, i + 1);
            return;
        }
    }
    assert_eq!(actual, Ok(()));
    assert_eq!(visits, names.len());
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
fn compact_calls_never_skip_registration_or_ownership() {
    let (i, o, f, invalid, enter, release) = kani::any();
    let has_work = i > 0 || o > 0 || f > 0 || invalid || enter || release;
    assert_ne!(direct_call(i, o, f, invalid, enter, release), has_work);
}

#[kani::proof]
fn sharing_is_decided_by_visibility_and_consumption() {
    let (record, borrowed) = kani::any();
    let mode = exposure(record, borrowed);
    assert_eq!(mode == Exposure::Skip, !record);
    assert_eq!(mode == Exposure::Share, record && borrowed);
    assert_eq!(mode == Exposure::Copy, record && !borrowed);
}

#[kani::proof]
fn only_unobservable_payloads_can_skip_a_snapshot() {
    let (tag, fresh, inputs, outputs, finalizers) = kani::any();
    let access = match kani::any::<u8>() {
        0 => Access::None,
        1 => Access::History,
        _ => Access::Live,
    };
    let (input, output, history) = snapshot_needs(tag, access, fresh, inputs, outputs, finalizers);
    if access == Access::Live || (inputs, outputs, finalizers) != (0, 0, 0) {
        assert!(input && output && history);
    } else if fresh && access == Access::None {
        assert!(!input && !output && !history);
    } else {
        assert!(history);
        assert_eq!(input, tag == 2);
        assert_eq!(output, (1..=2).contains(&tag));
    }
}

#[kani::proof]
fn hook_history_respects_capture_and_isolates_sibling_failures() {
    let (tag, current, hook, sibling): (u8, Option<u8>, Option<u8>, Option<u8>) = kani::any();
    let keep = retain(tag).0;
    let saved = projected_error(current, hook, keep);
    let another = projected_error(current, sibling, keep);
    if tag == 2 {
        assert_eq!(saved, if hook.is_some() { hook } else { current });
        assert_eq!(another, if sibling.is_some() { sibling } else { current });
    } else {
        assert_eq!(saved, None);
        assert_eq!(another, None);
    }
    assert_eq!(
        projected_error(current, None, keep),
        current.filter(|_| keep)
    );
}

#[kani::proof]
fn typed_recovery_preserves_cleanup_and_translation() {
    let (result, dirty): (Result<u8, u16>, bool) = kani::any();
    let outcome = typed_recovery(result, dirty);
    assert_eq!(outcome.is_ok(), result.is_ok() && !dirty);
    assert_eq!(outcome.err().flatten(), result.err());
    if !dirty {
        assert_eq!(outcome.ok(), result.ok());
    }
    if dirty && result.is_ok() {
        assert_eq!(outcome, Err(None));
    }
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
mod parity;
mod scheduling;
