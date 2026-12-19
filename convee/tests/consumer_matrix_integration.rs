//! Reference consumer scenarios expressed through the public crate.
use convee::prelude::*;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

#[tokio::test]
async fn four_call_paths_keep_tuple_order_ids_and_owned_metadata() {
    fn subtract((a, b): (i32, i32)) -> i32 {
        a - b
    }
    let raw = step(subtract);
    assert_ne!(raw.id(), step(subtract).id());
    assert_ne!(pipe(raw.clone()).id(), pipe(raw.clone()).id());
    assert_ne!(plugin().id(), plugin().id());
    let fixed = raw.clone().named("difference");
    let chain = pipe(fixed.clone()).named("number");
    let later = raw.named("later-step").as_async();
    let async_chain = pipe(later.clone()).named("later");
    macro_rules! direct {
        ($node:expr, $id:literal $(, $await:ident)?) => {{
            let node = $node;
            assert_eq!(node.id().as_ref(), $id);
            let alias = node.clone();
            let ctx = Context::new(());
            let arg = (9, 4);
            assert_eq!(node(arg)$(.$await)?.unwrap(), 5);
            assert_eq!(node.run(arg)$(.$await)?.unwrap(), 5);
            assert_eq!(node.run_with(&ctx, arg)$(.$await)?.unwrap(), 5);
            assert_eq!(alias(arg)$(.$await)?.unwrap(), 5);
            let bound = |right| node((9, right));
            assert_eq!(bound(4)$(.$await)?.unwrap(), 5);
            assert_eq!(ctx.previous().unwrap().frame.step, alias.id());

            let audit = plugin().named("boost").on_output(|n: i32| n * 3);
            let first = alias.with_plugin(audit.clone());
            let second = first.with_plugin(audit);
            let mut copy = second.plugins();
            assert_eq!(copy.len(), 2);
            copy[0].id = "tamper".into();
            copy[1].phases.clear();
            copy.clear();
            assert_eq!(second.plugins()[0].id.as_ref(), "boost");
            assert!(second.plugins()[1].supports(Phase::Output));
            assert_eq!(second(arg)$(.$await)?.unwrap(), 45);
            assert_eq!(first(arg)$(.$await)?.unwrap(), 15);
            assert_eq!(second.without_plugin("boost")(arg)$(.$await)?.unwrap(), 5);
            assert_eq!(first.without_plugin("absent")(arg)$(.$await)?.unwrap(), 15);
            assert!(alias.plugins().is_empty());
        }};
    }
    direct!(fixed, "difference");
    direct!(later, "later-step", await);
    let mut names = chain.children();
    names.clear();
    assert_eq!(chain.children()[0].as_ref(), "difference");
    direct!(chain, "number");
    direct!(async_chain, "later", await);
}

#[tokio::test]
async fn four_drivers_transport_empty_optional_nested_and_heterogeneous_arguments() {
    let cases = [
        vec![],
        vec![None],
        vec![Some(Value::Null)],
        vec![Some(json!([]))],
        vec![Some(json!([1, 2]))],
        vec![Some(json!([[1], [2]]))],
        vec![Some(json!(1)), None],
        vec![Some(json!(1)), Some(json!("x")), Some(json!(false))],
        (1..=5).map(|n| Some(json!(n))).collect(),
        vec![Some(json!({"values": [1, 2]}))],
    ];
    let unit = step(|input: Vec<Option<Value>>| input);
    let sync = pipe(unit.clone());
    let asynchronous = pipe(unit.as_async());
    for args in cases {
        assert_eq!(unit(args.clone()).unwrap(), args);
        assert_eq!(unit.as_async()(args.clone()).await.unwrap(), args);
        assert_eq!(sync(args.clone()).unwrap(), args);
        assert_eq!(asynchronous(args.clone()).await.unwrap(), args);
    }
    assert_eq!(step(|_: ()| "ready")(()).unwrap(), "ready");
    assert_eq!(
        step(|s: String| s.to_uppercase())("hello".into()).unwrap(),
        "HELLO"
    );
    let array = pipe(step(|xs: Vec<i32>| xs)).then(step(|xs: Vec<i32>| xs.len()));
    assert_eq!(array(vec![1, 2]).unwrap(), 2);
    let statistics = step(|n: i32| (n + 1, n * 2));
    assert_eq!(statistics(3).unwrap(), (4, 6));
    let total = pipe(statistics).then(step(|(a, b): (i32, i32)| a + b));
    assert_eq!(total(3).unwrap(), 10);
}

#[test]
fn tuple_plugins_transform_each_effective_value_and_one_off_derivations_are_local() {
    let make = || step(|(a, b): (i32, i32)| a + b).named("SUM-TWO");
    let start = make();
    let arg = (2, 3);
    let double = plugin()
        .named("twice")
        .on_input(|(a, b): (i32, i32)| (a * 2, b * 2));
    let add = plugin().on_input(|(a, b): (i32, i32)| (a + 1, b + 1));
    let scale = plugin().on_output(|v: i32| v * 2);
    assert_eq!(start(arg).unwrap(), 5);
    let derived = start.with_plugin(double.clone());
    assert_eq!(derived(arg).unwrap(), 10);
    assert_eq!(derived.without_plugin("twice")(arg).unwrap(), 5);
    assert_eq!(derived.with_plugin(add.clone())(arg).unwrap(), 12);
    assert_eq!(start.with_plugin(scale.clone())(arg).unwrap(), 10);
    let cascade = start
        .with_plugin(scale.clone())
        .with_plugin(plugin().on_output(|n: i32| n + 3));
    assert_eq!(cascade(arg).unwrap(), 13);
    assert_eq!(
        start.with_plugin(double.on_output(|n: i32| n * 2))(arg).unwrap(),
        20
    );
    let permanent = start.with_plugin(add);
    assert_eq!(permanent.with_plugin(scale)(arg).unwrap(), 14);
    assert_eq!(permanent(arg).unwrap(), 7);
    assert_eq!(start(arg).unwrap(), 5);
    assert_eq!(make()(arg).unwrap(), 5);
}

#[tokio::test]
async fn translation_is_ordered_recovery_short_circuits_and_output_runs_once() {
    let risky = |v: i32| match v {
        ..=-1 => Err("negative".to_owned()),
        0 => Err("zero".to_owned()),
        99 => Err("unknown".to_owned()),
        _ => Ok(v * 2),
    };
    let base = try_step(risky);
    let enrich =
        |tag: &'static str| plugin().on_error(move |e: String| Err::<i32, _>(format!("{e}:{tag}")));
    let range = plugin().on_error_with_input(|e: String, n: &i32| {
        if e == "negative" {
            Ok(n.abs() * 10)
        } else {
            Err(e)
        }
    });
    let zero = plugin().on_error(|e: String| if e == "zero" { Ok(42) } else { Err(e) });
    let recover = plugin().on_error_with_input(|e: String, v: &i32| {
        if e == "negative:seen" {
            Ok(v.abs() * 100)
        } else {
            Err(e)
        }
    });
    let handle = base.with_plugin(range.clone()).with_plugin(zero);
    assert_eq!(handle(-3).unwrap(), 30);
    assert_eq!(handle(0).unwrap(), 42);
    assert_eq!(handle(3).unwrap(), 6);
    assert_eq!(handle(99).unwrap_err().domain().unwrap(), "unknown");
    assert_eq!(base.with_plugin(range)(-2).unwrap(), 20);
    assert_eq!(base(-2).unwrap_err().domain().unwrap(), "negative");
    let marked = base
        .with_plugin(enrich("first"))
        .with_plugin(enrich("second"));
    assert_eq!(
        marked(-2).unwrap_err().domain().unwrap(),
        "negative:first:second"
    );
    let skipped = plugin().on_output(|_: i32| -> i32 { panic!("skipped output") });
    assert_eq!(
        base.with_plugin(skipped)(-2).unwrap_err().domain().unwrap(),
        "negative"
    );
    let never =
        plugin().on_error(|_: String| -> Result<i32, String> { panic!("already recovered") });
    let changed = base
        .with_plugin(enrich("seen"))
        .with_plugin(recover)
        .with_plugin(never)
        .with_plugin(plugin().on_output(|v: i32| v + 1));
    assert_eq!(changed(-2).unwrap(), 201);
    assert_eq!(changed.as_async()(-2).await.unwrap(), 201);
    let flow = pipe(base)
        .with_plugin(enrich("seen"))
        .with_plugin(plugin().recover(|e: String| {
            assert_eq!(e, "zero:seen");
            23
        }));
    assert_eq!(flow(0).unwrap(), 23);
    assert_eq!(flow.as_async()(0).await.unwrap(), 23);
}

#[tokio::test]
async fn numeric_chain_supports_first_middle_outer_and_temporary_transformations() {
    let add = step(|n: i32| n + 1).named("add");
    let double = step(|n: i32| n * 2).named("double");
    let subtract = step(|n: i32| n - 3).named("subtract");
    let flow = pipe(add.clone())
        .then(double.clone())
        .then(subtract.clone());
    assert_eq!(flow(4).unwrap(), 7);
    let raw = pipe(step(|n: i32| n + 1))
        .then(step(|n: i32| n * 2))
        .then(step(|n: i32| n - 3));
    assert_eq!(raw(4).unwrap(), 7);
    let mixed = pipe(add).then(double.as_async()).then(subtract);
    assert_eq!(mixed(6).await.unwrap(), 11);
    let before = plugin().on_input(|n: i32| n + 1);
    let after = plugin().on_output(|n: i32| n + 5);
    let inside = plugin().on_output(|n: i32| n + 11);
    assert_eq!(flow.with_plugin(before.clone())(4).unwrap(), 9);
    assert_eq!(
        flow.with_plugin(plugin().on_input(|n: i32| n * 2))(4).unwrap(),
        15
    );
    assert_eq!(
        flow.steps().last().previous().with_plugin(inside.clone())(4).unwrap(),
        18
    );
    let twice = plugin().on_output(|n: i32| n * 2);
    assert_eq!(
        flow.steps().last().previous().with_plugin(twice)(4).unwrap(),
        17
    );
    assert_eq!(flow.with_plugin(after.clone())(4).unwrap(), 12);
    assert_eq!(
        flow.with_plugin(plugin().on_output(|n: i32| n + 7))(4).unwrap(),
        14
    );
    assert_eq!(
        flow.with_plugin(plugin().on_output(|n: i32| -n))(4).unwrap(),
        -7
    );
    let derived = flow
        .with_plugin(before)
        .with_plugin(after.clone())
        .steps()
        .last()
        .previous()
        .with_plugin(inside);
    let triple = plugin().on_output(|v: i32| v * 3);
    assert_eq!(derived.with_plugin(triple)(4).unwrap(), 75);
    assert_eq!(derived(4).unwrap(), 25);
    assert_eq!(flow(4).unwrap(), 7);
    assert_eq!(mixed.with_plugin(after)(-2).await.unwrap(), 0);
}

#[test]
fn nested_targeting_within_an_existing_pipeline_does_not_mutate_siblings() {
    for mask in 0..16 {
        let build = |index: usize, label: &str, f: fn(i32) -> i32| {
            let node = step(f);
            if mask & (1 << index) == 0 {
                node.named(label)
            } else {
                node
            }
        };
        let pre = build(0, "pre", |n| n);
        let first = build(1, "first", |n| n + 1);
        let second = build(2, "second", |n| n * 2);
        let end = build(3, "end", |n| n - 3);
        let inner = pipe(first).then(second);
        let outer = pipe(pre).then(inner.clone()).then(end);
        assert_eq!(outer(4).unwrap(), 7);
        let edited = outer.steps().last().previous().edit(|node| {
            node.steps()
                .last()
                .previous()
                .with_plugin(plugin().on_output(|n: i32| n + 4))
        });
        assert_eq!(edited(4).unwrap(), 15);
        assert_eq!(inner(4).unwrap(), 10);
        assert_eq!(
            outer.with_plugin(plugin().on_input(|n: i32| n + 2))(4).unwrap(),
            11
        );
        assert_eq!(
            outer.with_plugin(plugin().on_output(|n: i32| n - 5))(4).unwrap(),
            2
        );
        assert_eq!(
            outer.with_plugin(plugin().on_output(|n: i32| n * 2))(4).unwrap(),
            14
        );
        assert_eq!(outer(4).unwrap(), 7);
    }
    let triple = pipe(step(|n: i32| n + 1)).then(step(|n: i32| n * 3));
    let finish = |n: i32| n - 3;
    assert_eq!(pipe(triple.clone()).then(step(finish))(4).unwrap(), 12);
    let marked = triple
        .steps()
        .last()
        .previous()
        .with_plugin(plugin().on_output(|n: i32| n + 4));
    let all = pipe(step(|n: i32| n + 2))
        .then(marked)
        .then(step(finish))
        .with_plugin(plugin().on_output(|n: i32| n * 2));
    assert_eq!(all(4).unwrap(), 60);
}

#[test]
fn parse_validate_price_and_audit_runs_only_on_success() {
    let parse = try_step(|s: String| serde_json::from_str::<Value>(&s)).named("parse");
    let validate = try_step(|order: Value| {
        if order["quantity"].as_u64().is_some_and(|q| q > 0) {
            Ok(order)
        } else {
            Err("invalid quantity")
        }
    })
    .named("validate");
    let price = step(|mut order: Value| {
        order["total"] = json!(order["quantity"].as_u64().unwrap() * 7);
        order
    })
    .named("price");
    let trace = Arc::new(Mutex::new(Vec::new()));
    let seen = trace.clone();
    let audit = plugin().on_output_with(move |order: Value, ctx: &Context<String>| {
        seen.lock().unwrap().push(ctx.state().clone());
        order
    });
    let unit = pipe(parse).then(validate).then(price).with_plugin(audit);
    let ctx = Context::with_capture("fixture".to_string(), Capture::All);
    let result = unit
        .run_with(&ctx, r#"{"quantity":3,"sku":"A"}"#.into())
        .unwrap();
    assert_eq!(result, json!({"quantity":3,"sku":"A","total":21}));
    for bad in ["0", "-1", "1.5", "null"] {
        let input = format!(r#"{{"quantity":{bad},"sku":"A"}}"#);
        let error = unit.run_with(&ctx, input).unwrap_err();
        assert!(matches!(
            error.domain(),
            Some(Either::Left(Either::Right("invalid quantity")))
        ));
    }
    assert_eq!(*trace.lock().unwrap(), ["fixture"]);
}

#[test]
fn targeted_json_recovery_keeps_the_property_argument() {
    let parse = try_step(|s: String| serde_json::from_str::<Value>(&s));
    let valid = r#"{"name":"Alice","age":30}"#;
    let missing = r#"{"name":"Alice","age":30"#;
    let raw = pipe(parse.clone());
    assert_eq!(raw(valid.into()).unwrap(), json!({"name":"Alice","age":30}));
    assert!(raw(missing.into()).is_err());
    let flow = pipe(parse)
        .steps()
        .last()
        .with_plugin(plugin().recover(|_: serde_json::Error| json!({"error":"Invalid JSON"})));
    for (source, key, expected) in [
        (valid, "name", true),
        (valid, "age", true),
        (valid, "email", false),
        (missing, "name", false),
        (missing, "error", true),
    ] {
        let ctx = Context::new(key);
        let has = step_with(|v: Value, ctx: &Context<&'static str>| v.get(*ctx.state()).is_some());
        assert_eq!(
            flow.clone()
                .then(has)
                .run_with(&ctx, source.into())
                .unwrap(),
            expected
        );
    }
}
