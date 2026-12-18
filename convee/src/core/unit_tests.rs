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
