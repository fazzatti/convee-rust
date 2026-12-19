use super::*;
use crate::{
    Cause, ConveeError, Diagnostic,
    ownership::{OwnerError, Pool, Resource},
    plugin::replace_async,
};
use futures::FutureExt;

fn outcome(which: u8) -> Outcome<u8, u8> {
    let ctx = Context::new(());
    let frame = ctx.frame.clone();
    let fault = || Diagnostic::new("INJECTED", 0u8, frame.clone());
    match which {
        0 => Ok(0),
        1 => Err(ConveeError::application(1, frame)),
        2 => Err(ConveeError::fault(fault())),
        3 => Err(ConveeError {
            cause: None,
            trace: vec![frame.clone()],
            cleanup: vec![fault()],
        }),
        4 => Err(ConveeError {
            cause: Some(Cause::Domain(4)),
            trace: vec![frame.clone()],
            cleanup: vec![fault()],
        }),
        5 => panic!("exercise catch-unwind"),
        _ => Err(ConveeError::application(6, frame)),
    }
}

#[tokio::test]
async fn typed_errors_and_runtime_causes_survive_mapping_and_cleanup() {
    for i in [1, 2, 3, 4, 6] {
        let original = outcome(i).unwrap_err();
        let code = original.code();
        assert_eq!(original.domain().is_some(), matches!(i, 1 | 4 | 6));
        assert_eq!(original.runtime_cause().is_some(), i == 2);
        let mapped = original.clone().map(|n| n + 1);
        assert_eq!(mapped.code(), code);
        assert_eq!(mapped.cleanup.len(), original.cleanup.len());
        let result = replace_async(original, |e| async move {
            if e == 6 { Err(7u8) } else { Ok(e) }
        })
        .await;
        if i == 1 {
            assert_eq!(result.unwrap(), 1)
        } else if i == 6 {
            assert_eq!(result.unwrap_err().domain(), Some(&7))
        } else {
            assert_eq!(result.unwrap_err().code(), code)
        }
    }
}

struct ResourceMock(bool);
impl Resource for ResourceMock {
    fn release(&self) -> Result<(), OwnerError> {
        if self.0 {
            Err(OwnerError::Cleanup("bad".into()))
        } else {
            Ok(())
        }
    }
}

#[test]
fn private_and_shared_runs_agree_on_fallible_results_and_traces() {
    let decrement = try_step(|v: u8| v.checked_sub(1).ok_or(42u8));
    let ctx = Context::new(());
    for input in [0, 1] {
        let direct = decrement(input);
        let shared = decrement.run_with(&ctx, input);
        let saved = ctx.previous().unwrap();
        assert_eq!(direct.is_ok(), shared.is_ok());
        match direct {
            Ok(value) => {
                assert_eq!(shared.unwrap(), value);
                assert_eq!(saved.output::<u8>(), Some(&value));
            }
            Err(a) => {
                let b = shared.unwrap_err();
                assert_eq!(a.domain(), Some(&42));
                assert_eq!(a.domain(), b.domain());
                assert_eq!(a.trace[0].step, b.trace[0].step);
                assert_ne!(a.trace[0].invocation_id, b.trace[0].invocation_id);
                assert_eq!(saved.frame, b.trace[0]);
                assert_eq!(saved.output::<u8>(), None);
            }
        }
    }
}

#[tokio::test]
async fn lifecycle_transitions_on_one_signature() {
    for i in 0..=11u8 {
        let ctx = Context::new(());
        let mut p = Plan::new("unit", |v: u8, _: Context| async move { outcome(v) });
        if i == 7 {
            p.invalid = Some("id".into())
        }
        if i == 8 {
            p.add_input("bad".into(), |_, _| async move { panic!("input") });
        }
        p.add_finally("observable".into(), |ctx| async move {
            ctx.local().set("closed", true);
            Ok(())
        });
        if i == 9 {
            p.add_finally("bad".into(), |c| async move { Err(c.failure("cleanup")) });
        }
        let mut p = p.recover(
            "handler".into(),
            Box::new(move |(e, _), _| {
                async move {
                    if i == 10 {
                        panic!("recovery hook failed")
                    }
                    if i == 1 { Ok(9u8) } else { Err(e) }
                }
                .boxed()
            }),
        );
        if i == 11 {
            p.add_finally("unexpected".into(), |_| async {
                panic!("finalizer failed")
            });
        }
        let result = p.execute(ctx.clone(), i).await;
        assert_eq!(ctx.local().get::<bool>("closed"), None);
        assert_eq!(
            ctx.plugin_state("observable")
                .get::<bool>("closed")
                .is_some(),
            i != 7
        );
        match i {
            0 => assert_eq!(result.unwrap(), 0),
            1 => assert_eq!(result.unwrap(), 9),
            5 | 10 => assert_eq!(result.unwrap_err().code(), "RT_PANIC"),
            7 => assert_eq!(result.unwrap_err().code(), "PIP_DUPLICATE"),
            8 => assert_eq!(result.unwrap_err().code(), "RT_PANIC"),
            9 | 11 => assert_eq!(result.unwrap_err().code(), "RT_000"),
            _ => assert!(result.is_err()),
        }
    }
    for (limit, fail) in [(1, false), (1, true), (0, false)] {
        let pool = Pool::new(move || ResourceMock(fail), limit, None);
        let p = Plan::leased(
            "leased",
            pool,
            false,
            |_: Payload<u8>, _: Context, resource| async move { resource.map(|_| 1u8).map_err(|_| 2u8) },
        );
        let result = p.execute(Context::new(()), 0).await;
        if fail {
            assert_eq!(result.unwrap_err().code(), "RT_000")
        } else if limit == 0 {
            assert_eq!(result.unwrap_err().domain(), Some(&2))
        } else {
            assert_eq!(result.unwrap(), 1)
        }
    }
}
