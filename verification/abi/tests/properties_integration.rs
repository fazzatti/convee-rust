//! Read inputs collected inside the original six TypeScript fast-check
//! properties. Each row has passed the corresponding TypeScript assertions.
use convee::{prelude::*, step::Function};
use serde_json::Value;
use std::{
    convert::Infallible,
    fs::File,
    io::{BufRead, BufReader},
};

fn samples(model: &str) -> impl Iterator<Item = Value> + '_ {
    let input = File::open("../../examples/document/generated/models.jsonl").unwrap();
    let prefix = format!(r#"["{model}","#);
    BufReader::new(input)
        .lines()
        .map(Result::unwrap)
        .filter(move |line| line.starts_with(&prefix))
        .map(|line| serde_json::from_str(&line).unwrap())
}

#[derive(Clone, Copy)]
struct Op {
    kind: u8,
    by: i64,
}

impl Op {
    fn read(value: &Value) -> Self {
        let kind = match value["kind"].as_str().unwrap() {
            "add" => b'+',
            "subtract" => b'-',
            "multiply" => b'*',
            _ => panic!("unexpected operation"),
        };
        Self {
            kind,
            by: value["value"].as_i64().unwrap(),
        }
    }

    fn apply(self, n: i64) -> i64 {
        match self.kind {
            b'+' => n + self.by,
            b'-' => n - self.by,
            b'*' => n * self.by,
            _ => unreachable!(),
        }
    }
}

#[tokio::test]
async fn same_generated_arithmetic_graphs_in_both_modes() {
    let mut count = 0;
    for sample in samples("fold") {
        let input = sample[1].as_i64().unwrap();
        let ops = sample[2].as_array().unwrap();
        let expected = sample[3].as_i64().unwrap();
        let mut direct = input;
        let mut ready = step(|n: i64| n);
        let mut delayed = async_step(|n: i64| async move { Ok::<_, ()>(n) });
        for op in ops.iter().map(Op::read) {
            direct = op.apply(direct);
            // Erase each finished prefix to keep the input length dynamic.
            // Every edge still runs through a real two-child pipe.
            let pair = pipe(ready).then(step(move |n| op.apply(n)));
            ready = step(move |n| pair(n).unwrap());
            let pair = pipe(delayed).then(step(move |n| op.apply(n)));
            delayed = async_step(move |n| {
                let run = pair(n);
                async move { Ok::<_, ()>(run.await.unwrap()) }
            });
        }
        assert_eq!(direct, expected, "case {count}");
        assert_eq!(ready(input).unwrap(), expected, "case {count}");
        assert_eq!(delayed(input).await.unwrap(), expected, "case {count}");
        count += 1;
    }
    assert_eq!(count, 10_000);
}

type Base = Function<i64, i64, Infallible, convee::Immediate>;

type Plan = convee::Plan<i64, i64, Infallible, ()>;

// Immutable Rust definitions have a distinct type after each attachment.
// Install the selected policies on the SDK plan for a variable-length list.
struct Registration {
    name: String,
    op: Op,
}

impl Registration {
    fn retained(&self, base: &Step<Base>, excluded: &str) -> bool {
        let hook = plugin().named(self.name.clone()).on_output(|n: i64| n);
        let original = base.with_plugin(hook);
        let filtered = original.without_plugin(excluded);
        assert_eq!(original.plugins().len(), 1);
        !filtered.plugins().is_empty()
    }

    fn install(&self, plan: Plan) -> Plan {
        let op = self.op;
        let hook = plugin()
            .named(self.name.clone())
            .on_output(move |n| op.apply(n));
        convee::plugin::Install::<Base, ()>::install(&hook, plan)
    }
}

#[tokio::test]
async fn same_registration_command_sequences_preserve_order_and_temporary_scope() {
    let base = step(|n: i64| n + 1);
    let mut count = 0;
    for sample in samples("registry") {
        let mut live: Vec<Registration> = Vec::new();
        let mut expected = sample[2].as_array().unwrap().iter();
        for command in sample[1].as_array().unwrap() {
            let item = Registration {
                name: command["id"].to_string(),
                op: Op::read(&command["transform"]),
            };
            match command["kind"].as_str().unwrap() {
                "use" => live.push(item),
                "remove" => live.retain(|hook| hook.retained(&base, &item.name)),
                action @ ("run" | "temporary") => {
                    let mut plan = convee::Process::<()>::plan(base.definition());
                    for hook in &live {
                        plan = hook.install(plan);
                    }
                    if action == "temporary" {
                        plan = item.install(plan);
                    }
                    let observed = plan.execute(Context::new(()), 2).await.unwrap();
                    assert_eq!(
                        observed,
                        expected.next().unwrap().as_i64().unwrap(),
                        "case {count}"
                    );
                }
                _ => panic!("unexpected command"),
            }
        }
        assert!(expected.next().is_none());
        count += 1;
    }
    assert_eq!(count, 10_000);
}

#[tokio::test]
async fn same_arbitrary_json_values_survive_tuple_transport() {
    let identity = step(|v: Value| v);
    let flow = pipe(step(|v: Value| (v,))).then(step(|(v,): (Value,)| v));
    let mut count = 0;
    for item in samples("tuple") {
        assert_eq!(identity(item[1].clone()).unwrap(), item[1]);
        assert_eq!(flow.as_async()(item[1].clone()).await.unwrap(), item[1]);
        count += 1;
    }
    assert_eq!(count, 10_000);
}

#[test]
fn same_generated_diagnostics_serialize_without_consuming_the_original() {
    let fail = try_step(|value: (String, Value)| Err::<(), _>(value));
    let mut count = 0;
    for item in samples("diagnostic") {
        // Preserve JS bigint as tagged decimal text and distinguish undefined from null.
        let input = (item[1].as_str().unwrap().to_owned(), item[2].clone());
        let error = fail(input.clone()).unwrap_err();
        let report = error.report();
        let json = serde_json::to_string(&report).unwrap();
        let read: Value = serde_json::from_str(&json).unwrap();
        assert_eq!(read["code"], error.code());
        assert!(read["primary"].as_str().unwrap().chars().count() <= 1024);
        assert_eq!(error.domain(), Some(&input));
        count += 1;
    }
    assert_eq!(count, 10_000);
}

#[tokio::test]
async fn same_overlapping_invocations_have_independent_state() {
    let unit = async_step_with(|n: i64, ctx: Context| async move {
        ctx.local().set("value", n);
        tokio::task::yield_now().await;
        Ok::<_, ()>(*ctx.local().get::<i64>("value").unwrap())
    });
    let mut count = 0;
    for item in samples("independent") {
        let values = item[1].as_array().unwrap();
        let calls = values.iter().map(|n| unit(n.as_i64().unwrap()));
        let observed = futures::future::join_all(calls).await;
        assert_eq!(observed.len(), values.len());
        for (result, n) in observed.into_iter().zip(values) {
            assert_eq!(result.unwrap(), n.as_i64().unwrap());
        }
        count += 1;
    }
    assert_eq!(count, 10_000);
}

#[tokio::test]
async fn same_recovery_and_propagation_cases_keep_failed_history() {
    let base = try_step(|_: i64| Err::<i64, _>("model failure")).named("model");
    let unit = base.with_plugin(
        plugin()
            .on_error_with(
                |e: &'static str, n: &i64, c: &Context<bool>| {
                    if *c.state() { Ok(*n) } else { Err(e) }
                },
            )
            .on_output(|x: i64| x + 7),
    );
    let mut count = 0;
    for item in samples("recovery") {
        let n = item[1].as_i64().unwrap();
        let recover = item[2].as_bool().unwrap();
        let run = Context::with_capture(recover, Capture::All);
        let result = unit.as_async().run_with(&run, n).await;
        if recover {
            assert_eq!(result.unwrap(), n + 7);
        } else {
            assert_eq!(result.unwrap_err().domain(), Some(&"model failure"));
        }
        assert!(run.get("model").unwrap().error.is_some());
        count += 1;
    }
    assert_eq!(count, 10_000);
}
