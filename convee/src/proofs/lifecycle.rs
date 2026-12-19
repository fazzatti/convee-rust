//! Calls the production drivers with nondeterministic callback outcomes.
//! Ready futures remove executor scheduling from the lifecycle property.
use super::*;
use std::{
    cell::Cell,
    future::{Future, ready},
    task::{Context, Poll, Waker},
};

fn drive<F: Future>(f: F) -> F::Output {
    let mut f = std::pin::pin!(f);
    let mut context = Context::from_waker(Waker::noop());
    match f.as_mut().poll(&mut context) {
        Poll::Ready(v) => v,
        Poll::Pending => panic!("all callbacks settle immediately"),
    }
}

#[kani::proof]
fn input_body_recovery_output_order() {
    let (input_fails, body_fails, hook_fails, output_fails): (bool, bool, bool, bool) = kani::any();
    let payload: u8 = kani::any();
    let trace = Cell::new(1u8);
    let input = if input_fails { Err(1u8) } else { Ok(payload) };
    let result = drive(run_gates(
        ready(input),
        |i| {
            assert_eq!(i, payload);
            assert_eq!(trace.replace(2), 1);
            let body = if recoverable(body_fails, false) {
                trace.set(3);
                if hook_fails { Err(3) } else { Ok(!i) }
            } else {
                Ok(i)
            };
            ready(body)
        },
        |value| {
            assert_eq!(trace.replace(4), if body_fails { 3 } else { 2 });
            assert_eq!(value, if body_fails { !payload } else { payload });
            ready(if output_fails { Err(4) } else { Ok(value) })
        },
    ));
    if input_fails {
        assert_eq!(trace.get(), 1);
        assert_eq!(result, Err(1))
    } else if body_fails && hook_fails {
        assert_eq!(trace.get(), 3);
        assert_eq!(result, Err(3))
    } else {
        assert_eq!(trace.get(), 4);
        assert_eq!(
            result,
            if output_fails {
                Err(4)
            } else if body_fails {
                Ok(!payload)
            } else {
                Ok(payload)
            }
        );
    }
}

#[kani::proof]
fn chain_edges_preserve_values_and_short_circuit() {
    let (a, b, c, input): (bool, bool, bool, u8) = kani::any();
    let calls = Cell::new(1);
    let left = advance(ready(if a { Err(1u8) } else { Ok(input) }), |n| {
        assert_eq!(calls.replace(2), 1);
        ready(if b { Err(2) } else { Ok((n, !n)) })
    });
    let result = drive(advance(left, |(n, other)| {
        assert_eq!(calls.replace(3), 2);
        assert_eq!(other, !input);
        ready(if c { Err(3) } else { Ok(n) })
    }));
    assert_eq!(
        calls.get(),
        if a {
            1
        } else if b {
            2
        } else {
            3
        }
    );
    assert_eq!(
        result,
        if a {
            Err(1)
        } else if b {
            Err(2)
        } else if c {
            Err(3)
        } else {
            Ok(input)
        }
    );
}

#[kani::proof]
#[kani::unwind(5)]
fn all_finalizers_are_called_and_failures_keep_order() {
    let rejected: [bool; 4] = kani::any();
    let mut called = 0usize;
    let mut seen = [0usize; 4];
    let mut appended = 0usize;
    drive(finalize(
        [0usize, 1, 2, 3],
        |index| {
            assert_eq!(index, called);
            called += 1;
            ready(if rejected[index] { Err(index) } else { Ok(()) })
        },
        |e| {
            seen[appended] = e;
            appended += 1;
        },
    ));
    assert_eq!(called, 4);
    let mut failure = 0;
    for i in 0..4 {
        if rejected[i] {
            assert_eq!(seen[failure], i);
            failure += 1
        }
    }
    assert_eq!(failure, appended);
}

#[kani::proof]
#[kani::unwind(4)]
fn aggregation_preserves_prior_failure() {
    let initial: Result<u8, u8> = kani::any();
    let a: bool = kani::any();
    let b: bool = kani::any();
    let mut cleanup = vec![];
    if a {
        cleanup.push(1u8)
    }
    if b {
        cleanup.push(2u8)
    }
    let outcome = completed(initial, cleanup, |prior, list| {
        assert_eq!(prior, initial.err());
        assert_eq!(list.len(), usize::from(a) + usize::from(b));
        assert_eq!(list[0], if a { 1 } else { 2 });
        if a && b {
            assert_eq!(list[1], 2)
        }
        77
    });
    assert_eq!(outcome, if a || b { Err(77) } else { initial });
}

#[kani::proof]
fn filtering_is_idempotent_and_never_restores_a_registration() {
    let (eligible, a, b): (bool, bool, bool) = kani::any();
    assert_eq!(keep(keep(eligible, a), a), keep(eligible, a));
    assert_eq!(keep(keep(eligible, a), b), eligible && !(a || b));
    assert_eq!(keep(keep(eligible, a), b), keep(keep(eligible, b), a));
}

#[kani::proof]
fn reports_account_for_every_omitted_entry() {
    let total = kani::any();
    let (shown, omitted) = diagnostic_width(total);
    assert!(shown <= 100);
    assert_eq!(shown + omitted, total);
    assert_eq!(omitted == 0, total <= 100);
}

#[kani::proof]
fn stop_signals_before_draining_and_never_reports_a_late_success() {
    let (adapter_fails, task_fails): (bool, bool) = kani::any();
    let state = Cell::new(0u8);
    let work = async {
        assert_eq!(state.replace(2), 1);
        if adapter_fails {
            Err(BatchFailure::Callback(10u8))
        } else if task_fails {
            Err(BatchFailure::Execution(20))
        } else {
            Ok(())
        }
    };
    let outcome = drive(stop_and_drain(|| assert_eq!(state.replace(1), 0), work, 30));
    assert_eq!(state.get(), 2);
    assert_eq!(outcome, if adapter_fails { Err(10) } else { Err(30) });
}
