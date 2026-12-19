//! Controlled interleavings for the public context and retention contracts.
use convee::prelude::*;
use std::sync::{Arc, Mutex};
use tokio::sync::Notify;

const LEVELS: [Capture; 3] = [Capture::None, Capture::Outputs, Capture::All];

struct Gate {
    phase: Phase,
    release: [Notify; 2],
    views: Mutex<Vec<(usize, Context<Gate>)>>,
}

impl Gate {
    async fn visit(ctx: Context<Self>, value: usize) -> usize {
        let snapshot = ctx.current();
        if snapshot.frame.phase != ctx.state().phase {
            return value;
        }
        let slot = value % 10;
        let frame = snapshot.frame;
        assert_eq!(frame.step.as_ref(), format!("unit-{slot}"));
        if frame.phase == Phase::Run {
            assert!(frame.plugin.is_none());
        } else {
            assert_eq!(
                frame.plugin.as_deref(),
                Some(format!("hook-{slot}").as_str())
            );
        }
        ctx.invocation().set("slot", slot);
        ctx.state().views.lock().unwrap().push((slot, ctx.clone()));
        ctx.state().release[slot].notified().await;
        assert_eq!(ctx.try_current().unwrap().frame, frame);
        assert_eq!(
            ctx.invocation().get::<usize>("slot").as_deref(),
            Some(&slot)
        );
        value + 10
    }
}

#[tokio::test]
async fn shared_frames_across_every_capture_phase_and_completion_order() {
    for level in LEVELS {
        for phase in [
            Phase::Input,
            Phase::Run,
            Phase::Output,
            Phase::Error,
            Phase::Finally,
        ] {
            for first in [0, 1] {
                let state = Gate {
                    phase,
                    release: Default::default(),
                    views: Mutex::default(),
                };
                let parent = Context::with_capture(state, level);
                let make = |slot| {
                    let hooks =
                        plugin()
                            .named(format!("hook-{slot}"))
                            .async_input(|n: usize, c: Context<Gate>| async move {
                                Ok::<_, ()>(Gate::visit(c, n).await)
                            })
                            .async_output(|n: usize, c: Context<Gate>| async move {
                                Ok::<_, ()>(Gate::visit(c, n).await)
                            })
                            .async_error_with(
                                |error: ConveeError<usize>,
                                 input: Arc<usize>,
                                 ctx: Context<Gate>| {
                                    async move {
                                        assert_eq!(error.domain(), Some(&*input));
                                        Ok::<_, ConveeError<u8>>(Gate::visit(ctx, *input).await)
                                    }
                                },
                            )
                            .async_finally(|ctx: Context<Gate>| async move {
                                let input = *ctx.current().input::<usize>().unwrap();
                                Gate::visit(ctx, input).await;
                                Ok::<_, ()>(())
                            });
                    async_step_with(|n: usize, c: Context<Gate>| async move {
                        if c.state().phase == Phase::Error {
                            return Err(n);
                        }
                        Ok(Gate::visit(c, n).await)
                    })
                    .named(format!("unit-{slot}"))
                    .with_plugin(hooks)
                    .run_with(&parent, slot)
                };
                let mut calls = [make(0), make(1)];
                for call in &mut calls {
                    assert!(futures::poll!(call).is_pending());
                }
                assert!(parent.previous().is_none());
                let views = std::mem::take(&mut *parent.state().views.lock().unwrap());
                assert_eq!(views.len(), 2);
                let a = views[0].1.current().frame.invocation_id;
                let b = views[1].1.current().frame.invocation_id;
                assert_ne!(a, b);
                for slot in [first, 1 - first] {
                    parent.state().release[slot].notify_one();
                    let result = (&mut calls[slot]).await.unwrap();
                    let expected = slot + if phase == Phase::Finally { 0 } else { 10 };
                    assert_eq!(result, expected);
                    let latest = parent.previous().unwrap();
                    assert_eq!(latest.frame.step.as_ref(), format!("unit-{slot}"));
                    assert_eq!(
                        latest.output::<usize>().copied(),
                        (level != Capture::None).then_some(expected)
                    );
                    let effective = if phase == Phase::Input { result } else { slot };
                    assert_eq!(
                        latest.input::<usize>().copied(),
                        (level == Capture::All).then_some(effective)
                    );
                    assert_eq!(
                        latest.error.is_some(),
                        phase == Phase::Error && level == Capture::All
                    );
                    for (index, view) in &views {
                        assert!(std::ptr::eq(parent.state(), view.state()));
                        let live = slot == first && slot != *index;
                        assert_eq!(view.try_current().is_some(), live);
                        assert_eq!(view.invocation().is_empty(), !live);
                    }
                }
                assert!(parent.try_current().is_none());
                assert_eq!(parent.all().len(), 2);
                assert_eq!(parent.plugins().len(), 2);
            }
        }
    }
}

#[tokio::test]
async fn async_error_context_propagates_typed_replacements_and_skips_success() {
    let unit = async_step(|n: u8| async move { if n == 0 { Ok(n) } else { Err(n) } });
    let rule = plugin().named("retry").async_error_with(
        |error: ConveeError<u8>, value: Arc<u8>, ctx: Context<u16>| async move {
            tokio::task::yield_now().await;
            assert_eq!(ctx.current().frame.phase, Phase::Error);
            assert_eq!(ctx.current().input::<u8>(), Some(&*value));
            Err::<u8, _>(error.map(|n| u16::from(n) + ctx.state()))
        },
    );
    let policy = unit.with_plugin(rule);
    let ctx = Context::with_capture(100u16, Capture::All);
    assert_eq!(policy.run_with(&ctx, 0).await.unwrap(), 0);
    assert!(ctx.plugin("retry").is_none());
    let failure: Outcome<u8, u16> = policy.run_with(&ctx, 4).await;
    assert_eq!(failure.unwrap_err().domain(), Some(&104));
    assert!(ctx.plugin("retry").unwrap().error.is_some());
    assert_eq!(unit(4).await.unwrap_err().domain(), Some(&4));
}

#[test]
fn nested_history_tracks_child_completion_and_its_own_live_parent() {
    for level in LEVELS {
        let ctx = Context::with_capture((), level);
        let first = step(|n: u32| n + 1).named("first");
        let second = step(|n: u32| n * 2).named("second");
        let inner = pipe(first)
            .then(second)
            .named("inner")
            .with_plugin(plugin().on_output_with(move |n: u32, c: &Context| {
                let previous = c.previous().unwrap();
                assert_eq!(previous.frame.step.as_ref(), "second");
                assert_eq!(
                    previous.input::<u32>(),
                    (level == Capture::All).then_some(&3)
                );
                assert_eq!(c.current().frame.step.as_ref(), "inner");
                assert_eq!(c.current().output::<u32>(), Some(&6));
                n + 1
            }));
        let outer = pipe(inner)
            .named("outer")
            .with_plugin(plugin().on_output_with(|n: u32, c: &Context| {
                assert_eq!(c.current().frame.step.as_ref(), "outer");
                assert_eq!(c.previous().unwrap().frame.step.as_ref(), "inner");
                n * 2
            }));
        assert!(ctx.get("unknown").is_none());
        assert!(ctx.previous().is_none());
        assert!(ctx.all().is_empty());
        assert_eq!(outer.run_with(&ctx, 2).unwrap(), 14);
        assert_eq!(ctx.previous().unwrap().frame.step.as_ref(), "outer");
        assert_eq!(ctx.all().len(), 4);
    }
}

#[test]
fn ten_thousand_calls_keep_one_snapshot_per_id_and_release_old_inputs() {
    let unit = step(|bytes: Arc<Vec<u8>>| bytes.len())
        .named("fixed")
        .with_plugin(plugin().named("hook").on_output(|n: usize| n + 1));
    for level in LEVELS {
        let ctx = Context::with_capture((), level);
        let mut references = Vec::new();
        for _ in 0..10_000 {
            let payload = Arc::new(vec![0u8; 1024]);
            references.push(Arc::downgrade(&payload));
            assert_eq!(unit.run_with(&ctx, payload).unwrap(), 1025);
        }
        let last = references.pop().unwrap();
        assert!(references.iter().all(|r| r.upgrade().is_none()));
        assert_eq!(last.upgrade().is_some(), level == Capture::All);
        assert_eq!(ctx.all().len(), 1);
        assert_eq!(ctx.plugins().len(), 1);
        assert_eq!(
            ctx.previous().unwrap().output::<usize>(),
            (level != Capture::None).then_some(&1025)
        );
        drop(ctx);
        assert!(last.upgrade().is_none());
    }
}

#[test]
fn snapshot_structure_is_owned_and_arc_payload_identity_is_preserved() {
    let ctx = Context::with_capture((), Capture::All);
    let unit = step(|pair: (Vec<u8>, Arc<String>)| pair.1).named("payload");
    let mut args = (vec![1, 2], Arc::new("unchanged".to_owned()));
    let value = unit.run_with(&ctx, args.clone()).unwrap();
    args.0.clear();
    let mut views = ctx.all();
    views[0].frame.step = "different".into();
    views.clear();
    let live = ctx.get("payload").unwrap();
    assert_eq!(live.frame.step.as_ref(), "payload");
    let saved = live.input::<(Vec<u8>, Arc<String>)>().unwrap();
    assert_eq!(saved.0, [1, 2]);
    assert!(Arc::ptr_eq(&value, &saved.1));
    assert!(Arc::ptr_eq(&value, live.output::<Arc<String>>().unwrap()));
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn completed_concurrent_jobs_release_every_descriptor_in_both_scopes() {
    for scope in [CapacityScope::Invocation, CapacityScope::Shared] {
        let unit = concurrent(async_step(|input: Arc<Vec<u8>>| async move {
            tokio::task::yield_now().await;
            Ok::<_, ()>(input.len())
        }))
        .capacity_scope(scope)
        .max_pending(1)
        .split(|target, data| target.job(data))
        .join(|n| n);
        let ctx = Context::with_capture((), Capture::None);
        let mut references = Vec::new();
        for _ in 0..1000 {
            let bytes = Arc::new(vec![0; 128]);
            references.push(Arc::downgrade(&bytes));
            assert_eq!(unit.run_with(&ctx, bytes).await.unwrap(), 128);
        }
        assert!(ctx.check_cancelled().is_ok());
        ctx.cancellation().cancel();
        assert!(references.iter().all(|r| r.upgrade().is_none()));
    }
}
