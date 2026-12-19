use convee::{Store, prelude::*};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};

#[derive(Debug)]
struct Counted(Arc<AtomicUsize>);

impl Clone for Counted {
    fn clone(&self) -> Self {
        self.0.fetch_add(1, Ordering::SeqCst);
        Self(self.0.clone())
    }
}

#[tokio::test]
async fn direct_calls_skip_private_history_but_caller_owned_contexts_keep_it() {
    let echo = step(std::convert::identity::<Counted>);
    let deferred = async_step(|v: Counted| async move { Ok::<_, ()>(v) });
    let value = echo(Counted(Arc::default())).unwrap();
    let value = echo.run(value).unwrap();
    let value = deferred(value).await.unwrap();
    let value = deferred.run(value).await.unwrap();
    assert_eq!(value.0.load(Ordering::SeqCst), 0);

    let caller = Context::with_capture((), Capture::All);
    let value = echo.run_with(&caller, value).unwrap();
    assert_eq!(value.0.load(Ordering::SeqCst), 2);
    let saved = caller.previous().unwrap();
    assert!(saved.input::<Counted>().is_some());
    assert!(saved.output::<Counted>().is_some());

    let observer = echo.with_plugin(plugin().on_output_with(|v: Counted, ctx: &Context| {
        assert!(ctx.current().input::<Counted>().is_some());
        assert!(ctx.current().output::<Counted>().is_some());
        v
    }));
    let value = observer(value).unwrap();
    assert_eq!(value.0.load(Ordering::SeqCst), 5);
}

#[tokio::test]
async fn fresh_pipelines_and_batches_preserve_history_reachable_from_children() {
    let saved = Arc::new(Mutex::new(None));
    let child = {
        let saved = saved.clone();
        step_with(move |n: u32, ctx: &Context| {
            *saved.lock().unwrap() = Some(ctx.clone());
            n + 1
        })
    };
    let flow = pipe(child.clone()).then(step(|v: u32| v * 2));
    assert_eq!(flow(3).unwrap(), 8);
    let first = saved.lock().unwrap().take().unwrap();
    assert_eq!(first.output_of(&child).as_deref(), Some(&4));
    assert_eq!(first.output_of(&flow).as_deref(), Some(&8));
    assert_eq!(first.previous().unwrap().frame.step, flow.id());

    let batch = concurrent(child.clone())
        .supervision(false)
        .split(|group, n| group.job(n))
        .join(|v| v * 3);
    assert_eq!(batch(4).await.unwrap(), 15);
    let second = saved.lock().unwrap().take().unwrap();
    assert_ne!(first.run_id(), second.run_id());
    assert_eq!(second.output_of(&child).as_deref(), Some(&5));
    assert_eq!(second.output_of(&batch).as_deref(), Some(&15));
    assert_eq!(second.previous().unwrap().frame.step, batch.id());
}

#[tokio::test]
async fn isolated_steps_copy_only_the_payloads_selected_for_history() {
    let direct = step(std::convert::identity::<Counted>);
    let deferred = async_step(|v: Counted| async move { Ok::<_, ()>(v) });
    for (level, copies) in [(Capture::None, 0), (Capture::Outputs, 1), (Capture::All, 2)] {
        let ctx = Context::with_capture((), level);
        let value = Counted(Arc::default());
        let out = direct.run_with(&ctx, value).unwrap();
        assert_eq!(out.0.load(Ordering::SeqCst), copies);
        let last = ctx.previous().unwrap();
        assert_eq!(last.input::<Counted>().is_some(), level == Capture::All);
        assert_eq!(last.output::<Counted>().is_some(), level != Capture::None);
        let out = deferred.run_with(&ctx, out).await.unwrap();
        assert_eq!(out.0.load(Ordering::SeqCst), 2 * copies);
        assert_eq!(ctx.previous().unwrap().frame.step, deferred.id());
    }
}

#[tokio::test]
async fn callback_modes_preserve_values_and_failures_with_the_same_signature() {
    let ctx = Context::with_capture(3u32, Capture::All);
    let increment = |v: u8| v.checked_add(1).ok_or("overflow");
    let sync = try_step(increment);
    let deferred = async_step(move |v| std::future::ready(increment(v)));
    let contextual = try_step_with(move |v, c: &Context<u32>| {
        assert_eq!(c.state(), &3);
        increment(v)
    });
    let owned = async_step_with(move |v, c: Context<u32>| async move {
        assert_eq!(c.state(), &3);
        increment(v)
    });
    for input in [1, u8::MAX] {
        for result in [
            sync.run_with(&ctx, input),
            deferred.run_with(&ctx, input).await,
            contextual.run_with(&ctx, input),
            owned.run_with(&ctx, input).await,
        ] {
            assert_eq!(result.map_err(|e| *e.domain().unwrap()), increment(input));
        }
    }
}

#[test]
fn nested_pipeline_snapshots_respect_both_outer_hooks_and_child_views() {
    let inner = step_with(|n: Counted, ctx: &Context| {
        assert!(ctx.current().input::<Counted>().is_some());
        n
    });
    let outer = pipe(pipe(inner)).then(step(std::convert::identity::<Counted>));
    let ctx = Context::with_capture((), Capture::None);
    let value = outer.run_with(&ctx, Counted(Arc::default())).unwrap();
    // The child needs one live input. Its output becomes unique on scope exit,
    // so the following by-value step can take it without a snapshot copy.
    assert_eq!(value.0.load(Ordering::SeqCst), 1);
    let observed = outer.with_plugin(plugin().on_output_with(|v: Counted, c: &Context| {
        let live = c.current();
        assert!(live.input::<Counted>().is_some());
        assert!(live.output::<Counted>().is_some());
        v
    }));
    let value = observed.run_with(&ctx, value).unwrap();
    // The parent and child share their input. One copy feeds the owned body,
    // one the owned hook, and one the caller while the parent retains its output.
    assert_eq!(value.0.load(Ordering::SeqCst), 4);
    assert!(ctx.previous().unwrap().output::<Counted>().is_none());
}

#[tokio::test]
async fn batch_split_can_consume_the_original_payload() {
    let batch = concurrent(step(std::convert::identity::<Counted>))
        .supervision(false)
        .split(|group, v| group.job(v))
        .join_values();
    let ctx = Context::with_capture((), Capture::None);
    let value = batch.run_with(&ctx, Counted(Arc::default())).await.unwrap();
    assert_eq!(value.0.load(Ordering::SeqCst), 0);
}

#[test]
fn live_observers_see_effective_payloads_even_without_history() {
    let ctx = Context::with_capture((), Capture::None);
    let inspect = step_with(|v: u8, c: &Context| {
        assert_eq!(c.current().input::<u8>(), Some(&v));
        v + 1
    });
    assert_eq!(inspect.run_with(&ctx, 4).unwrap(), 5);

    let recover = try_step(|_: u8| Err::<u8, _>("invalid")).with_plugin(plugin().on_error_with(
        |_: &str, v: &u8, c: &Context| {
            assert_eq!(c.current().input::<u8>(), Some(v));
            Ok::<_, ()>(*v + 1)
        },
    ));
    assert_eq!(recover.run_with(&ctx, 8).unwrap(), 9);

    let transform =
        step(|v: u8| v + 1).with_plugin(plugin().on_output_with(|v: u8, c: &Context| {
            let live = c.current();
            assert_eq!(live.input::<u8>(), Some(&10));
            assert_eq!(live.output::<u8>(), Some(&v));
            v * 2
        }));
    assert_eq!(transform.run_with(&ctx, 10).unwrap(), 22);
    for saved in ctx.all().into_iter().chain(ctx.plugins()) {
        assert!(saved.input::<u8>().is_none());
        assert!(saved.output::<u8>().is_none());
    }
}

#[test]
fn borrowed_store_keys_match_owned_names_and_types() {
    let store = Store::default();
    for key in ["", "Å🌟", "a\0b", &"counter".repeat(1000)] {
        store.set(key.to_string(), 17u32);
        store.set(Arc::<str>::from(key), 27u16);
        let owned = key.to_string();
        assert!(store.contains_key::<u16>(&owned));
        assert_eq!(store.get::<u32>(&owned).as_deref(), Some(&17));
        assert_eq!(store.remove::<u32>(&owned).as_deref(), Some(&17));
        assert!(!store.contains_key::<u32>(key));
        assert_eq!(store.remove::<u16>(key).as_deref(), Some(&27));
    }
    assert!(store.is_empty());
}

#[test]
fn keyed_state_is_separate_by_type_id_and_name() {
    let values = Store::default();
    assert!(values.is_empty());
    assert_eq!(values.set("counter", 7u32), None);
    assert_eq!(values.get::<u16>("counter"), None);
    assert_eq!(values.set("counter", 9u32).as_deref(), Some(&7));
    assert_eq!(values.get::<u32>("counter").as_deref(), Some(&9));
    let copy = values.clone();
    let get = || copy.get_or_init("counter", || 0u16);
    assert_eq!(get().as_ref(), &0);
    assert!(Arc::ptr_eq(&get(), &get()));
    assert_eq!(values.len(), 2);
    assert_eq!(copy.remove::<u16>("counter").as_deref(), Some(&0));
    assert!(values.remove::<u16>("counter").is_none());
    values.clear();
    assert!(copy.is_empty());
}

#[test]
fn racing_initializers_never_overwrite_a_winner() {
    let store = Store::default();
    let barrier = std::sync::Barrier::new(4);
    std::thread::scope(|scope| {
        let workers = (0..4)
            .map(|i| {
                scope.spawn({
                    let shared = &store;
                    let ready = &barrier;
                    move || {
                        shared.get_or_init("value", || {
                            ready.wait();
                            i
                        })
                    }
                })
            })
            .collect::<Vec<_>>();
        let chosen = workers
            .into_iter()
            .map(|w| w.join().unwrap())
            .collect::<Vec<_>>();
        assert!(chosen.iter().all(|v| Arc::ptr_eq(v, &chosen[0])));
    });
}

#[tokio::test]
async fn overlapping_invocations_keep_frames_and_private_state_separate() {
    let saved = Arc::new(Mutex::new(vec![]));
    let callbacks = saved.clone();
    let barrier = Arc::new(tokio::sync::Barrier::new(10));
    let audit = plugin()
        .named("audit")
        .async_input(move |n: u32, c: Context| {
            let (wait, views) = (barrier.clone(), callbacks.clone());
            async move {
                let frame = c.try_current().unwrap();
                assert_eq!(frame.input::<u32>(), Some(&n));
                c.invocation().set("number", n);
                c.local()
                    .get_or_init("visits", AtomicUsize::default)
                    .fetch_add(1, Ordering::Relaxed);
                wait.wait().await;
                assert_eq!(c.current().input::<u32>(), Some(&n));
                views.lock().unwrap().push(c);
                Ok::<_, ()>(n)
            }
        })
        .try_finally(|c: Context| {
            let value = *c.invocation().get::<u32>("number").unwrap();
            assert_eq!(c.current().output::<u32>(), Some(&(value + 1)));
            Ok::<_, ()>(())
        });
    let inc = step(|n: u32| n + 1)
        .named("inc")
        .as_async()
        .with_plugin(audit);
    let parent = Context::with_capture((), Capture::None);
    assert!(parent.try_current().is_none());
    let results = futures::future::join_all((0..10).map(|i| inc.run_with(&parent, i))).await;
    assert_eq!(
        results.into_iter().map(Result::unwrap).collect::<Vec<_>>(),
        (1..=10).collect::<Vec<u32>>()
    );
    let frames = saved.lock().unwrap();
    let ids = frames
        .iter()
        .map(|c| c.current().frame.invocation_id)
        .collect::<std::collections::HashSet<_>>();
    assert_eq!(ids.len(), 10);
    for c in frames.iter() {
        assert!(c.try_current().is_none());
        assert!(c.current().input::<u32>().is_none());
        assert!(c.invocation().is_empty());
    }
    assert_eq!(
        parent
            .plugin_state("audit")
            .get::<AtomicUsize>("visits")
            .unwrap()
            .load(Ordering::Relaxed),
        10
    );
    assert!(parent.step_state("audit").is_empty());
    assert!(parent.previous().unwrap().output::<u32>().is_none());
    assert_eq!(parent.all().len(), 1);
}

#[test]
fn child_roots_receive_only_explicit_state_and_parent_cancellation() {
    let root = Context::new(7u8);
    let child = root.fork("document", Capture::All);
    child.local().set("child", 42);
    assert!(root.local().is_empty());
    assert_ne!(child.run_id(), root.run_id());
    assert_eq!(child.root_run_id(), root.run_id());
    assert_eq!(*child.state(), "document");
    root.cancellation().cancel();
    assert!(child.check_cancelled().is_err());
}

#[test]
fn retained_views_and_abandoned_calls_release_payloads() {
    use futures::FutureExt;
    let shared = Arc::new(());
    let ctx = Context::with_capture((), Capture::None);
    let views = Arc::new(Mutex::new(None));
    let out = views.clone();
    let pending = async_step(|v: Arc<()>| async move { Ok::<_, ()>(v) }).with_plugin(
        plugin().async_input(move |v: Arc<()>, c: Context| {
            c.invocation().set("resource", v.clone());
            *out.lock().unwrap() = Some(c);
            async move {
                std::future::pending::<()>().await;
                Ok::<_, ()>(v)
            }
        }),
    );
    assert!(
        pending
            .run_with(&ctx, shared.clone())
            .now_or_never()
            .is_none()
    );
    let saved = views.lock().unwrap();
    let view = saved.as_ref().unwrap();
    assert!(view.try_current().is_none());
    assert!(view.invocation().is_empty());
    assert_eq!(Arc::strong_count(&shared), 1);
}

#[test]
fn typed_output_distinguishes_missing_unretained_mismatched_and_saved_values() {
    let echo = step(|v: u16| v).named("answer");
    let empty = Context::with_capture((), Capture::None);
    let retained = Context::with_capture((), Capture::Outputs);
    assert_eq!(empty.output_of(&echo), None);
    assert_eq!(echo.run_with(&empty, 7).unwrap(), 7);
    assert_eq!(empty.output_of(&echo), None);
    let other = step(|v: u16| v.to_string()).named("answer");
    other.run_with(&retained, 8).unwrap();
    assert_eq!(retained.output_of(&echo), None);
    echo.run_with(&retained, 9).unwrap();
    assert_eq!(retained.output_of(&echo).as_deref(), Some(&9));
}

#[tokio::test]
async fn contextual_closures_compose_with_non_clone_application_state() {
    struct State(AtomicUsize);
    let ctx = Context::new(State(AtomicUsize::new(0)));
    let add = step_with(|n: u16, c: &Context<State>| {
        c.state().0.fetch_add(1, Ordering::Relaxed);
        n + 1
    })
    .named("add");
    let valid = try_step_with(|n: u16, c: &Context<State>| {
        assert_eq!(c.previous().unwrap().frame.step.as_ref(), "add");
        if n > 5 { Err("too big") } else { Ok(n) }
    });
    let run = async_step_with(|n: u16, c: Context<State>| async move {
        tokio::task::yield_now().await;
        c.local().set("last", n);
        Ok::<_, ()>(format!("{n}"))
    })
    .named("format");
    let flow = pipe(add.clone()).then(valid).then(run);
    assert_eq!(flow.run_with(&ctx, 2).await.unwrap(), "3");
    assert_eq!(
        flow.run_with(&ctx, 6).await.unwrap_err().domain(),
        Some(&Either::Left(Either::Right("too big")))
    );
    assert_eq!(ctx.state().0.load(Ordering::Relaxed), 2);
    assert_eq!(
        ctx.step_state("format").get::<u16>("last").as_deref(),
        Some(&3)
    );
    assert_eq!(ctx.output_of(&add).as_deref(), Some(&7));
    let plain = step_with(|n: i32, ctx: &Context| {
        assert!(ctx.try_current().is_some());
        n + 1
    });
    assert_eq!(pipe(plain.clone()).then(plain)(1).unwrap(), 3);
}

#[test]
fn a_recovered_panic_remains_visible_until_the_capture_boundary() {
    use std::convert::Infallible;

    let recover = plugin().named("recover-hook").on_failure(
        |error: ConveeError<Infallible>, _: &u8| -> Outcome<u8, Infallible> {
            assert_eq!(error.code(), "RT_PANIC");
            Ok(17)
        },
    );
    let observe = plugin()
        .named("observe")
        .on_output_with(|value: u8, ctx: &Context| {
            let error = ctx.current().error.unwrap();
            assert!(error.contains("RT_PANIC"));
            assert!(error.contains("body exploded"));
            value
        });
    let unit = step(|_: u8| -> u8 { panic!("body exploded") })
        .named("recover")
        .with_plugin(recover)
        .with_plugin(observe);

    for policy in [Capture::All, Capture::Outputs, Capture::None] {
        let ctx = Context::with_capture((), policy);
        assert_eq!(unit.run_with(&ctx, 1).unwrap(), 17);
        for saved in [
            ctx.get("recover").unwrap(),
            ctx.plugin("recover-hook").unwrap(),
            ctx.plugin("observe").unwrap(),
        ] {
            assert_eq!(saved.error.is_some(), policy == Capture::All);
            if let Some(message) = saved.error {
                assert!(message.contains("body exploded"));
            }
        }
    }
}

#[test]
fn hook_history_records_its_own_failure_without_leaking_it_to_sibling_finalizers() {
    let reject = plugin().named("guard").try_input(|_: u8| Err("blocked"));
    let release = plugin()
        .named("release")
        .try_finally(|_: Context| Err("release failed"));
    let observe = plugin().named("observe").on_finally_with(|ctx: &Context| {
        let message = ctx.current().error.unwrap();
        assert!(message.contains("blocked"));
        assert!(!message.contains("release failed"));
    });
    let unit = step(|v: u8| v)
        .with_plugin(reject)
        .with_plugin(release)
        .with_plugin(observe);
    for policy in [Capture::All, Capture::Outputs, Capture::None] {
        let ctx = Context::with_capture((), policy);
        let failure = unit.run_with(&ctx, 1).unwrap_err();
        assert_eq!(failure.code(), "RT_000");
        assert_eq!(failure.cleanup.len(), 1);
        for (hook, reason) in [
            ("guard", "blocked"),
            ("release", "release failed"),
            ("observe", "blocked"),
        ] {
            let saved = ctx.plugin(hook).unwrap();
            assert_eq!(saved.error.is_some(), policy == Capture::All);
            if let Some(message) = saved.error {
                assert!(message.contains(reason));
            }
        }
    }

    let ctx = Context::with_capture((), Capture::All);
    let report = plugin().named("report").on_output(|_: u8| -> u8 {
        panic!("report unavailable");
    });
    let failure = step(|v: u8| v)
        .with_plugin(report)
        .run_with(&ctx, 1)
        .unwrap_err();
    assert_eq!(failure.code(), "RT_PANIC");
    let saved = ctx.plugin("report").unwrap();
    assert_eq!(saved.frame.phase, Phase::Output);
    assert!(saved.error.unwrap().contains("report unavailable"));
}

#[test]
fn borrowed_builders_keep_the_plain_types_and_return_shared_versions_on_request() {
    let readers = step_ref(|v: &Counted| v.0.load(Ordering::SeqCst))
        .with_plugin(plugin().inspect_input(|_: &Counted| {}))
        .with_plugin(plugin().inspect_output(|n: &usize| assert_eq!(*n, 0)));
    let shared = Arc::new(Counted(Arc::default()));
    let ctx = Context::with_capture((), Capture::All);
    let result = readers.run_shared_with(&ctx, shared.clone()).unwrap();
    assert_eq!(*result, 0);
    assert!(Arc::ptr_eq(&result, &ctx.output_of(&readers).unwrap()));
    assert_eq!(shared.0.load(Ordering::SeqCst), 0);

    let edit = step_mut(|s: &mut String| s.push('b'))
        .named("append")
        .with_plugin(plugin().edit_input(|s: &mut String| s.push('a')))
        .with_plugin(plugin().edit_output(|s: &mut String| s.push('c')));
    let original = Arc::new(String::from("z"));
    let saved = edit.run_shared_with(&ctx, original.clone()).unwrap();
    assert_eq!(original.as_str(), "z");
    assert_eq!(saved.as_str(), "zabc");
    assert!(Arc::ptr_eq(&saved, &ctx.output_of(&edit).unwrap()));
    let length = try_step_ref(|s: &String| Ok::<_, ()>(s.len()));
    assert_eq!(*length.run_shared(saved).unwrap(), 4);
    assert_eq!(*length.run_shared(String::from("abc")).unwrap(), 3);
    assert_eq!(pipe(edit).then(length)(String::new()).unwrap(), 3);
}

#[test]
fn borrowed_editors_release_unique_values_and_protect_recovery() {
    let mutate = try_step_mut(|v: &mut Vec<u8>| {
        v.push(9);
        if v[0] == 0 { Err("bad") } else { Ok(()) }
    });
    let unique = Arc::new(Vec::from([1u8, 2]));
    let mark = Arc::as_ptr(&unique);
    let edited = mutate.run_shared(unique).unwrap();
    assert_eq!(mark, Arc::as_ptr(&edited));
    assert_eq!(edited.as_slice(), [1, 2, 9]);
    assert_eq!(mutate(vec![0]).unwrap_err().domain(), Some(&"bad"));
    let recover = mutate.with_plugin(plugin().on_error_with_input(|e: &str, v: &Vec<u8>| {
        assert_eq!(e, "bad");
        Ok::<_, ()>(v.clone())
    }));
    assert_eq!(recover(vec![0, 4]).unwrap(), [0, 4]);
    let read = try_step_ref(|s: &String| s.parse::<u8>());
    assert!(read(String::new()).unwrap_err().domain().is_some());
}

#[test]
fn borrowed_builder_hooks_detach_only_for_observable_versions() {
    let edit = plugin()
        .edit_input(|_: &mut Counted| {})
        .edit_output(|_: &mut usize| {});
    let unit = step_ref(|n: &Counted| n.0.load(Ordering::SeqCst))
        .with_plugin(edit)
        .with_plugin(plugin().inspect_input(|_: &Counted| {}));
    for (mode, copies) in [(Capture::None, 0), (Capture::Outputs, 0), (Capture::All, 1)] {
        let ctx = Context::with_capture((), mode);
        let input = Counted(Arc::default());
        let counter = input.0.clone();
        assert_eq!(unit.run_with(&ctx, input).unwrap(), copies);
        assert_eq!(counter.load(Ordering::SeqCst), copies);
    }
}

#[test]
fn owned_and_borrowed_variants_interoperate_with_identical_signatures() {
    let owned = step(|x: u32| x + 1);
    let read = step_ref(|x: &u32| x + 1);
    let edit = step_mut(|x: &mut u32| *x += 1);
    let checked = try_step(|x: u32| x.checked_add(1).ok_or("overflow"));
    let checked_read = try_step_ref(|x: &u32| x.checked_add(1).ok_or("overflow"));
    let checked_edit = try_step_mut(|x: &mut u32| {
        *x = x.checked_add(1).ok_or("overflow")?;
        Ok(())
    });
    for f in [owned, read, edit] {
        let copy = f.clone();
        assert_eq!(copy.id(), f.id());
        assert_eq!(copy(9).unwrap(), 10);
        assert_eq!(f.run_with(&Context::new(()), 2).unwrap(), 3);
    }
    for f in [checked, checked_read, checked_edit] {
        let copy = f.clone();
        assert_eq!(copy(u32::MAX).unwrap_err().domain(), Some(&"overflow"));
        assert_eq!(copy(0).unwrap(), 1);
    }
}
