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
