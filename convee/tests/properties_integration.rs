use convee::prelude::*;
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

// Reproduce any failing case with its suite seed and index. Avoid depending on
// a random crate's implementation or the chosen operating system.
struct Stream(u64);
impl Stream {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
}

#[derive(Clone, Copy, Debug)]
struct Input {
    amount: u32,
    mask: u16,
}

struct Run {
    mask: u16,
    trace: AtomicUsize,
}
impl Run {
    fn record(&self, n: usize) {
        let current = self.trace.load(SeqCst);
        self.trace.store(current * 10 + n, SeqCst);
    }
    fn fails(&self, mask: u16) -> bool {
        self.mask & mask != 0
    }
}

#[derive(Debug, PartialEq)]
struct Expected {
    value: Option<u32>,
    cause: Option<u16>,
    cleanup: Vec<u16>,
    trace: usize,
}

fn oracle(input: Input) -> Expected {
    let has = |flag: u16| input.mask & flag != 0;
    let mut trace = 1;
    let mut output: Result<u32, u16>;
    if has(1) {
        output = Err(1)
    } else {
        trace = 12;
        if has(2) {
            output = Err(2);
        } else {
            trace = 123;
            let n = input.amount.wrapping_add(1).rotate_left(5);
            if has(4) {
                if has(8) {
                    trace = 12345;
                    output = if has(16) {
                        Err(16)
                    } else {
                        Ok(n ^ 0x1f1f_1f1f)
                    };
                } else {
                    trace = 1234;
                    output = Ok(n);
                }
            } else {
                output = Ok(n.wrapping_mul(17))
            }
        }
    }
    if let Ok(value) = output {
        trace = trace * 10 + 6;
        output = if has(32) {
            Err(32)
        } else {
            Ok(value.wrapping_sub(3))
        };
    }
    let cleanup: Vec<_> = [64, 128, 256].into_iter().filter(|&k| has(k)).collect();
    Expected {
        value: if cleanup.is_empty() {
            output.ok()
        } else {
            None
        },
        cause: output.err(),
        cleanup,
        trace: trace * 1000 + 789,
    }
}

type Failures = Either<u16, Either<u16, Either<u16, u16>>>;
fn gate_failure(e: &Failures) -> u16 {
    match e {
        Either::Left(n)
        | Either::Right(Either::Left(n))
        | Either::Right(Either::Right(Either::Left(n)))
        | Either::Right(Either::Right(Either::Right(n))) => *n,
    }
}

#[test]
fn sixty_thousand_inputs_follow_an_independent_lifecycle_oracle() {
    let mut stream = Stream(0x1d47_2663_939b_873b);
    let base = try_step_with(|v: Input, c: &Context<Run>| {
        c.state().record(3);
        if c.state().fails(4) {
            Err(4u16)
        } else {
            Ok(v.amount.wrapping_mul(17))
        }
    })
    .named("body");
    for mask in 0u16..512 {
        let guard = plugin()
            .named("guard")
            .try_input(|mut v: Input| {
                if v.mask & 1 != 0 {
                    return Err(1u16);
                }
                v.amount = v.amount.wrapping_add(1);
                Ok(v)
            })
            .on_error_with(|e: u16, input: &Input, c: &Context<Run>| {
                c.state().record(4);
                assert_eq!(e, 4);
                if c.state().fails(8) {
                    Err(8u16)
                } else {
                    Ok(input.amount)
                }
            })
            .try_finally(|c: Context<Run>| {
                c.state().record(7);
                if c.state().fails(64) {
                    Err(64u16)
                } else {
                    Ok(())
                }
            });
        let normalize = plugin()
            .named("normalize")
            .try_input(|mut v: Input| {
                if v.mask & 2 != 0 {
                    return Err(2u16);
                }
                v.amount = v.amount.rotate_left(5);
                Ok(v)
            })
            .on_error_with(|e: u16, input: &Input, c: &Context<Run>| {
                assert_eq!(e, 8);
                c.state().record(5);
                if c.state().fails(16) {
                    Err(16u16)
                } else {
                    Ok(input.amount ^ 0x1f1f_1f1f)
                }
            })
            .try_finally(|c: Context<Run>| {
                c.state().record(8);
                if c.state().fails(128) {
                    Err(128u16)
                } else {
                    Ok(())
                }
            });
        let output = plugin()
            .named("output")
            .try_output(move |n: u32| {
                if mask & 32 != 0 {
                    Err(32u16)
                } else {
                    Ok(n.wrapping_sub(3))
                }
            })
            .try_finally(|c: Context<Run>| {
                c.state().record(9);
                if c.state().fails(256) {
                    Err(256u16)
                } else {
                    Ok(())
                }
            });
        let run = base
            .with_plugin(plugin().on_input_with(|v: Input, c: &Context<Run>| {
                c.state().record(1);
                v
            }))
            .with_plugin(guard)
            .with_plugin(plugin().on_input_with(|v: Input, c: &Context<Run>| {
                c.state().record(2);
                v
            }))
            .with_plugin(normalize)
            .with_plugin(plugin().on_output_with(|n: u32, c: &Context<Run>| {
                c.state().record(6);
                n
            }))
            .with_plugin(output);
        // Cover all interactions first, then vary the payload and capture policy.
        for i in 0..(117 + usize::from(mask < 96)) {
            let amount = match i {
                0 => 0,
                1 => u32::MAX,
                _ => stream.next() as u32,
            };
            let input = Input { amount, mask };
            let policy = [Capture::None, Capture::Outputs, Capture::All][i % 3];
            let ctx = Context::with_capture(
                Run {
                    mask,
                    trace: AtomicUsize::new(0),
                },
                policy,
            );
            let result = run.run_with(&ctx, input);
            let value = result.as_ref().ok().copied();
            let err = result.as_ref().err();
            assert!(err.is_none_or(|e| e.runtime_cause().is_none()));
            let actual = Expected {
                value,
                cause: err.and_then(ConveeError::domain).map(gate_failure),
                cleanup: err
                    .into_iter()
                    .flat_map(|e| &e.cleanup)
                    .map(|d| *d.cause::<u16>().unwrap())
                    .collect(),
                trace: ctx.state().trace.load(SeqCst),
            };
            assert_eq!(actual, oracle(input), "input {input:?}, sample {i}");
            let previous = ctx.previous().unwrap();
            assert_eq!(previous.frame.step.as_ref(), "body");
            assert_eq!(previous.input::<Input>().is_some(), policy == Capture::All);
            if policy == Capture::None {
                assert!(previous.output::<u32>().is_none());
            } else if let Some(expected) = value {
                assert_eq!(previous.output::<u32>(), Some(&expected));
            }
            assert_eq!(err.is_some_and(|e| e.code() == "RT_000"), mask & 448 != 0);
        }
    }
}
