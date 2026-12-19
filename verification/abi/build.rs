//! Derive the host interface from the same WIT file as the pinned guest.
//! Wasmtime 48.0.12 bindgen chooses u16 at exactly 256 cases, while its
//! ComponentType derive correctly requires u8. Generate just that enum here.
use std::{env, fmt::Write, fs, path::PathBuf};

fn main() {
    let path = "../../examples/document/reference/examples/rust-abi/wit/world.wit";
    println!("cargo:rerun-if-changed={path}");
    let world = fs::read_to_string(path).expect("check out the reference SDK first");
    let mut remaining = String::new();
    let mut cases = Vec::new();
    let mut count = 0;
    for line in world.lines() {
        let item = line.trim();
        if let Some(values) = item.strip_prefix("enum enum-256 {") {
            cases.extend(
                values
                    .trim_end_matches('}')
                    .split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty()),
            );
        } else if !item.starts_with("export enum-256:") {
            writeln!(remaining, "{line}").unwrap();
        }
        count += usize::from(item.starts_with("export "));
    }
    assert_eq!(count, 59);
    assert_eq!(cases.len(), 256);
    let mut out = String::from(
        r#"
        #[derive(Clone,Copy,Debug,PartialEq,Eq,wasmtime::component::ComponentType,wasmtime::component::Lower,wasmtime::component::Lift)]
        #[component(enum)]
        #[component(wasmtime_crate = convee::wasm::component::wasmtime)]
        #[repr(u8)]
        pub enum Enum256 {
    "#,
    );
    for (n, name) in cases.iter().enumerate() {
        assert_eq!(*name, format!("c{n}"));
        writeln!(out, "#[component(name = {name:?})] C{n},").unwrap();
    }
    out.push_str("}\npub const CASES:[Enum256;256]=[");
    for n in 0..256 {
        writeln!(out, "Enum256::C{n},").unwrap();
    }
    writeln!(
        out,
        r#"];
    wasmtime::component::bindgen!({{
        world: "abi",
        inline: {remaining:?},
        additional_derives: [PartialEq],
        wasmtime_crate: convee::wasm::component::wasmtime,
    }});"#
    )
    .unwrap();
    out.push_str("pub const CASES257:[Enum257;257]=[");
    for n in 0..257 {
        writeln!(out, "Enum257::C{n},").unwrap();
    }
    out.push_str("];\n");
    for n in [1, 8, 9, 16, 17, 32] {
        writeln!(out, "pub const BITS{n}:[Flags{n};{n}]=[").unwrap();
        for i in 0..n {
            writeln!(out, "Flags{n}::B{i},").unwrap();
        }
        out.push_str("];\n");
    }
    fs::write(
        PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("bindings.rs"),
        out,
    )
    .unwrap();
}
