//! Run against the component built from examples/document by the interoperability job.
use convee::{prelude::*, wasm::component::Component};

#[tokio::test]
async fn component_exposes_independent_steps_and_a_whole_pipe() {
    let m = wasm(Component::file(
        "../../examples/document/generated/document.component.wasm",
    ));
    m.preload().await.unwrap();
    let exports = m.fresh();
    let norm = exports
        .unary::<String, String>("normalize")
        .with_plugin(plugin().on_output(|text: String| format!("{text} extra")));
    let count = exports.unary::<String, u32>("count-words");
    let input = "  Olá\t世界 🌍  ".to_owned();
    let words = pipe(norm).then(count);
    assert_eq!(words(input.clone()).await.unwrap(), 4);
    let combined = exports.unary::<String, u32>("summary");
    assert_eq!(combined(input).await.unwrap(), 3);
    let inc = exports.function::<(), (u32,)>("increment");
    assert_eq!(inc(()).await.unwrap(), (1,));
    assert_eq!(inc(()).await.unwrap(), (1,));
    let owner = m.persistent(Policy::default().reopen_on_use(true));
    owner.ready().await.unwrap();
    let inc = owner.function::<(), (u32,)>("increment");
    let divide = owner.fallible::<(u32, u32), u32, String>("divide");
    assert_eq!(inc(()).await.unwrap(), (1,));
    assert_eq!(divide((9, 3)).await.unwrap(), 3);
    assert_eq!(
        divide((9, 0)).await.unwrap_err().domain(),
        Some(&WasmError::Application("zero".into()))
    );
    assert_eq!(inc(()).await.unwrap(), (2,));
    let reverse = owner.unary::<Vec<u8>, Vec<u8>>("reverse");
    let saved = reverse(vec![0, 255, 12]).await.unwrap();
    assert_eq!(reverse(vec![42; 2_000_000]).await.unwrap().len(), 2_000_000);
    assert_eq!(saved, vec![12, 255, 0]);
    let trap = owner.function::<(), (u32,)>("trap");
    assert_eq!(
        trap(()).await.unwrap_err().domain().unwrap().code(),
        "WASM_TRAP"
    );
    assert_eq!(inc(()).await.unwrap(), (1,));
    owner.close().await.unwrap();
    assert_eq!(inc(()).await.unwrap(), (1,));
    owner.dispose().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn real_guest_executes_across_all_three_worker_plugin_scopes() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let component = wasm(Component::file(
        "../../examples/document/generated/document.component.wasm",
    ));
    component.preload().await.unwrap();
    let exports = component.fresh();
    let outer = Arc::new(AtomicUsize::new(0));
    let caller = Arc::new(AtomicUsize::new(0));
    let inside = Arc::new(AtomicUsize::new(0));
    let seen = inside.clone();
    let normalize = exports
        .unary::<String, String>("normalize")
        .with_plugin(plugin().on_output(move |text: String| {
            seen.fetch_add(1, Ordering::SeqCst);
            format!("{text} extra")
        }));
    let count = exports.unary::<String, u32>("count-words");
    let seen = caller.clone();
    let words = worker(pipe(normalize).then(count))
        .count(3)
        .with_plugin(plugin().on_output(move |n: u32| {
            seen.fetch_add(1, Ordering::SeqCst);
            n * 2
        }));
    let guest = exports.fallible::<(u32, u32), u32, String>("divide");
    let ratio = worker(guest).count(2);
    let pool = parallel((words, ratio))
        .collect()
        .split(|(w, r), docs: Vec<String>| {
            docs.into_iter()
                .enumerate()
                .map(|(i, text)| (w.job(text), r.job((12, i as u32))))
                .collect::<Vec<_>>()
        })
        .join(|rows| {
            rows.into_iter()
                .map(|(total, share)| {
                    let value = share.map_err(|failure| {
                        let task = failure.error.domain().unwrap().task_error().unwrap();
                        assert_eq!(task.domain(), Some(&WasmError::Application("zero".into())));
                        failure.path.clone()
                    });
                    (total.unwrap(), value)
                })
                .collect::<Vec<_>>()
        })
        .persistent(Policy::default().reopen_on_use(true));

    let seen = outer.clone();
    let run = pool.step().with_plugin(plugin().on_finally(move || {
        seen.fetch_add(1, Ordering::SeqCst);
    }));
    pool.ready().await.unwrap();
    let docs = vec!["  Olá mundo  ".into(), "海".into(), " ".into()];
    for call in 1..=3 {
        let outcome = run(docs.clone()).await.unwrap();
        assert_eq!(outcome, [(6, Err(vec![0, 1])), (4, Ok(12)), (2, Ok(6))]);
        assert_eq!(outer.load(Ordering::SeqCst), call);
        assert_eq!(inside.load(Ordering::SeqCst), call * docs.len());
        assert_eq!(caller.load(Ordering::SeqCst), call * docs.len());
        if call == 2 {
            pool.close().await.unwrap();
        }
    }
    pool.dispose().await.unwrap();
    assert!(run(docs).await.is_err());
    assert_eq!(outer.load(Ordering::SeqCst), 4);
    assert_eq!(inside.load(Ordering::SeqCst), 9);
    assert_eq!(caller.load(Ordering::SeqCst), 9);
}

#[tokio::test]
async fn three_hundred_seeded_guest_transitions_match_the_reference_owner() {
    let module = wasm(Component::file(
        "../../examples/document/generated/document.component.wasm",
    ))
    .max_restarts(2);
    let owner = module.persistent(Policy::default().reopen_on_use(true));
    let inc = owner.function::<(), (u32,)>("increment");
    let trap = owner.function::<(), (u32,)>("trap");
    let divide = owner.fallible::<(u32, u32), u32, String>("divide");
    let (mut seed, mut count, mut budget, mut retired) = (1082_u32, 0, 2, false);
    let mut visits = [0; 7];
    for i in 0..300 {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        let action = (seed % 7) as usize;
        visits[action] += 1;
        if action == 0 {
            owner.close().await.unwrap();
            (count, budget, retired) = (0, 2, false);
            continue;
        }

        let expected = if retired && budget == 0 {
            Err("WASM_UNAVAILABLE")
        } else {
            if retired {
                budget -= 1;
                count = 0;
                retired = false;
            }
            match action {
                1 => Ok(0),
                2 => {
                    retired = true;
                    Err("WASM_TRAP")
                }
                3 => Err("WASM_APPLICATION"),
                _ => {
                    count += 1;
                    Ok(count)
                }
            }
        };
        let actual = match action {
            1 => owner.ready().await.map(|()| 0).map_err(|e| e.code),
            2 => trap(())
                .await
                .map(|v| v.0)
                .map_err(|e| e.domain().unwrap().code()),
            3 => divide((1, 0)).await.map_err(|e| e.domain().unwrap().code()),
            _ => inc(())
                .await
                .map(|v| v.0)
                .map_err(|e| e.domain().unwrap().code()),
        };
        assert_eq!(actual, expected, "transition {i}, action {action}");
    }
    assert!(visits.iter().all(|&n| n > 0));
    owner.dispose().await.unwrap();
}

#[tokio::test]
async fn two_linked_core_modules_retire_each_malformed_lift_before_recovery() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const PAIR: &str = "../../examples/document/reference/examples/component-pair/pair.wat";
    let count = Arc::new(AtomicUsize::new(0));
    let clean = count.clone();
    let module = wasm(Component::file(PAIR).on_dispose(move |_| {
        clean.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }))
    .max_restarts(4);
    module.preload().await.unwrap();
    let owner = module.persistent(Policy::default());
    let add = owner.unary::<u32, u32>("add");
    assert_eq!(add(25).await.unwrap(), 42);
    let cleaned = count.clone();
    let invalid = owner
        .function::<(), (char,)>("bad-char")
        .with_plugin(plugin().recover(move |error: WasmError| {
            assert_eq!(error.code(), "WASM_TRAP");
            assert_eq!(cleaned.load(Ordering::SeqCst), 1);
            ('?',)
        }));
    assert_eq!(invalid(()).await.unwrap(), ('?',));
    assert_eq!(add(1).await.unwrap(), 18);

    for (i, name) in ["bad-utf8", "bad-string-pointer"].into_iter().enumerate() {
        let bad = owner.function::<(), (String,)>(name);
        assert_eq!(
            bad(()).await.unwrap_err().domain().unwrap().code(),
            "WASM_TRAP"
        );
        assert_eq!(count.load(Ordering::SeqCst), i + 2);
        assert_eq!(add(25).await.unwrap(), 42);
    }
    let bad = owner.function::<(), (Vec<u8>,)>("out-of-bounds-list");
    assert_eq!(
        bad(()).await.unwrap_err().domain().unwrap().code(),
        "WASM_TRAP"
    );
    assert_eq!(count.load(Ordering::SeqCst), 4);
    assert_eq!(add(25).await.unwrap(), 42);
    owner.dispose().await.unwrap();
    assert_eq!(count.load(Ordering::SeqCst), 5);
}
