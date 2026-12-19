//! Compiled as an external Cargo integration test using both unpacked .crate files.
use convee::{prelude::*, wasm::component::Component};

#[step]
fn add_one(x: u32) -> u32 {
    x + 1
}

#[test]
fn macros_tasks_native_workers_and_components_compose_across_the_package_boundary() {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_time()
        .build()
        .unwrap();
    rt.block_on(async {
        let increments = concurrent(add_one)
            .split(|h, v: u32| [h.job(v), h.job(v + 1)])
            .join(|[a, b]| a + b);
        let threads = parallel(worker(add_one).named("bump").count(2))
            .split(|h, v: u32| h.job(v))
            .join(|v| v)
            .persistent(Policy::default());
        threads.ready().await.unwrap();
        let code = r#"(component
            (core module $m
                (func (export "double") (param i32) (result i32)
                    local.get 0 i32.const 2 i32.mul))
            (core instance $i (instantiate $m))
            (func (export "double") (param "x" u32) (result u32)
                (canon lift (core func $i "double"))))"#;
        let module = wasm(Component::bytes(code.as_bytes()));
        let binding = module.persistent(Policy::default());
        binding.ready().await.unwrap();
        let guest = binding.unary::<u32, u32>("double").named("price");
        let pipeline = pipe(increments)
            .then(threads.step())
            .then(guest)
            .with_plugin(plugin().on_output(|n: u32| n + 1));
        let ctx = Context::with_capture((), Capture::All);
        assert_eq!(pipeline.run_with(&ctx, 3).await.unwrap(), 21);
        assert_eq!(ctx.get("price").unwrap().output::<u32>(), Some(&20));
        binding.dispose().await.unwrap();
        threads.dispose().await.unwrap();
        assert!(pipeline(3).await.is_err());
    });
}
