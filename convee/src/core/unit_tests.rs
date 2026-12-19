use super::*;

#[test]
fn admission_handles_zero_full_and_overflow() {
    assert!(!eligible(2, 2, 0, 1));
    assert!(!eligible(0, 2, 1, 1));
    assert!(eligible(1, 2, 0, 1));
    assert!(fits(0, 0, 0));
    assert!(fits(2, 2, 4));
    assert!(!fits(3, 2, 4));
    assert!(!fits(4, 0, 3));
    assert!(!fits(1, usize::MAX, usize::MAX));
}

#[test]
fn admission_and_join_include_empty_overflow_and_partial_failure() {
    assert_eq!(admitted(3, 2, 5), Some(5));
    assert_eq!(admitted(3, 3, 5), None);
    assert!(room(1, 2, 2, 5));
    assert!(!room(1, 2, 3, 5));
    assert!(!room(usize::MAX, 1, 0, usize::MAX));
    assert_eq!(claim(usize::MAX - 1), usize::MAX);
    assert_eq!(collect_all(Vec::<u8>::new(), Some), Some(vec![]));
    let mut calls = vec![];
    let result = collect_all(vec![None, Some(2), None], |item| {
        calls.push(item);
        item
    });
    assert_eq!(result, None);
    assert_eq!(calls, [None, Some(2), None]);
}

#[cfg(feature = "parallel")]
#[test]
fn host_reuse_requires_a_live_attached_thread_and_drained_startup() {
    for stopped in [true, false] {
        for attached in [true, false] {
            for initialized in [true, false] {
                let action = slot_action(stopped, attached, initialized);
                assert_eq!(action == SlotAction::Reject, stopped);
                assert_eq!(action == SlotAction::Reuse, !stopped && attached);
                assert_eq!(
                    action == SlotAction::Replace,
                    !stopped && !attached && initialized
                );
                assert_eq!(must_drain(attached, initialized), attached || initialized);
            }
        }
    }
}
