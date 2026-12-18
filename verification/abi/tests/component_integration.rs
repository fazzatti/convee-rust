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
