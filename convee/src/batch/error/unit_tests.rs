use super::*;
use crate::ownership::OwnerError;

#[test]
fn worker_admission_keeps_the_actual_failure() {
    for (e, code) in [
        (OwnerError::Configuration, "WRK_CONFIG"),
        (OwnerError::Closed, "WRK_CLOSED"),
        (OwnerError::Capacity, "WRK_CAPACITY"),
        (OwnerError::Cleanup("teardown".into()), "WRK_CLEANUP"),
    ] {
        assert_eq!(BatchError::worker_admission(e).code, code);
    }
}
