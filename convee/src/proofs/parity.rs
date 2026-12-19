//! Production checks corresponding to admission, leaf projection, host phases,
//! bounded diagnostics and failure classification in the reference SDK.
use super::*;

#[kani::proof]
fn admission_returns_the_exact_occupancy_or_nothing() {
    let (used, requested, bound): (usize, usize, usize) = kani::any();
    let next = admitted(used, requested, bound);
    let sum = used as u128 + requested as u128;
    if sum <= bound as u128 {
        assert_eq!(next, Some(sum as usize));
        if requested == 1 {
            assert_eq!(release(next.unwrap()), used);
        }
    } else {
        assert_eq!(next, None);
    }
}

#[kani::proof]
fn pending_limit_charges_queue_and_running_exactly_once() {
    let (queue, running, request, bound): (usize, usize, usize, usize) = kani::any();
    let total = queue as u128 + running as u128 + request as u128;
    assert_eq!(room(queue, running, request, bound), total <= bound as u128);
    if queue > 0 && running < usize::MAX {
        assert_eq!(
            room(queue - 1, running + 1, request, bound),
            room(queue, running, request, bound)
        );
    }
}

#[kani::proof]
fn a_selected_group_can_claim_and_release_one_slot() {
    let (active, global, group, limit) = kani::any();
    if eligible(active, global, group, limit) {
        let occupied = claim(group);
        assert_eq!(occupied, group + 1);
        assert!(occupied <= limit);
        assert_eq!(release(occupied), group);
    }
}

#[kani::proof]
#[kani::unwind(6)]
fn all_mode_visits_every_occurrence_even_after_a_rejection() {
    let values: [Option<u8>; 4] = kani::any();
    let mut visited = 0;
    let mut rejected = 0;
    let result = collect_all(values.to_vec(), |item| {
        assert_eq!(item, values[visited]);
        visited += 1;
        if item.is_none() {
            rejected += 1;
        }
        item
    });
    assert_eq!(visited, 4);
    assert_eq!(result.is_some(), rejected == 0);
    if let Some(items) = result {
        assert_eq!(items.len(), 4);
        for i in 0..4 {
            assert_eq!(Some(items[i]), values[i]);
        }
    }
    assert_eq!(collect_all(Vec::<u8>::new(), Some), Some(Vec::new()));
}

#[kani::proof]
fn workers_cannot_reuse_unready_or_stopped_slots() {
    let (stopped, attached, initialized) = kani::any();
    let action = slot_action(stopped, attached, initialized);
    assert_eq!(action == SlotAction::Reject, stopped);
    assert_eq!(action == SlotAction::Reuse, !stopped && attached);
    assert_eq!(
        action == SlotAction::Replace,
        !stopped && !attached && initialized
    );
    assert_eq!(
        action == SlotAction::Create,
        !stopped && !attached && !initialized
    );
}

#[kani::proof]
fn retirement_requires_both_handshakes_to_drain() {
    let (abandoned_reply, startup) = kani::any();
    let can_release = !must_drain(abandoned_reply, startup);
    assert_eq!(can_release, !abandoned_reply && !startup);
}

#[kani::proof]
#[kani::unwind(16)]
fn diagnostic_codes_distinguish_cleanup_runtime_and_domain() {
    let (dirty, fault): (bool, bool) = kani::any();
    let code = report_code(fault.then_some("RT_PANIC"), dirty);
    assert_eq!(code == "RT_000", dirty);
    assert_eq!(code == "RT_PANIC", !dirty && fault);
    assert_eq!(code == "DOMAIN", !dirty && !fault);
}

#[kani::proof]
fn formatting_budget_never_underflows_and_stops_exactly_at_zero() {
    let remaining = kani::any();
    let result = next_character(remaining);
    assert_eq!(result.is_err(), remaining == 0);
    if let Ok(after) = result {
        assert_eq!(after + 1, remaining);
    }
}

#[kani::proof]
fn an_unconfirmed_constructor_must_be_disconnected() {
    let (launched, expired, lost_clock) = kani::any();
    let orphaned = abandon_start(launched, expired, lost_clock);
    assert_eq!(!orphaned, !launched || (!expired && !lost_clock));
    let (used, limit, previously_ready) = kani::any();
    if orphaned {
        assert!(!may_restart(used, limit, previously_ready, orphaned));
        assert_eq!(after_close(false, true, orphaned), Phase::Closed);
    }
}

#[kani::proof]
fn catalog_guards_require_all_three_identity_fields() {
    let (actual, expected): ((u16, u16, u16), (u16, u16, u16)) = kani::any();
    let equal = same_catalog(actual, expected);
    assert_eq!(equal, actual == expected);
    assert_eq!(equal, same_catalog(expected, actual));
    assert!(same_catalog(actual, actual));
}

#[kani::proof]
fn asset_hex_accepts_exactly_two_lowercase_digits() {
    let high: u8 = kani::any();
    let low: u8 = kani::any();
    let valid = |c: u8| c.is_ascii_digit() || (b'a'..=b'f').contains(&c);
    let actual = hex_pair(high, low);
    assert_eq!(actual.is_some(), valid(high) && valid(low));
    if let Some(value) = actual {
        let encode = |n: u8| if n < 10 { b'0' + n } else { b'a' + (n - 10) };
        assert_eq!(encode(value / 16), high);
        assert_eq!(encode(value % 16), low);
    }
}
