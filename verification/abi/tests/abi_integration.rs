//! Exercise all 59 top-level exports from the pinned TypeScript conformance world.
use convee::{
    prelude::*,
    wasm::{
        Fault,
        component::{Component, wasmtime},
    },
};

// The WIT flat-16 and flat-17 exports deliberately cross the canonical
// flat-parameter threshold. Code generation must preserve their arity.
#[allow(clippy::too_many_arguments)]
mod bindings {
    use super::wasmtime;
    include!(concat!(env!("OUT_DIR"), "/bindings.rs"));
}
use bindings::*;

fn binding(e: wasmtime::Error) -> WasmError {
    Fault::new("WASM_BINDING", e.to_string()).into()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn canonical_abi_round_trips_on_both_sides_of_an_import() {
    let engine = Component::file("../../examples/document/generated/abi.component.wasm").host(
        || Ok(()),
        |linker| {
            linker
                .root()
                .func_wrap("observe", |_, (mut p,): (Packet,)| {
                    p.name = format!("host:{}", p.name);
                    Ok((p,))
                })
                .map_err(|e| Fault::new("WASM_IMPORT", e.to_string()))
        },
    );
    let module = wasm(engine).eager().await.unwrap();
    let owner = module.persistent(Policy::default());
    owner.ready().await.unwrap();

    macro_rules! scalar {
        ($name:literal,$ty:ty,$cases:expr) => {{
            let echo = owner.unary::<$ty, $ty>(concat!("echo-", $name));
            let reverse = owner.unary::<Vec<$ty>, Vec<$ty>>(concat!("list-", $name));
            let mut cases: Vec<$ty> = Vec::from($cases);
            for item in cases.iter().cloned() {
                assert_eq!(echo(item.clone()).await.unwrap(), item);
            }
            let result = reverse(cases.clone()).await.unwrap();
            cases.reverse();
            assert_eq!(result, cases);
            assert!(reverse(Vec::new()).await.unwrap().is_empty());
        }};
    }
    scalar!("bool", bool, [false, true]);
    scalar!("u8", u8, [u8::MIN, 0, 1, u8::MAX]);
    scalar!("s8", i8, [i8::MIN, 0, 1, i8::MAX]);
    scalar!("u16", u16, [u16::MIN, 0, 1, u16::MAX]);
    scalar!("s16", i16, [i16::MIN, 0, 1, i16::MAX]);
    scalar!("u32", u32, [u32::MIN, 0, 1, u32::MAX]);
    scalar!("s32", i32, [i32::MIN, 0, 1, i32::MAX]);
    scalar!("u64", u64, [u64::MIN, 0, 1, u64::MAX]);
    scalar!("s64", i64, [i64::MIN, 0, 1, i64::MAX]);
    scalar!(
        "f32",
        f32,
        [
            f32::MIN,
            -0.,
            0.,
            f32::MIN_POSITIVE,
            f32::MAX,
            f32::INFINITY,
            f32::NEG_INFINITY
        ]
    );
    scalar!(
        "f64",
        f64,
        [
            f64::MIN,
            -0.,
            0.,
            f64::MIN_POSITIVE,
            f64::MAX,
            f64::INFINITY,
            f64::NEG_INFINITY
        ]
    );
    scalar!("char", char, ['\0', 'é', '界', '🌍', char::MAX]);
    scalar!(
        "string",
        String,
        [String::new(), "a\0b".into(), "你好 🌍".repeat(4096)]
    );

    macro_rules! same {
        ($name:literal,$ty:ty,$value:expr) => {{
            let export = owner.unary::<$ty, $ty>($name);
            let value: $ty = $value;
            assert_eq!(export(value.clone()).await.unwrap(), value);
        }};
    }
    macro_rules! flags {
        ($name:literal,$ty:ident,$last:ident) => {
            same!($name, $ty, $ty::B0 | $ty::$last);
            same!($name, $ty, $ty::empty());
        };
    }
    flags!("flags-1", Flags1, B0);
    flags!("flags-8", Flags8, B7);
    flags!("flags-9", Flags9, B8);
    flags!("flags-16", Flags16, B15);
    flags!("flags-17", Flags17, B16);
    flags!("flags-32", Flags32, B31);
    let all = owner.unary::<Enum256, Enum256>("enum-256");
    for case in CASES {
        assert_eq!(all(case).await.unwrap(), case)
    }
    same!("enum-257", Enum257, Enum257::C256);
    same!("echo-shade", Shade, Shade::Blue);
    let aligned = Aligned {
        a: 1,
        b: u64::MAX,
        c: u16::MAX,
        d: i32::MIN,
        e: 1.25,
        f: -2,
        g: -3.125,
        h: i16::MIN,
        enabled: true,
    };
    same!("echo-aligned", Aligned, aligned);
    let list = owner.unary::<Vec<Aligned>, Vec<Aligned>>("list-aligned");
    let updated = Aligned { b: 4, ..aligned };
    assert_eq!(
        list(vec![aligned, updated]).await.unwrap(),
        vec![updated, aligned]
    );

    let bits32 = owner.unary::<f32, u32>("bits-f32");
    let bits64 = owner.unary::<f64, u64>("bits-f64");
    assert_eq!(bits32(-0.).await.unwrap(), 1 << 31);
    assert_eq!(bits64(-0.).await.unwrap(), 1 << 63);
    assert!(f32::from_bits(bits32(f32::NAN).await.unwrap()).is_nan());
    assert!(f64::from_bits(bits64(f64::NAN).await.unwrap()).is_nan());
    let inspect = owner.unary::<ScalarValue, String>("inspect-scalar-value");
    for (value, detail) in [
        (ScalarValue::U32Value(2), "u32:2"),
        (ScalarValue::S32Value(-1), "s32:-1"),
        (ScalarValue::U64Value(u64::MAX), "u64:18446744073709551615"),
        (ScalarValue::S64Value(-2), "s64:-2"),
        (ScalarValue::F32Value(-0.0), "f32:80000000"),
        (ScalarValue::F64Value(1.0), "f64:3ff0000000000000"),
    ] {
        same!("echo-scalar-value", ScalarValue, value);
        assert_eq!(inspect(value).await.unwrap(), detail);
    }
    let point = Point {
        x: i32::MIN,
        label: "世界".into(),
    };
    let choices = vec![
        Choice::None,
        Choice::Number(i64::MIN),
        Choice::Text("Olá".into()),
        Choice::Points(vec![point.clone()]),
    ];
    for choice in choices.clone() {
        same!("echo-choice", Choice, choice);
    }
    let packet = Packet {
        id: u64::MAX,
        name: "🦀".into(),
        enabled: true,
        anchor: point.clone(),
        values: vec![point.clone()],
        choices,
        optional: Some(None),
        verdicts: vec![Ok(7), Err("bad".into())],
        pair: (2.5, "value".into()),
        shade: Shade::Green,
        bytes: vec![0, 127, 255],
    };
    same!("echo-packet", Packet, packet.clone());
    let details = owner.unary::<Packet, String>("inspect-packet");
    assert_eq!(
        details(packet.clone()).await.unwrap(),
        "18446744073709551615|🦀|true|-2147483648:世界|1|4|382"
    );
    let observe = owner.unary::<Packet, Packet>("through-host");
    let echoed = observe(packet.clone()).await.unwrap();
    assert_eq!(
        echoed,
        Packet {
            name: "host:🦀".into(),
            ..packet
        }
    );

    same!(
        "echo-tuple",
        (i64, String, bool, Vec<u16>),
        (i64::MIN, "abc".into(), true, vec![0, u16::MAX])
    );
    same!("echo-nested", Vec<Vec<Point>>, vec![vec![], vec![point]]);
    for n in [None, Some(None), Some(Some("☀".into()))] {
        same!("echo-option", Option<Option<String>>, n);
    }
    let result =
        owner.fallible::<(Result<Option<String>, Choice>,), Option<String>, Choice>("echo-result");
    assert_eq!(result((Ok(None),)).await.unwrap(), None);
    assert_eq!(
        result((Ok(Some("x".into())),)).await.unwrap(),
        Some("x".into())
    );
    assert_eq!(
        result((Err(Choice::None),)).await.unwrap_err().domain(),
        Some(&WasmError::Application(Choice::None))
    );
    let ok = owner.fallible::<(bool,), u32, ()>("result-ok");
    let err = owner.fallible::<(bool,), (), String>("result-err");
    let unit = owner.fallible::<(bool,), (), ()>("result-unit");
    assert_eq!(ok((false,)).await.unwrap(), 42);
    assert_eq!(
        ok((true,)).await.unwrap_err().domain(),
        Some(&WasmError::Application(()))
    );
    err((false,)).await.unwrap();
    assert_eq!(
        err((true,)).await.unwrap_err().domain(),
        Some(&WasmError::Application("declared".into()))
    );
    unit((false,)).await.unwrap();
    assert_eq!(
        unit((true,)).await.unwrap_err().domain(),
        Some(&WasmError::Application(()))
    );
    same!("echo-identifier", Identifier, u64::MAX);

    assert_eq!(
        owner.unary::<char, u32>("char-code")('🌍').await.unwrap(),
        0x1f30d
    );
    let codes = owner.unary::<String, Vec<u32>>("string-codes");
    assert_eq!(codes("a\0🌍".into()).await.unwrap(), vec![97, 0, 0x1f30d]);
    assert_eq!(
        owner.function::<(), (String,)>("no-args")(())
            .await
            .unwrap()
            .0,
        "guest"
    );
    owner.function::<(), ()>("no-result")(()).await.unwrap();

    let flat = owner.step("flat-16", move |guest, _: ()| {
        let (store, instance) = guest.parts();
        let api = Abi::new(&mut *store, &instance).map_err(binding)?;
        api.call_flat_16(store, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16)
            .map_err(binding)
    });
    assert_eq!(flat(()).await.unwrap(), 1496);
    let flat = owner.step("flat-17", move |guest, _: ()| {
        let (store, instance) = guest.parts();
        let api = Abi::new(&mut *store, &instance).map_err(binding)?;
        api.call_flat_17(
            store, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17,
        )
        .map_err(binding)
    });
    assert_eq!(flat(()).await.unwrap(), 1785);

    let isolated = module.fresh().unary::<u32, u32>("echo-u32");
    let via_threads = parallel(worker(isolated).count(2))
        .split(|w, values: Vec<u32>| values.into_iter().map(|v| w.job(v)).collect::<Vec<_>>())
        .join(|v| v);
    assert_eq!(
        via_threads(vec![0, 5, u32::MAX]).await.unwrap(),
        vec![0, 5, u32::MAX]
    );
    owner.dispose().await.unwrap();
}
