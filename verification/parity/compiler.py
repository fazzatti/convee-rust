"""Require an actual rustc rejection at the linked line for each TS negative.

Compile in groups to reuse Wasmtime's generated bindings. Never count a broken
build, a diagnostic on a different line or a panic as an expected rejection.
The test source lives only for the duration of cargo check.
"""
from collections import defaultdict
import json
from pathlib import Path
import subprocess
import tempfile

from reference import SDK, read_table, require

ABI = SDK / "verification/abi"
HEADER = r"""
#![allow(unused)]
use convee::{prelude::*, wasm::{Exports, component::{Component, wasmtime}}};
fn sync_only<D: convee::Unit<Mode=convee::Immediate>>(_: Step<D>) {}
mod bindings {
    use super::wasmtime;
    include!(concat!(env!("OUT_DIR"), "/bindings.rs"));
}
use bindings::*;
mod document {
    use super::wasmtime;
    wasmtime::component::bindgen!({
        world: "document",
        path: "../../examples/document/wit",
        wasmtime_crate: convee::wasm::component::wasmtime,
    });
}
"""
ABI_PARAMETERS = """
api: &Abi, doc: &document::Document, store: &mut wasmtime::Store<()>,
packet: Packet, owner: &Exports<Component>
"""
CONTROL = r"""
sync_only(pipe(step(|x: u8| x)));
let _: u64 = api.call_echo_u64(&mut *store, 1u64).unwrap();
let _: Vec<u64> = api.call_list_u64(&mut *store, &[]).unwrap();
let _: u32 = doc.call_count_words(&mut *store, "one").unwrap();
let _ = owner.unary::<Packet, Packet>("echo-packet")
    .with_plugin(plugin().on_output(|value: Packet| value));
let flow = concurrent(step(|s: String| s.len()))
    .split(|w, s: String| w.job(s)).join(|n| n);
let _: usize = flow(String::new()).await.unwrap();
let _ = parallel(worker(step(|s: String| s.len())))
    .split(|w, s: String| w.job(s)).join(|n| n);
let many = concurrent(step(|n: u8| n)).split(|w, v: Vec<u8>| w.jobs(v)).join_values();
let _: Vec<u8> = many(vec![1, 2]).await.unwrap();
let shared = step_mut(|n:&mut u8| *n += 1).with_plugin(plugin().edit_input(|n:&mut u8| *n += 1));
let _: std::sync::Arc<u8> = shared.run_shared(1u8).unwrap();
let read = step_ref(|n:&u8| *n).with_plugin(plugin().inspect_output(|_:&u8| {}));
let _: std::sync::Arc<u8> = read.run_shared(std::sync::Arc::new(1u8)).unwrap();
"""


def check(file, cases):
    program = HEADER + f"async fn valid({ABI_PARAMETERS}) {{\n{CONTROL}\n}}\n"
    expectations = {}
    for index, case in enumerate(cases):
        params = ABI_PARAMETERS if case["target"] == "abi" else ""
        program += f"async fn invalid_{index}({params}) {{\n"
        expectations[program.count("\n") + 1] = case
        program += case["expression"] + "\n}\n"
    file.write_text(program)
    result = subprocess.run([
        "cargo", "check", "--offline", "--locked", "--manifest-path", str(ABI / "Cargo.toml"),
        "--target-dir", str(SDK / "target"), "--message-format=json", "--test", file.stem,
    ], capture_output=True, text=True, timeout=240)
    if not cases:
        if result.returncode:
            print(result.stdout[-4000:], result.stderr[-1000:])
        result.check_returncode()
        return []
    require(result.returncode == 101, f"invalid cases returned {result.returncode}")
    observed = defaultdict(set)
    for line in result.stdout.splitlines():
        record = json.loads(line)
        if record["reason"] != "compiler-message":
            continue
        diagnostic = record["message"]
        if diagnostic["level"] != "error":
            continue
        code = (diagnostic["code"] or {}).get("code")
        sites = [
            span["line_start"] for span in diagnostic["spans"]
            if span["is_primary"] and Path(span["file_name"]).name == file.name
        ]
        require(code and sites and set(sites) <= expectations.keys(), str(diagnostic)[:600])
        for number in sites:
            observed[number].add(code)
    failures = []
    for line, case in expectations.items():
        if case["code"] not in observed[line]:
            failures.append(f"{case['source']} expected {case['code']}, "
                            f"observed {sorted(observed[line])} in {case['expression']}")
    return failures


def run():
    expected = {r["source"] for r in read_table("cases.tsv") if r["kind"] == "reject"}
    rows = read_table("reject.tsv")
    require(len(rows) == len(expected) == 147, "review negative inventory")
    require({r["source"] for r in rows} == expected, "unpaired compiler case")
    require(all(r["target"] in ("abi", "sdk") for r in rows), "invalid target")
    native = read_table("rust-reject.tsv")
    require(len({r["source"] for r in native}) == len(native) == 41, "Rust boundary inventory")
    cases = rows + native
    with tempfile.NamedTemporaryFile(dir=ABI / "tests", prefix="contract_", suffix="_integration.rs",
                                     delete=False) as stub:
        path = Path(stub.name)
    try:
        check(path, [])
        failures = []
        for offset in range(0, len(cases), 20):
            failures.extend(check(path, cases[offset:offset+20]))
        require(not failures, "unexpected compiler results\n" + "\n".join(failures))
    finally:
        path.unlink(missing_ok=True)
    print(f"Verified {len(rows)} paired + {len(native)} Rust compiler rejections, including generated WIT bindings")


if __name__ == "__main__":
    run()
