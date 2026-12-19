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
    matrix(&module.fresh()).await;
    let owner = module.persistent(Policy::default());
    owner.ready().await.unwrap();
    matrix(&owner).await;
    owner.dispose().await.unwrap();

    let isolated = module.fresh().unary::<u32, u32>("echo-u32");
    let via_threads = parallel(worker(isolated).count(2))
        .split(|w, values: Vec<u32>| values.into_iter().map(|v| w.job(v)).collect::<Vec<_>>())
        .join(|v| v);
    assert_eq!(
        via_threads(vec![0, 5, u32::MAX]).await.unwrap(),
        vec![0, 5, u32::MAX]
    );
}

const CHARS: [char; 10] = [
    '\0',
    '\u{7f}',
    '\u{80}',
    '\u{7ff}',
    '\u{800}',
    '\u{d7ff}',
    '\u{e000}',
    '\u{ffff}',
    '🌍',
    char::MAX,
];
const NAMES: [&str; 6] = ["", "\0", "a\0b", "Olá 世界 🌍", "e\u{301}", "\u{feff}start"];

// Numeric equality on f64 alone loses the sign of zero. WIT permits NaN
// canonicalization, so accept another NaN but never a finite replacement.
fn same_packet(a: &Packet, b: &Packet) -> bool {
    let x = a.pair.0;
    let y = b.pair.0;
    if !(x.to_bits() == y.to_bits() || (x.is_nan() && y.is_nan())) {
        return false;
    }
    let mut left = a.clone();
    let mut right = b.clone();
    left.pair.0 = 0.;
    right.pair.0 = 0.;
    left == right
}

#[test]
fn aggregate_oracle_rejects_value_order_shape_tag_and_sign_changes() {
    let original = abi_packet();
    let changes: [fn(&mut Packet); 12] = [
        |p| p.pair.0 = 0.,
        |p| p.pair.0 = f64::NAN,
        |p| p.anchor.x = -p.anchor.x,
        |p| p.values.swap(0, 1),
        |p| p.values.truncate(1),
        |p| p.choices[0] = Choice::Text(String::new()),
        |p| p.optional = None,
        |p| p.verdicts[0] = Err(String::new()),
        |p| p.bytes[2] ^= 1,
        |p| p.id ^= 1 << 63,
        |p| p.values[0].label.push('!'),
        |p| p.shade = Shade::Green,
    ];
    for change in changes {
        let mut other = original.clone();
        change(&mut other);
        assert!(!same_packet(&original, &other));
        assert!(!same_packet(&other, &original));
    }
    assert!(same_packet(&original, &original.clone()));
    let mut nan = original;
    nan.pair.0 = f64::NAN;
    let mut canonical = nan.clone();
    canonical.pair.0 = f64::from_bits(0x7ff8_0000_0000_0001);
    assert!(same_packet(&nan, &canonical));
}

async fn matrix(owner: &convee::wasm::Exports<Component>) {
    use std::collections::BTreeSet;

    let history = Context::with_capture((), Capture::None);
    macro_rules! scalar {
        ($name:literal,$ty:ty,$cases:expr) => {{
            let echo = owner.unary::<$ty, $ty>(concat!("echo-", $name));
            let reverse = owner.unary::<Vec<$ty>, Vec<$ty>>(concat!("list-", $name));
            let mut cases: Vec<$ty> = $cases.into_iter().collect();
            for item in cases.iter().cloned() {
                assert_eq!(echo.run_with(&history, item.clone()).await.unwrap(), item);
            }
            let result = reverse.run_with(&history, cases.clone()).await.unwrap();
            cases.reverse();
            assert_eq!(result, cases);
            assert!(
                reverse
                    .run_with(&history, Vec::new())
                    .await
                    .unwrap()
                    .is_empty()
            );
        }};
    }
    scalar!("bool", bool, [true, false, true, true]);
    scalar!("u8", u8, (0..=u8::MAX));
    scalar!("s8", i8, (i8::MIN..=i8::MAX));
    scalar!("u16", u16, [0, 1, 255, 256, 32768, u16::MAX]);
    scalar!("s16", i16, [i16::MIN, -32767, -1, 0, 1, i16::MAX]);
    scalar!("u32", u32, [0, 1, 65536, 1 << 31, u32::MAX]);
    scalar!("s32", i32, [i32::MIN, -2147483647, -1, 0, 1, i32::MAX]);
    scalar!(
        "u64",
        u64,
        [0, 1, (1 << 53) - 1, 1 << 53, (1 << 53) + 1, u64::MAX]
    );
    scalar!(
        "s64",
        i64,
        [i64::MIN, -(1 << 53) - 1, -1, 0, 1, (1 << 53) + 1, i64::MAX]
    );
    scalar!("char", char, CHARS);
    let mut strings = NAMES.map(String::from).to_vec();
    strings.push("x".repeat(65536));
    strings.push(String::from_utf16_lossy(&[0xd800, 120, 0xdfff]));
    scalar!("string", String, strings.clone());

    // Equality loses signed zero and rejects NaN. Check both scalar and
    // indirect representations through the actual guest at the bit level.
    macro_rules! floats {
        ($kind:literal, $ty:ty, $bits:ty) => {{
            let echo = owner.unary::<$ty, $ty>(concat!("echo-", $kind));
            let bits = owner.unary::<$ty, $bits>(concat!("bits-", $kind));
            let reverse = owner.unary::<Vec<$ty>, Vec<$ty>>(concat!("list-", $kind));
            let values = vec![
                0.,
                -0.,
                1.,
                -1.,
                1. / 3.,
                <$ty>::from_bits(1),
                <$ty>::MIN_POSITIVE,
                <$ty>::MAX,
                <$ty>::MIN,
                -9007199254740991.,
                9007199254740991.,
                <$ty>::INFINITY,
                <$ty>::NEG_INFINITY,
                <$ty>::NAN,
            ];
            for &x in &values {
                let v = echo.run_with(&history, x).await.unwrap();
                let b = bits.run_with(&history, x).await.unwrap();
                if x.is_nan() {
                    assert!(v.is_nan() && <$ty>::from_bits(b).is_nan());
                } else {
                    assert_eq!(v.to_bits(), x.to_bits());
                    assert_eq!(b, x.to_bits());
                }
            }
            let out = reverse.run_with(&history, values.clone()).await.unwrap();
            assert_eq!(out.len(), values.len());
            for (v, x) in out.iter().zip(values.iter().rev()) {
                assert!(v.to_bits() == x.to_bits() || (v.is_nan() && x.is_nan()));
            }
            assert!(
                reverse
                    .run_with(&history, Vec::new())
                    .await
                    .unwrap()
                    .is_empty()
            );
        }};
    }
    floats!("f32", f32, u32);
    floats!("f64", f64, u64);

    macro_rules! same {
        ($name:literal,$ty:ty,$value:expr) => {{
            let export = owner.unary::<$ty, $ty>($name);
            let value: $ty = $value;
            assert_eq!(
                export.run_with(&history, value.clone()).await.unwrap(),
                value
            );
        }};
    }
    macro_rules! flags {
        ($name:literal,$ty:ident,$bits:ident) => {{
            let echo = owner.unary::<$ty, $ty>($name);
            let mut full = $ty::empty();
            assert_eq!(echo.run_with(&history, full).await.unwrap(), full);
            for bit in $bits {
                assert_eq!(echo.run_with(&history, bit).await.unwrap(), bit);
                full |= bit;
            }
            assert_eq!(echo.run_with(&history, full).await.unwrap(), full);
        }};
    }
    flags!("flags-1", Flags1, BITS1);
    flags!("flags-8", Flags8, BITS8);
    flags!("flags-9", Flags9, BITS9);
    flags!("flags-16", Flags16, BITS16);
    flags!("flags-17", Flags17, BITS17);
    flags!("flags-32", Flags32, BITS32);
    let flags8 = owner.unary::<Flags8, Flags8>("flags-8");
    for mask in 0..=u8::MAX {
        let mut flags = Flags8::empty();
        for (i, bit) in BITS8.into_iter().enumerate() {
            if mask & (1 << i) != 0 {
                flags |= bit;
            }
        }
        assert_eq!(flags8.run_with(&history, flags).await.unwrap(), flags);
    }
    let all = owner.unary::<Enum256, Enum256>("enum-256");
    for case in CASES {
        assert_eq!(all.run_with(&history, case).await.unwrap(), case)
    }
    let wide = owner.unary::<Enum257, Enum257>("enum-257");
    for case in CASES257 {
        assert_eq!(wide.run_with(&history, case).await.unwrap(), case);
    }
    for shade in [Shade::Red, Shade::Green, Shade::Blue] {
        same!("echo-shade", Shade, shade);
    }
    let aligned = Aligned {
        a: u8::MAX,
        b: u64::MAX,
        c: u16::MAX,
        d: i32::MIN,
        e: -0.0,
        f: i8::MIN,
        g: f64::from_bits(1),
        h: i16::MIN,
        enabled: true,
    };
    same!("echo-aligned", Aligned, aligned);
    let list = owner.unary::<Vec<Aligned>, Vec<Aligned>>("list-aligned");
    let updated = Aligned {
        a: 0,
        b: 1,
        c: 1,
        d: i32::MAX,
        e: 1. / 3.,
        f: i8::MAX,
        g: f64::INFINITY,
        h: i16::MAX,
        enabled: false,
    };
    assert!(
        list.run_with(&history, Vec::new())
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        list.run_with(&history, vec![aligned, updated])
            .await
            .unwrap(),
        vec![updated, aligned]
    );

    let inspect = owner.unary::<ScalarValue, String>("inspect-scalar-value");
    for (value, detail) in [
        (ScalarValue::U32Value(u32::MAX), "u32:4294967295"),
        (ScalarValue::S32Value(i32::MIN), "s32:-2147483648"),
        (ScalarValue::S64Value(i64::MIN), "s64:-9223372036854775808"),
        (ScalarValue::F32Value(1.0), "f32:3f800000"),
        (ScalarValue::F64Value(-0.0), "f64:8000000000000000"),
        (ScalarValue::S32Value(-1), "s32:-1"),
        (ScalarValue::U64Value(u64::MAX), "u64:18446744073709551615"),
        (ScalarValue::S64Value(-2), "s64:-2"),
        (ScalarValue::F32Value(-0.0), "f32:80000000"),
        (ScalarValue::F64Value(1.0), "f64:3ff0000000000000"),
    ] {
        same!("echo-scalar-value", ScalarValue, value);
        assert_eq!(inspect.run_with(&history, value).await.unwrap(), detail);
    }
    let packet = abi_packet();
    same!("echo-packet", Packet, packet.clone());
    let details = owner.unary::<Packet, String>("inspect-packet");
    assert_eq!(
        details.run_with(&history, packet.clone()).await.unwrap(),
        "18446744073709551615|A\0🌍|true|-123:anchor|2|4|383"
    );
    let observe = owner.unary::<Packet, Packet>("through-host");
    let echoed = observe.run_with(&history, packet.clone()).await.unwrap();
    assert_eq!(
        echoed,
        Packet {
            name: "host:A\0🌍".into(),
            ..packet.clone()
        }
    );
    owned_packets(owner, &packet).await;

    same!(
        "echo-tuple",
        (i64, String, bool, Vec<u16>),
        (i64::MIN, "tuple".into(), true, vec![0, 256, u16::MAX])
    );
    let point = |x, label: &str| Point {
        x,
        label: label.into(),
    };
    same!("echo-nested", Vec<Vec<Point>>, Vec::new());
    same!(
        "echo-nested",
        Vec<Vec<Point>>,
        vec![vec![], vec![point(1, "one")], packet.values.clone()]
    );
    for n in [
        None,
        Some(None),
        Some(Some(String::new())),
        Some(Some("present".into())),
    ] {
        same!("echo-option", Option<Option<String>>, n);
    }
    let result =
        owner.fallible::<(Result<Option<String>, Choice>,), Option<String>, Choice>("echo-result");
    for x in [None, Some(String::new()), Some("x".to_owned())] {
        assert_eq!(
            result.run_with(&history, (Ok(x.clone()),)).await.unwrap(),
            x
        );
    }
    for choice in packet.choices {
        same!("echo-choice", Choice, choice.clone());
        assert_eq!(
            result
                .run_with(&history, (Err(choice.clone()),))
                .await
                .unwrap_err()
                .domain(),
            Some(&WasmError::Application(choice))
        );
    }
    let ok = owner.fallible::<(bool,), u32, ()>("result-ok");
    let err = owner.fallible::<(bool,), (), String>("result-err");
    let unit = owner.fallible::<(bool,), (), ()>("result-unit");
    assert_eq!(ok.run_with(&history, (false,)).await.unwrap(), 42);
    assert_eq!(
        ok.run_with(&history, (true,)).await.unwrap_err().domain(),
        Some(&WasmError::Application(()))
    );
    err.run_with(&history, (false,)).await.unwrap();
    assert_eq!(
        err.run_with(&history, (true,)).await.unwrap_err().domain(),
        Some(&WasmError::Application("declared".into()))
    );
    unit.run_with(&history, (false,)).await.unwrap();
    assert_eq!(
        unit.run_with(&history, (true,)).await.unwrap_err().domain(),
        Some(&WasmError::Application(()))
    );
    same!("echo-identifier", Identifier, u64::MAX);
    same!("echo-identifier", Identifier, (1 << 53) + 1);
    let code = owner.unary::<char, u32>("char-code");
    for ch in CHARS {
        assert_eq!(code.run_with(&history, ch).await.unwrap(), ch as u32);
    }
    let codes = owner.unary::<String, Vec<u32>>("string-codes");
    for s in strings {
        let expected = s.chars().map(u32::from).collect::<Vec<_>>();
        assert_eq!(codes.run_with(&history, s).await.unwrap(), expected);
    }
    assert_eq!(
        owner
            .function::<(), (String,)>("no-args")
            .run_with(&history, ())
            .await
            .unwrap()
            .0,
        "guest"
    );
    owner
        .function::<(), ()>("no-result")
        .run_with(&history, ())
        .await
        .unwrap();

    let flat = owner.step("flat-16", move |guest, _: ()| {
        let (store, instance) = guest.parts();
        let api = Abi::new(&mut *store, &instance).map_err(binding)?;
        api.call_flat_16(store, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16)
            .map_err(binding)
    });
    assert_eq!(flat.run_with(&history, ()).await.unwrap(), 1496);
    let flat = owner.step("flat-17", move |guest, _: ()| {
        let (store, instance) = guest.parts();
        let api = Abi::new(&mut *store, &instance).map_err(binding)?;
        api.call_flat_17(
            store, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17,
        )
        .map_err(binding)
    });
    assert_eq!(flat.run_with(&history, ()).await.unwrap(), 1785);

    // Check the export names that actually completed, including macro expansions.
    // A second call of an already covered export cannot hide a missing one.
    let expected: BTreeSet<_> =
        include_str!("../../../examples/document/reference/examples/rust-abi/wit/world.wit")
            .lines()
            .filter_map(|s| {
                s.trim()
                    .strip_prefix("export ")?
                    .split_once(':')
                    .map(|p| p.0)
            })
            .collect();
    let snapshots = history.all();
    let actual: BTreeSet<_> = snapshots.iter().map(|s| s.frame.step.as_ref()).collect();
    assert_eq!(expected.len(), 59);
    assert_eq!(actual, expected);
}

async fn owned_packets(owner: &convee::wasm::Exports<Component>, packet: &Packet) {
    let echo = owner.unary::<Packet, Packet>("echo-packet");
    let mut input = packet.clone();
    let mut output = echo(input.clone()).await.unwrap();
    input.bytes.fill(17);
    input.values[0].label = "caller mutation".into();
    let grow = owner.unary::<Vec<u8>, Vec<u8>>("list-u8");
    assert_eq!(grow(vec![4; 2_000_000]).await.unwrap(), vec![4; 2_000_000]);
    assert!(same_packet(&output, packet));
    assert_eq!(output.pair.0.to_bits(), (-0.0f64).to_bits());
    output.bytes.fill(27);
    assert_eq!(&echo(packet.clone()).await.unwrap(), packet);

    // Same generator, call order and data as abi-cases.ts seeded-aggregates.
    let mut seed = 0x13579bdf_u32;
    let mut next = || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        seed
    };
    for n in 0..128 {
        let mut value = packet.clone();
        value.id = (u64::from(next()) << 32) | u64::from(next());
        value.name = NAMES[next() as usize % NAMES.len()].into();
        value.enabled = next() & 1 == 0;
        value.anchor.x = next() as i32;
        value.values = (0..next() % 8)
            .map(|_| Point {
                x: next() as i32,
                label: CHARS[next() as usize % CHARS.len()].to_string(),
            })
            .collect();
        value.choices.truncate(next() as usize % 5);
        value.bytes = (0..next() % 64).map(|_| next() as u8).collect();
        value.optional = (next() & 1 == 0).then(|| (n % 2 == 0).then(|| value.name.clone()));
        assert!(
            same_packet(&echo(value.clone()).await.unwrap(), &value),
            "packet {n}"
        );
    }
}

fn abi_packet() -> Packet {
    let point = |x, label: &str| Point {
        x,
        label: label.into(),
    };
    Packet {
        id: u64::MAX,
        name: "A\0🌍".into(),
        enabled: true,
        anchor: point(-123, "anchor"),
        values: vec![point(1, "first"), point(-2, "second")],
        choices: vec![
            Choice::None,
            Choice::Number(i64::MIN),
            Choice::Text("variant".into()),
            Choice::Points(vec![point(7, "nested")]),
        ],
        optional: Some(None),
        verdicts: vec![Ok(u32::MAX), Err("failure".into())],
        pair: (-0., "tuple".into()),
        shade: Shade::Blue,
        bytes: vec![0, 128, 255],
    }
}

#[tokio::test]
async fn a_failing_host_import_retires_the_guest_and_never_replays_the_packet() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let created = Arc::new(AtomicUsize::new(0));
    let disposed = Arc::new(AtomicUsize::new(0));
    let calls = Arc::new(AtomicUsize::new(0));
    let starts = created.clone();
    let ends = disposed.clone();
    let visits = calls.clone();
    let engine = Component::file("../../examples/document/generated/abi.component.wasm")
        .host(
            move || Ok(starts.fetch_add(1, Ordering::SeqCst)),
            move |linker| {
                let seen = visits.clone();
                linker
                    .root()
                    .func_wrap("observe", move |store, (mut p,): (Packet,)| {
                        seen.fetch_add(1, Ordering::SeqCst);
                        assert_eq!(p, abi_packet());
                        if *store.data() == 0 {
                            return Err(wasmtime::Error::msg("host failed"));
                        }
                        p.name = "second".into();
                        Ok((p,))
                    })
                    .map_err(|e| Fault::new("WASM_IMPORT", e.to_string()))
            },
        )
        .on_dispose(move |_| {
            ends.fetch_add(1, Ordering::SeqCst);
            Ok(())
        });
    let module = wasm(engine).max_restarts(1);
    let owner = module.persistent(Policy::default());
    let observe = owner.unary::<Packet, Packet>("through-host");
    let failure = observe(abi_packet()).await.unwrap_err();
    assert_eq!(failure.domain().unwrap().code(), "WASM_TRAP");
    assert_eq!(created.load(Ordering::SeqCst), 1);
    assert_eq!(disposed.load(Ordering::SeqCst), 1);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let packet = observe(abi_packet()).await.unwrap();
    assert_eq!(
        packet,
        Packet {
            name: "second".into(),
            ..abi_packet()
        }
    );
    owner.dispose().await.unwrap();
    assert_eq!(created.load(Ordering::SeqCst), 2);
    assert_eq!(disposed.load(Ordering::SeqCst), 2);
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn incorrect_aggregate_signature_releases_imports_before_a_clean_retry() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let calls = Arc::new(AtomicUsize::new(0));
    let disposed = Arc::new(AtomicUsize::new(0));
    let (seen, ends) = (calls.clone(), disposed.clone());
    let source = Component::file("../../examples/document/generated/abi.component.wasm")
        .host(
            || Ok(()),
            move |linker| {
                let counter = seen.clone();
                linker
                    .root()
                    .func_wrap("observe", move |_, (p,): (Packet,)| {
                        counter.fetch_add(1, Ordering::SeqCst);
                        Ok((p,))
                    })
                    .map_err(|e| Fault::new("WASM_IMPORT", e.to_string()))
            },
        )
        .on_dispose(move |_| {
            ends.fetch_add(1, Ordering::SeqCst);
            Ok(())
        });
    let fresh = wasm(source).fresh();
    let wrong = fresh.unary::<String, Packet>("through-host");
    let error = wrong("invalid".into()).await.unwrap_err();
    assert_eq!(error.domain().unwrap().code(), "WASM_BINDING");
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert_eq!(disposed.load(Ordering::SeqCst), 1);
    let right = fresh.unary::<Packet, Packet>("through-host");
    assert!(same_packet(
        &right(abi_packet()).await.unwrap(),
        &abi_packet()
    ));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(disposed.load(Ordering::SeqCst), 2);
}
