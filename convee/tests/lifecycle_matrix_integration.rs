//! Same four drivers, phase failures and registration permutations as the
//! reference lifecycle regressions, plus typed failure and cleanup checks.
use convee::prelude::*;
use std::sync::{Arc, Mutex};

type Problem = Arc<Payload>;

#[derive(Debug)]
enum Payload {
    Native(std::io::Error),
    Range(std::num::ParseIntError),
    Text(String),
    Zero(i32),
    Missing(Option<u32>),
    Unit,
    Record { code: u16 },
    Wide(u128),
}

fn payloads() -> [Problem; 8] {
    use Payload::*;
    [
        Native(std::io::Error::other("native")),
        Range("999".parse::<u8>().unwrap_err()),
        Text("text".into()),
        Zero(0),
        Missing(None),
        Unit,
        Record { code: 7 },
        Wide(u128::MAX),
    ]
    .map(Arc::new)
}

fn check_payload(actual: &Problem, expected: &Problem) {
    assert!(Arc::ptr_eq(actual, expected));
    match &**actual {
        Payload::Native(e) => assert_eq!(e.kind(), std::io::ErrorKind::Other),
        Payload::Range(e) => assert_eq!(*e.kind(), std::num::IntErrorKind::PosOverflow),
        Payload::Text(s) => assert_eq!(s, "text"),
        Payload::Zero(n) => assert_eq!(*n, 0),
        Payload::Missing(v) => assert!(v.is_none()),
        Payload::Unit => {}
        Payload::Record { code } => assert_eq!(*code, 7),
        Payload::Wide(n) => assert_eq!(*n, u128::MAX),
    }
}

const MODES: [&str; 4] = ["step", "async-step", "pipe", "async-pipe"];

macro_rules! invoke {
    ($mode:expr, $body:expr, $context:expr, $($hook:expr),+) => {{
        match $mode {
            "step" => try_step($body).named("unit")$(.with_plugin($hook))+.run_with($context, 4),
            "pipe" => pipe(try_step($body)).named("unit")$(.with_plugin($hook))+.run_with($context, 4),
            "async-step" => async_step(move |v| std::future::ready($body(v)))
                .named("unit")$(.with_plugin($hook))+.run_with($context, 4).await,
            "async-pipe" => pipe(async_step(move |v| std::future::ready($body(v))))
                .named("unit")$(.with_plugin($hook))+.run_with($context, 4).await,
            _ => unreachable!(),
        }
    }};
}

#[tokio::test]
async fn all_drivers_keep_each_typed_failure_and_close_the_cleanup_frame() {
    for mode in MODES {
        for phase in [
            Phase::Run,
            Phase::Input,
            Phase::Output,
            Phase::Error,
            Phase::Finally,
        ] {
            for problem in payloads() {
                let ctx = Context::with_capture((), Capture::All);
                let cleanup = Arc::new(Mutex::new(Vec::new()));
                let frames = cleanup.clone();
                let input = problem.clone();
                let output = problem.clone();
                let body = problem.clone();
                let handler = problem.clone();
                let last = problem.clone();
                let gate = plugin()
                    .named("inspect")
                    .try_input(move |v: i32| {
                        if phase == Phase::Input {
                            Err(input.clone())
                        } else {
                            Ok(v)
                        }
                    })
                    .on_error_with_input(move |e: Problem, input: &i32| {
                        assert_eq!(*input, 4);
                        if phase == Phase::Error {
                            assert!(!Arc::ptr_eq(&e, &handler));
                            Err::<i32, _>(handler.clone())
                        } else {
                            Err(e)
                        }
                    })
                    .try_output(move |v: i32| {
                        if phase == Phase::Output {
                            Err(output.clone())
                        } else {
                            Ok(v)
                        }
                    });
                let release = plugin().named("release").try_finally(move |c: Context| {
                    assert_eq!(c.try_current().unwrap().frame.phase, Phase::Finally);
                    frames.lock().unwrap().push(c);
                    if phase == Phase::Finally {
                        Err(last.clone())
                    } else {
                        Ok(())
                    }
                });
                let run = move |v: i32| match phase {
                    Phase::Run => Err(body.clone()),
                    Phase::Error => Err(Arc::new(Payload::Unit)),
                    _ => Ok(v),
                };
                let error = invoke!(mode, run, &ctx, gate, release).unwrap_err();
                if phase == Phase::Finally {
                    assert_eq!(error.code(), "RT_000");
                    assert!(error.cause.is_none());
                    assert_eq!(error.cleanup.len(), 1);
                    check_payload(error.cleanup[0].cause::<Problem>().unwrap(), &problem);
                } else {
                    assert!(error.cleanup.is_empty());
                    let actual = match error.domain().unwrap() {
                        Either::Left(e) => {
                            assert_eq!(phase, Phase::Output);
                            e
                        }
                        Either::Right(Either::Left(e)) => {
                            assert_eq!(phase, Phase::Input);
                            e
                        }
                        Either::Right(Either::Right(e)) => {
                            assert!(matches!(phase, Phase::Error | Phase::Run));
                            e
                        }
                    };
                    check_payload(actual, &problem);
                }
                let closed = cleanup.lock().unwrap();
                assert_eq!(closed.len(), 1);
                assert!(closed[0].try_current().is_none());
                assert!(ctx.try_current().is_none());
                let saved = ctx.get("unit").unwrap();
                assert!(saved.error.is_some(), "{mode} {phase:?}");
                assert_eq!(
                    saved.frame.invocation_id,
                    closed[0].current().frame.invocation_id
                );
                assert_eq!(ctx.plugin("release").unwrap().frame.phase, Phase::Finally);
            }
        }
    }
}

#[tokio::test]
async fn all_hook_presence_masks_follow_phase_order_in_four_modes() {
    for mode in MODES {
        for mask in 0..8 {
            let log = Arc::new(Mutex::new(Vec::new()));
            let (body, input, output, handle) =
                (log.clone(), log.clone(), log.clone(), log.clone());
            let before = plugin().named("input").on_input(move |v: i32| {
                input.lock().unwrap().push("input");
                v + 1
            });
            let after = plugin().named("output").on_output(move |v: i32| {
                output.lock().unwrap().push("output");
                v * 2
            });
            let handler = plugin().named("error").on_error(move |e: i32| {
                handle.lock().unwrap().push("error");
                Err::<i32, _>(e)
            });
            let run = move |v: i32| {
                body.lock().unwrap().push("run");
                Ok::<_, i32>(v + 3)
            };
            let ctx = Context::new(());
            macro_rules! configured {
                ($base:expr) => {
                    $base
                        .with_plugin(after)
                        .with_plugin(handler)
                        .with_plugin(before)
                        .without_plugin(if mask & 1 == 0 { "input" } else { "absent" })
                        .without_plugin(if mask & 2 == 0 { "output" } else { "absent" })
                        .without_plugin(if mask & 4 == 0 { "error" } else { "absent" })
                };
            }
            let result = match mode {
                "step" => configured!(try_step(run)).run_with(&ctx, 2),
                "async-step" => {
                    configured!(try_step(run).as_async())
                        .run_with(&ctx, 2)
                        .await
                }
                "pipe" => configured!(pipe(try_step(run))).run_with(&ctx, 2),
                _ => {
                    configured!(pipe(try_step(run).as_async()))
                        .run_with(&ctx, 2)
                        .await
                }
            };
            assert_eq!(result.unwrap(), (5 + (mask & 1)) * (1 + ((mask >> 1) & 1)));
            let mut expected = Vec::new();
            if mask & 1 != 0 {
                expected.push("input");
            }
            expected.push("run");
            if mask & 2 != 0 {
                expected.push("output");
            }
            assert_eq!(*log.lock().unwrap(), expected);
        }
    }
}

#[test]
fn all_six_builder_orders_keep_the_same_effective_input_and_output() {
    let add = |x: u32| x + 1;
    let double = |n: u32| n * 2;
    let recover = |e: u32| e + 5;
    let base = try_step(|n: u32| if n == 3 { Err(n) } else { Ok(n) });
    for p in [
        plugin().on_input(add).on_output(double).recover(recover),
        plugin().on_input(add).recover(recover).on_output(double),
        plugin().on_output(double).on_input(add).recover(recover),
        plugin().on_output(double).recover(recover).on_input(add),
        plugin().recover(recover).on_output(double).on_input(add),
        plugin().recover(recover).on_input(add).on_output(double),
    ] {
        assert!(p.has_input() && p.has_output() && p.has_error() && !p.has_finally());
        let flow = base.with_plugin(p);
        assert_eq!(flow(1).unwrap(), 4);
        assert_eq!(flow(2).unwrap(), 16);
    }
}
