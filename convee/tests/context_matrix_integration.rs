//! Seeded workflow examples, stable metadata and isolation across owner scopes.
use convee::prelude::*;
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Request {
    id: i32,
    audit: Mutex<Vec<String>>,
}

impl Request {
    fn record(&self, message: String) {
        self.audit.lock().unwrap().push(message);
    }
}

#[test]
fn context_scenarios_record_only_the_seeded_run_and_selected_plugin() {
    let base = step_with(|(x, y): (i32, i32), ctx: &Context<Request>| {
        ctx.state().record(format!("step:{x}:{y}"));
        ctx.local().set("total", x + y);
        ctx.state().id + x + y
    });
    let policy = |name: &'static str| {
        plugin()
            .named(name)
            .on_output_with(move |v: i32, ctx: &Context<Request>| {
                ctx.state().record(format!("plugin:{name}"));
                ctx.local().set("mode", name);
                if name == "double" { v * 2 } else { v + 2 }
            })
    };
    let scenarios = [
        (Capture::None, 1, (-5, 0), None, -4),
        (Capture::Outputs, 5, (3, 2), None, 10),
        (Capture::All, 10, (4, 2), None, 16),
        (Capture::Outputs, 5, (1, 0), Some("plus-two"), 8),
        (Capture::All, 25, (2, 2), Some("double"), 58),
        (Capture::Outputs, 1, (5, 2), None, 8),
        (Capture::Outputs, 25, (5, 2), None, 32),
    ];
    for (level, id, (x, y), modification, expected) in scenarios {
        let seed = format!("seed:{id}");
        let state = Request {
            id,
            audit: Mutex::new(vec![seed.clone()]),
        };
        let ctx = Context::with_capture(state, level);
        assert!(ctx.all().is_empty() && ctx.previous().is_none());
        assert!(ctx.get("unknown").is_none() && ctx.plugin("unknown").is_none());
        let mut audit = vec![seed, format!("step:{x}:{y}")];
        let result = match modification {
            Some(name) => {
                let n = base
                    .with_plugin(policy(name))
                    .run_with(&ctx, (x, y))
                    .unwrap();
                audit.push(format!("plugin:{name}"));
                assert_eq!(ctx.plugin(name).unwrap().frame.phase, Phase::Output);
                assert_eq!(
                    ctx.plugin_state(name).get::<&str>("mode").as_deref(),
                    Some(&name)
                );
                n
            }
            None => base.run_with(&ctx, (x, y)).unwrap(),
        };
        assert_eq!(result, expected);
        assert_eq!(*ctx.state().audit.lock().unwrap(), audit);
        assert_eq!(ctx.plugins().len(), usize::from(modification.is_some()));
        assert_eq!(
            ctx.step_state(base.id()).get::<i32>("total").as_deref(),
            Some(&(x + y))
        );
        let saved = ctx.get(&base.id()).unwrap();
        assert_eq!(
            saved.input::<(i32, i32)>().copied(),
            (level == Capture::All).then_some((x, y))
        );
        assert_eq!(
            saved.output::<i32>().copied(),
            (level != Capture::None).then_some(expected)
        );
        assert_eq!(saved.frame, ctx.previous().unwrap().frame);
    }
    assert!(base.plugins().is_empty());
}

#[test]
fn repeated_plugin_id_shares_state_without_redirecting_active_frames() {
    let watched = plugin()
        .named("watch")
        .on_output_with(|v: i32, ctx: &Context| {
            let frame = ctx.try_current().unwrap().frame;
            ctx.local()
                .get_or_init("owners", Mutex::<Vec<String>>::default)
                .lock()
                .unwrap()
                .push(frame.step.to_string());
            v + 1
        });
    let a = step(|v: i32| v).named("alpha").with_plugin(watched.clone());
    let b = step(|v: i32| v * 2).named("beta").with_plugin(watched);
    let flow = pipe(a).then(b);
    let ctx = Context::with_capture((), Capture::All);
    assert_eq!(flow.run_with(&ctx, 3).unwrap(), 9);
    let owners = ctx
        .plugin_state("watch")
        .get::<Mutex<Vec<String>>>("owners")
        .unwrap();
    assert_eq!(*owners.lock().unwrap(), ["alpha", "beta"]);
    assert_eq!(ctx.plugin("watch").unwrap().frame.step.as_ref(), "beta");
    assert!(ctx.step_state("watch").is_empty());
    assert_eq!(ctx.plugins().len(), 1);
}

#[test]
fn three_nested_pipelines_share_seeded_history_in_child_completion_order() {
    let stage = |name: &'static str, op: fn(i32) -> i32| {
        step_with(move |x, ctx: &Context<Request>| {
            ctx.state().record(name.into());
            op(x)
        })
    };
    let inner = pipe(stage("inner-a", |x| x + 1))
        .then(stage("inner-b", |x| x * 2))
        .named("inner");
    let middle = pipe(stage("middle-a", |x| x)).then(inner).named("middle");
    let outer = pipe(stage("outer-a", |x| x + 2))
        .then(middle)
        .then(stage("outer-b", |x| x - 3))
        .named("outer");
    let ctx = Context::with_capture(Request::default(), Capture::All);
    assert_eq!(outer.run_with(&ctx, 2).unwrap(), 7);
    assert_eq!(
        *ctx.state().audit.lock().unwrap(),
        ["outer-a", "middle-a", "inner-a", "inner-b", "outer-b"]
    );
    for (name, result) in [("inner", 10), ("middle", 10), ("outer", 7)] {
        assert_eq!(ctx.get(name).unwrap().output::<i32>(), Some(&result));
    }
}

#[test]
fn typed_orders_share_request_metadata_between_independent_steps() {
    #[derive(Clone)]
    struct Order {
        id: &'static str,
        items: Vec<(u32, u32)>,
        premium: bool,
    }
    let ctx = Context::with_capture(
        Request {
            id: 42,
            ..Request::default()
        },
        Capture::All,
    );
    let build = step_with(|order: Order, c: &Context<Request>| {
        c.state().record(format!("build:{}", order.id));
        c.local().set("id", order.id);
        let total = order.items.into_iter().map(|(p, q)| p * q).sum::<u32>();
        (order.id, total, order.premium)
    });
    let id = build.id();
    let finalize = step_with(
        move |(key, subtotal, premium): (&'static str, u32, bool), c: &Context<Request>| {
            c.state().record(format!("finalize:{key}"));
            let last = c.step_state(id.clone()).get::<&str>("id").unwrap();
            let total = f64::from(subtotal) * if premium { 0.9 } else { 1.0 };
            (*last, total, format!("req-{}", c.state().id))
        },
    );
    let order = Order {
        id: "ord-1",
        items: vec![(10, 2), (5, 3)],
        premium: true,
    };
    let built = build.run_with(&ctx, order).unwrap();
    let charged = finalize.run_with(&ctx, built).unwrap();
    assert_eq!(built, ("ord-1", 35, true));
    assert_eq!(charged, ("ord-1", 31.5, "req-42".to_owned()));
    assert_eq!(ctx.output_of(&build).as_deref(), Some(&built));
    assert_eq!(ctx.output_of(&finalize).as_deref(), Some(&charged));
    assert_eq!(
        *ctx.state().audit.lock().unwrap(),
        ["build:ord-1", "finalize:ord-1"]
    );
    let other = Order {
        id: "order-1",
        items: vec![(10, 2), (5, 1)],
        premium: true,
    };
    assert_eq!(
        pipe(build).then(finalize).run_with(&ctx, other).unwrap().1,
        22.5
    );
}

#[test]
fn tuple_records_and_enum_inputs_compose_with_flat_and_nested_price_steps() {
    #[derive(Clone)]
    enum Key {
        Id(String),
        Slug(String),
    }
    let identify = step(|key: Key| match key {
        Key::Id(id) => format!("id:{id}"),
        Key::Slug(s) => format!("slug:{s}"),
    });
    assert_eq!(identify(Key::Id("123".into())).unwrap(), "id:123");
    assert_eq!(identify(Key::Slug("post".into())).unwrap(), "slug:post");
    #[derive(Clone)]
    struct Profile {
        name: String,
        id: String,
    }
    #[derive(Clone)]
    struct Preferences {
        theme: String,
        compact: bool,
    }
    let merge = step(|(profile, settings): (Profile, Preferences)| {
        (
            profile.id,
            format!("{}:{}:{}", profile.name, settings.theme, settings.compact),
        )
    });
    let profile = Profile {
        name: "Ada".into(),
        id: "u1".into(),
    };
    let prefs = Preferences {
        theme: "dark".into(),
        compact: true,
    };
    assert_eq!(
        merge((profile, prefs)).unwrap(),
        ("u1".into(), "Ada:dark:true".into())
    );

    let add = step(|(id, amount, fee): (String, f64, f64)| (id, amount + fee));
    let discount = step(|(id, n): (String, f64)| (id, n * 0.9));
    let flat = pipe(add.clone())
        .then(discount)
        .then(step(|(id, total): (String, f64)| {
            format!("order:{id}:total:{total}")
        }));
    assert_eq!(
        flat(("o-1".into(), 100., 10.)).unwrap(),
        "order:o-1:total:99"
    );
    let price = pipe(step(|(id, n): (String, f64)| (id, n * 1.1)))
        .then(step(|(id, n): (String, f64)| (id, n - 5.)));
    let nested = pipe(pipe(add))
        .then(price)
        .then(step(|(id, total): (String, f64)| {
            format!("receipt:{id}:{total}")
        }));
    assert_eq!(
        nested(("o-9".into(), 100., 10.)).unwrap(),
        "receipt:o-9:116.00000000000001"
    );
}

#[test]
fn builder_presence_and_runtime_metadata_are_separate_from_definitions() {
    let watch = plugin().named("observer").on_output(|n: i32| n + 1);
    assert_eq!(watch.id(), "observer");
    assert!(!watch.has_input() && watch.has_output() && !watch.has_error() && !watch.has_finally());
    let complete = watch
        .on_error(|e: i32| Err::<i32, _>(e))
        .on_input(|n: i32| n)
        .on_finally(|| {});
    let mut info = complete.info();
    assert_eq!(
        info.phases,
        [Phase::Input, Phase::Error, Phase::Output, Phase::Finally]
    );
    assert!(!info.supports(Phase::Run));
    for phase in info.phases.clone() {
        assert!(info.supports(phase));
    }
    info.id = Arc::from("changed");
    info.phases.clear();
    assert_eq!(complete.id(), "observer");
    assert_eq!(complete.info().phases.len(), 4);
}

#[test]
fn store_membership_and_snapshots_preserve_typed_identity() {
    let store = Context::new(()).step_state("checkout");
    assert!(store.entries::<u8>().is_empty());
    assert!(!store.contains_key::<Option<u8>>("total"));
    store.set("total", None::<u8>);
    assert!(store.contains_key::<Option<u8>>("total"));
    assert!(!store.contains_key::<u8>("total"));
    assert_eq!(*store.entries::<Option<u8>>()["total"], None);

    store.set("total", Mutex::new(5u8));
    store.set("fee", Mutex::new(1u8));
    let mut snapshot = store.entries::<Mutex<u8>>();
    let keys: Vec<&str> = snapshot.keys().map(AsRef::as_ref).collect();
    assert_eq!(keys, ["fee", "total"]);
    snapshot.remove("fee");
    assert!(store.contains_key::<Mutex<u8>>("fee"));
    *snapshot["total"].lock().unwrap() += 1;
    let previous = store.set("total", Mutex::new(0u8)).unwrap();
    assert!(Arc::ptr_eq(&snapshot["total"], &previous));
    assert_eq!(*store.entries::<Mutex<u8>>()["total"].lock().unwrap(), 0);
    store.clear();
    assert!(!store.contains_key::<Option<u8>>("total"));
    assert_eq!(*snapshot["total"].lock().unwrap(), 6);
}
