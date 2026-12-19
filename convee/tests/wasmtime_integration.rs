#![cfg(feature = "wasmtime")]
use convee::{
    prelude::*,
    wasm::{
        Fault,
        component::{Component, wasmtime::Engine},
    },
};
use sha2::{Digest, Sha256};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

const MATH: &str = r#"
(component
  (core module $code
    (global $calls (mut i32) (i32.const 0))
    (func (export "double") (param i32) (result i32)
      local.get 0 i32.const 2 i32.mul)
    (func (export "increment") (result i32)
      global.get $calls i32.const 1 i32.add global.set $calls global.get $calls)
    (func (export "trap") unreachable))
  (core instance $c (instantiate $code))
  (func (export "double") (param "value" u32) (result u32)
    (canon lift (core func $c "double")))
  (func (export "increment") (result u32)
    (canon lift (core func $c "increment")))
  (func (export "trap") (canon lift (core func $c "trap"))))
"#;
const HOST: &str = r#"
(component
  (import "next" (func $next (result u32)))
  (core func $call (canon lower (func $next)))
  (core module $m
    (import "host" "f" (func $f (result i32)))
    (func (export "next") (result i32) call $f))
  (core instance $i (instantiate $m (with "host" (instance (export "f" (func $call))))))
  (func (export "counter") (result u32) (canon lift (core func $i "next"))))
"#;

#[tokio::test]
async fn real_exports_have_normal_gates_and_guest_state_lifetimes() {
    let module = wasm(
        Component::bytes(MATH.as_bytes())
            .engine(Engine::default())
            .sha256(Sha256::digest(MATH.as_bytes()).into()),
    )
    .eager()
    .await
    .unwrap();
    let fresh = module.fresh();
    fresh.preload().await.unwrap();
    let double = fresh
        .unary::<u32, u32>("double")
        .with_plugin(plugin().on_input(|x: u32| x + 1));
    let output = pipe(double).then(
        fresh
            .unary::<u32, u32>("double")
            .with_plugin(plugin().on_output(|x: u32| x + 1)),
    );
    // Independent bindings with the same step ID are ambiguous in a single pipe.
    assert_eq!(output(3).await.unwrap_err().code(), "PIP_DUPLICATE");
    let double = fresh
        .unary::<u32, u32>("double")
        .with_plugin(plugin().on_input(|x: u32| x + 1));
    let output = pipe(double.clone()).then(double.with_plugin(plugin().on_output(|x: u32| x + 1)));
    assert_eq!(output(3).await.unwrap(), 19);
    let inc = fresh.function::<(), (u32,)>("increment");
    assert_eq!(inc(()).await.unwrap(), (1,));
    assert_eq!(inc(()).await.unwrap(), (1,));
    let owner = module.persistent(Policy::default().reopen_on_use(true));
    owner.ready().await.unwrap();
    let inc = owner.function::<(), (u32,)>("increment");
    assert_eq!(inc(()).await.unwrap(), (1,));
    assert_eq!(inc(()).await.unwrap(), (2,));
    let trap = owner.function::<(), ()>("trap");
    assert_eq!(
        trap(()).await.unwrap_err().domain().unwrap().code(),
        "WASM_TRAP"
    );
    assert_eq!(inc(()).await.unwrap(), (1,));
    let missing = owner.function::<(), ()>("missing");
    assert_eq!(
        missing(()).await.unwrap_err().domain().unwrap().code(),
        "WASM_BINDING"
    );
    assert_eq!(inc(()).await.unwrap(), (1,));
    owner.close().await.unwrap();
    assert_eq!(inc(()).await.unwrap(), (1,));
    owner.dispose().await.unwrap();
    assert_eq!(
        inc(()).await.unwrap_err().domain().unwrap().code(),
        "WASM_CLOSED"
    );
}

#[tokio::test]
async fn import_factories_are_isolated_and_cleaned_after_startup_failure() {
    let clean = Arc::new(AtomicUsize::new(0));
    let seen = clean.clone();
    let binding = Component::bytes(HOST.as_bytes())
        .host(
            || Ok(0u32),
            |linker| {
                linker
                    .root()
                    .func_wrap("next", |mut store, (): ()| {
                        *store.data_mut() += 1;
                        Ok((*store.data(),))
                    })
                    .map_err(|e| Fault::new("WASM_IMPORT", e.to_string()))
            },
        )
        .on_dispose(move |_| {
            seen.fetch_add(1, Ordering::SeqCst);
            Ok(())
        });
    let m = wasm(binding);
    let next = m.fresh().function::<(), (u32,)>("counter");
    for _ in 0..2 {
        assert_eq!(next(()).await.unwrap(), (1,))
    }
    assert_eq!(clean.load(Ordering::SeqCst), 2);
    let missing = Component::bytes(HOST.as_bytes()).on_dispose(move |_| {
        clean.fetch_add(1, Ordering::SeqCst);
        Ok(())
    });
    let owner = wasm(missing).persistent(Policy::default());
    assert_eq!(owner.ready().await.unwrap_err().code, "WASM_STARTUP");
}

#[tokio::test]
async fn invalid_assets_and_signatures_fail_without_guest_execution() {
    let bad = wasm(Component::bytes(MATH.as_bytes()).sha256([0; 32]));
    assert_eq!(bad.preload().await.unwrap_err().code, "WASM_INTEGRITY");
    let corrupt = wasm(Component::bytes(&b"broken"[..]));
    assert_eq!(corrupt.preload().await.unwrap_err().code, "WASM_LOAD");
    let missing = wasm(Component::file("./convee-missing-file.wasm"));
    assert_eq!(missing.preload().await.unwrap_err().code, "WASM_LOAD");
    let exports = wasm(Component::bytes(MATH.as_bytes())).fresh();
    let bad = exports.fallible::<(u32,), u32, u32>("double");
    assert_eq!(
        bad((3,)).await.unwrap_err().domain().unwrap().code(),
        "WASM_BINDING"
    );
    let custom = exports.step("via-parts", |s, _: ()| {
        let (store, instance) = s.parts();
        let _ = instance.get_func(store, "double").unwrap();
        Ok::<_, WasmError>(3u8)
    });
    assert_eq!(custom(()).await.unwrap(), 3);
}

const CHECK: &str = r#"
(component
  (core module $m
    (memory (export "mem") 1)
    (func (export "check") (param i32) (result i32)
      i32.const 0 local.get 0 i32.eqz i32.store8
      i32.const 4 local.get 0 i32.store
      i32.const 0))
  (core instance $i (instantiate $m))
  (func (export "check") (param "n" u32) (result (result u32 (error u32)))
    (canon lift (core func $i "check") (memory (core memory $i "mem")))))
"#;

#[tokio::test]
async fn native_result_lifting_and_all_setup_failures_are_observable() {
    let exports = wasm(Component::bytes(CHECK.as_bytes())).fresh();
    let check = exports.fallible::<(u32,), u32, u32>("check");
    assert_eq!(check((42,)).await.unwrap(), 42);
    assert_eq!(
        check((0,)).await.unwrap_err().domain(),
        Some(&WasmError::Application(0))
    );
    let wrong = exports.unary::<u32, u32>("check");
    assert_eq!(
        wrong(2).await.unwrap_err().domain().unwrap().code(),
        "WASM_BINDING"
    );
    let no_imports = Component::bytes(MATH.as_bytes()).host(|| Ok(()), |_| Ok(()));
    wasm(no_imports)
        .persistent(Policy::default())
        .ready()
        .await
        .unwrap();
    for mode in 0..3 {
        let host = Component::bytes(HOST.as_bytes())
            .host(
                move || {
                    if mode == 1 {
                        Err(Fault::new("INIT", "failure"))
                    } else {
                        Ok(())
                    }
                },
                move |_| {
                    if mode == 0 {
                        Err(Fault::new("IMPORTS", "failure"))
                    } else {
                        Ok(())
                    }
                },
            )
            .on_dispose(|_| Err(Fault::new("DISPOSE", "cleanup failed")));
        let owner = wasm(host).persistent(Policy::default().reopen_on_use(true));
        let failure = owner.ready().await.unwrap_err();
        assert_eq!(failure.code, ["IMPORTS", "INIT", "WASM_CLEANUP"][mode]);
        if mode == 2 {
            assert_eq!(failure.causes[0].code, "WASM_STARTUP");
            assert_eq!(failure.causes[1].code, "DISPOSE");
            assert_eq!(owner.close().await.unwrap_err().code, "WASM_CLEANUP");
            assert_eq!(owner.status().phase, convee::ownership::Phase::Closed);
        }
    }
}

#[tokio::test]
async fn oversized_and_corrupted_files_are_stopped_before_the_compiler() {
    let oversized = wasm(Component::bytes(MATH.as_bytes()).max_source_bytes(MATH.len() - 1));
    assert_eq!(oversized.preload().await.unwrap_err().code, "WASM_LOAD");
    wasm(Component::bytes(MATH.as_bytes()).max_source_bytes(MATH.len()))
        .preload()
        .await
        .unwrap();
    let file = std::env::temp_dir().join(format!("convee-{}-source.wat", std::process::id()));
    std::fs::write(&file, MATH).unwrap();
    let small = wasm(Component::file(&file).max_source_bytes(1));
    assert_eq!(
        small.preload().await.unwrap_err().message.as_ref(),
        "component exceeds maximum source size"
    );
    let asset = wasm(Component::file(&file).max_source_bytes(MATH.len()));
    asset.preload().await.unwrap();
    std::fs::remove_file(file).unwrap();
    assert_eq!(
        asset.fresh().unary::<u32, u32>("double")(8).await.unwrap(),
        16
    );
}

#[tokio::test]
async fn metering_replenishes_only_at_the_next_guest_call() {
    use convee::wasm::component::wasmtime::Config;
    let core = br#"
    (component
      (core module $m
        (func (export "loop") (loop $repeat br $repeat))
        (func (export "one") (result i32) i32.const 1))
      (core instance $i (instantiate $m))
      (func (export "loop") (canon lift (core func $i "loop")))
      (func (export "one") (result u32) (canon lift (core func $i "one"))))
    "#;
    let bad =
        wasm(Component::bytes(core.as_slice()).fuel_per_call(50)).persistent(Policy::default());
    assert_eq!(bad.ready().await.unwrap_err().code, "WASM_CONFIG");
    let engine = Engine::new(Config::new().consume_fuel(true)).unwrap();
    let module = wasm(
        Component::bytes(core.as_slice())
            .fuel_per_call(50)
            .engine(engine),
    );
    let owner = module.persistent(Policy::default());
    let one = owner.function::<(), (u32,)>("one");
    let forever = owner.function::<(), ()>("loop");
    for _ in 0..100 {
        assert_eq!(one(()).await.unwrap(), (1,))
    }
    assert_eq!(
        forever(()).await.unwrap_err().domain().unwrap().code(),
        "WASM_TRAP"
    );
    assert_eq!(one(()).await.unwrap(), (1,));
    owner.dispose().await.unwrap();
}

#[tokio::test]
async fn store_limits_apply_during_instantiation_and_cleanup_runs_on_rejection() {
    use convee::wasm::component::wasmtime::StoreLimitsBuilder;
    let calls = Arc::new(AtomicUsize::new(0));
    for (limit, expected) in [
        (0, Some("WASM_STARTUP")),
        (1, Some("POLICY")),
        (65536, None),
    ] {
        let count = calls.clone();
        let host = Component::bytes(CHECK.as_bytes())
            .host(
                move || Ok(StoreLimitsBuilder::new().memory_size(limit).build()),
                |_| Ok(()),
            )
            .configure_store(move |store| {
                store.limiter(|limits| limits);
                if limit == 1 {
                    return Err(Fault::new("POLICY", "rejected"));
                }
                Ok(())
            })
            .on_dispose(move |_| {
                count.fetch_add(1, Ordering::Relaxed);
                Ok(())
            });
        let owner = wasm(host).persistent(Policy::default());
        assert_eq!(owner.ready().await.err().map(|e| e.code), expected);
        owner.dispose().await.unwrap();
    }
    assert_eq!(calls.load(Ordering::Relaxed), 3);
}

#[tokio::test]
async fn one_loader_retry_and_all_store_configuration_errors_are_observable() {
    let loads = Arc::new(AtomicUsize::new(0));
    let loader = loads.clone();
    let binding = Component::loader(move || {
        if loader.fetch_add(1, Ordering::Relaxed) == 0 {
            Err(Fault::new("IO", "offline"))
        } else {
            Ok(MATH.as_bytes().to_vec())
        }
    });
    let module = wasm(binding);
    assert_eq!(module.preload().await.unwrap_err().code, "IO");
    module.preload().await.unwrap();
    assert_eq!(loads.load(Ordering::Relaxed), 2);
    let path = std::path::PathBuf::from("definitely-missing-asset.wasm");
    assert_eq!(
        wasm(Component::file(&path))
            .preload()
            .await
            .unwrap_err()
            .code,
        "WASM_LOAD"
    );
    let host = Component::bytes(MATH.as_bytes())
        .configure_store(|_| Err(Fault::new("POLICY", "rejected")));
    assert_eq!(
        wasm(host)
            .persistent(Policy::default())
            .ready()
            .await
            .unwrap_err()
            .code,
        "POLICY"
    );
}

#[tokio::test]
async fn source_policy_precedes_digest_and_guest_startup() {
    let over = wasm(
        Component::bytes(MATH.as_bytes())
            .max_source_bytes(0)
            .sha256([0; 32]),
    );
    assert_eq!(over.preload().await.unwrap_err().code, "WASM_LOAD");
    for index in [0, 15, 31] {
        let mut digest: [u8; 32] = Sha256::digest(MATH.as_bytes()).into();
        digest[index] ^= 1;
        let bad = wasm(
            Component::bytes(MATH.as_bytes())
                .max_source_bytes(MATH.len())
                .sha256(digest),
        );
        let owner = bad.persistent(Policy::default());
        assert_eq!(owner.ready().await.unwrap_err().code, "WASM_INTEGRITY");
        let failure = owner.unary::<u32, u32>("double")(1).await.unwrap_err();
        assert_eq!(failure.domain().unwrap().code(), "WASM_INTEGRITY");
        owner.dispose().await.unwrap();
    }
}

#[tokio::test]
async fn custom_loader_keeps_source_errors_and_bad_exports_retire_the_guest() {
    let unavailable = wasm(Component::loader(|| {
        Err(Fault::new("HTTP", "503 unavailable"))
    }));
    let error = unavailable.preload().await.unwrap_err();
    assert_eq!(error.code, "HTTP");
    assert_eq!(&*error.message, "503 unavailable");

    let ended = Arc::new(AtomicUsize::new(0));
    let count = ended.clone();
    let binding = Component::bytes(MATH.as_bytes()).on_dispose(move |_| {
        count.fetch_add(1, Ordering::SeqCst);
        Ok(())
    });
    let owner = wasm(binding).persistent(Policy::default());
    let inc = owner.function::<(), (u32,)>("increment");
    let missing = owner.function::<(), (u32,)>("absent");
    let signature = owner.function::<(), (u32,)>("double");
    for (index, invalid) in [missing, signature].into_iter().enumerate() {
        assert_eq!(inc(()).await.unwrap(), (1,));
        let fault = invalid(()).await.unwrap_err();
        assert_eq!(fault.domain().unwrap().code(), "WASM_BINDING");
        assert_eq!(ended.load(Ordering::SeqCst), index + 1);
    }
    assert_eq!(inc(()).await.unwrap(), (1,));
    owner.dispose().await.unwrap();
    assert_eq!(ended.load(Ordering::SeqCst), 3);
}

#[tokio::test]
async fn text_digests_are_validated_before_loading_and_cover_the_whole_component() {
    let digest = format!("{:x}", Sha256::digest(MATH.as_bytes()));
    let source = || Component::bytes(MATH.as_bytes());
    let valid = source().sha256([0; 32]).sha256_hex(&digest).unwrap();
    wasm(valid).preload().await.unwrap();
    let mismatch = source().sha256_hex(&"0".repeat(64)).unwrap();
    let fault = wasm(mismatch).preload().await.unwrap_err();
    assert_eq!(fault.code, "WASM_INTEGRITY");
    let raw = source()
        .sha256_hex(&"0".repeat(64))
        .unwrap()
        .sha256(Sha256::digest(MATH.as_bytes()).into());
    wasm(raw).preload().await.unwrap();

    for invalid in [
        String::new(),
        "0".repeat(63),
        "0".repeat(65),
        "é".repeat(32),
        format!("0x{}", "0".repeat(62)),
        format!("{} ", "0".repeat(63)),
        format!("{}\0", "0".repeat(63)),
    ] {
        let binding = Component::loader(|| panic!("unexpected load"));
        let error = binding.sha256_hex(&invalid).err().unwrap();
        assert_eq!(error.code, "WASM_CONFIG");
    }
    for index in 0..64 {
        for replacement in ["A", "F", "G", "/", ":", "g", " "] {
            let mut bad = digest.clone();
            bad.replace_range(index..index + 1, replacement);
            let error = source().sha256_hex(&bad).err().unwrap();
            assert_eq!(error.code, "WASM_CONFIG");
        }
    }
}

#[tokio::test]
async fn step_ids_select_hooks_and_history_independently_of_the_guest_export() {
    let exports = wasm(Component::bytes(MATH.as_bytes())).fresh();
    let original = exports.unary::<u32, u32>("double");
    let first = original.clone().named("subtotal");
    let second = exports.unary::<u32, u32>("double").named("invoice");
    let pipeline = pipe(first.with_plugin(plugin().on_output(|x: u32| x + 1))).then(second);
    let ctx = Context::with_capture((), Capture::All);
    assert_eq!(pipeline.run_with(&ctx, 4).await.unwrap(), 18);
    assert_eq!(ctx.get("subtotal").unwrap().output::<u32>(), Some(&9));
    assert_eq!(ctx.get("invoice").unwrap().input::<u32>(), Some(&9));
    assert!(ctx.get("double").is_none());
    assert_eq!(original.id().as_ref(), "double");
    assert_eq!(original(4).await.unwrap(), 8);
    for (binding, id) in [(" ", "subtotal"), ("double", " "), ("", "")] {
        let invalid = exports.unary::<u32, u32>(binding).named(id);
        assert_eq!(
            invalid(1).await.unwrap_err().domain().unwrap().code(),
            "WASM_CONFIG"
        );
    }
}
