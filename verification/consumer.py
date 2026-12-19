"""Exercise the actual packaged crates through an independent application."""

import hashlib
import json
import os
import re
import subprocess
import tarfile
import tempfile
from time import perf_counter
import tomllib
from pathlib import Path

from architecture import archive

ROOT = Path(__file__).resolve().parents[1]
VERSION = tomllib.loads((ROOT / "Cargo.toml").read_text())["workspace"]["package"]["version"]
TARGET = ROOT / "target" / "consumer"


def run(*cmd, **kwargs):
    print(*cmd, flush=True)
    return subprocess.run(cmd, text=True, check=True, **kwargs)


def extract(name, dest):
    with tarfile.open(ROOT / "target" / "package" / f"{name}-{VERSION}.crate") as package:
        package.extractall(dest, filter="data")
    path = dest / f"{name}-{VERSION}"
    archive(name, path)
    return path


def snippets(source):
    return re.findall(r"^```rust\n(.*?)^```", source.read_text(), re.S | re.M)


def rejected(source, code):
    Path("src/main.rs").write_text(source)
    process = subprocess.run(
        ["cargo", "check", "--offline", "--message-format=json", "--bin", "convee-consumer"],
        text=True,
        capture_output=True,
    )
    messages = [json.loads(line) for line in process.stdout.splitlines()]
    errors = [msg["message"] for msg in messages if msg["reason"] == "compiler-message" and msg["message"]["level"] == "error"]
    assert process.returncode != 0, source
    codes = [e["code"]["code"] for e in errors if e.get("code")]
    if code not in codes and not any(e["message"] == code for e in errors):
        print("Unexpected diagnostic", codes, source.splitlines()[1], "expected", code, flush=True)
        print("\n".join(e["message"][:180] for e in errors[:2]), flush=True)
        return False
    print("Rejected as expected", code, source.splitlines()[1], flush=True)
    return True


def depth():
    """Check the same flat and single-child nesting depths as tools/type-depth.ts."""
    cases = ['#![recursion_limit = "1024"]', 'use convee::prelude::*;']
    for size in (10, 25, 50, 100):
        for mode in ("sync", "async"):
            for shape in ("flat", "nested"):
                start = "step(|x: u32| x + 1)" if shape == "flat" else "step(|x: u32| x)"
                if mode == "async":
                    start += ".as_async()"
                modifier = "async " if mode == "async" else ""
                suffix = ".await" if mode == "async" else ""
                cases.append(f"{modifier}fn {shape}_{size}_{mode}() {{")
                cases.append(f"let node = {start};")
                cases.append("let graph = pipe(node.clone());")
                for _ in range(1, size):
                    graph = "graph.then(node.clone())" if shape == "flat" else "pipe(graph)"
                    cases.append(f"let graph = {graph};")
                cases.append(f"let output: u32 = graph(1){suffix}.unwrap();")
                expected = size + 1 if shape == "flat" else 1
                cases.append(f"assert_eq!(output, {expected});")
                cases.append("}")
    cases.append("fn main() {}")
    Path("src/main.rs").write_text("\n".join(cases))
    start = perf_counter()
    run("cargo", "check", "--offline", "--quiet", env={
        **os.environ, "RUST_MIN_STACK": "33554432", "RUSTFLAGS": "-A dead_code",
    })
    summary = dict(passed=True, elapsedMs=(perf_counter() - start) * 1000, sizes=[10, 25, 50, 100],
                   shapes=["flat", "nested"], modes=["sync", "async"])
    (TARGET / "depth.json").write_text(json.dumps(summary, indent=2) + "\n")
    print("Checked 16 external consumer graphs through depth 100", summary, flush=True)


if __name__ == "__main__":
    os.chdir(ROOT)
    run("cargo", "package", "--workspace", "--locked")
    with tempfile.TemporaryDirectory() as tmp:
        dest = Path(tmp)
        sdk = extract("convee", dest)
        macros = extract("convee-macros", dest)
        app = dest / "app"
        (app / "src").mkdir(parents=True)
        (app / "examples").mkdir()
        (app / "Cargo.toml").write_text(f"""
[package]
name = "convee-consumer"
version = "0.0.0"
edition = "2024"
[workspace]
[profile.dev]
debug = 0
[features]
async-guide = ["dep:tokio", "convee/tokio"]
runtime = ["async-guide", "convee/serde", "convee/wasmtime", "convee/parallel", "convee/smol"]
[dependencies]
tokio = {{ version = "1", features = ["macros", "rt-multi-thread", "time"], optional = true }}
convee = {{ path = "../{sdk.name}" }}
[patch.crates-io]
convee-macros = {{ path = "../{macros.name}" }}
""")
        (app / "src/main.rs").write_text("fn main() {}\n")
        os.chdir(app)
        os.environ["CARGO_TARGET_DIR"] = str(TARGET)
        quickstart, batch = snippets(ROOT / "README.md")
        (attributes,) = snippets(macros / "README.md")
        for name, example, flags, output in [
            ("quickstart", quickstart, [], "Plain 2 / headline 3"),
            ("attributes", attributes, [], ""),
            ("batch", batch, ["--features", "async-guide"], "Rust steps / 4 words"),
        ]:
            (app / "examples" / f"{name}.rs").write_text(example)
            result = run("cargo", "run", "--offline", "--example", name, *flags, stdout=subprocess.PIPE)
            if result.stdout.strip() != output:
                raise ValueError(f"incorrect {name} output {result.stdout!r}")
        run("cargo", "check", "--offline")
        depth()
        results = []
        for source, code in [
            ("let _ = pipe(step(|x: u8| x)).then(step(|x: String| x));", "E0271"),
            ("let _ = step(|x: u8| x).with_plugin(plugin());", "E0277"),
            ("let _ = step(|x: u8| x).with_plugin(plugin().on_input(|x: String| x));", "E0631"),
            ("let _ = step(|x: u8| x).as_async().with_plugin(plugin().async_input(|s: String, _: Context| async move { Ok::<_, ()>(s) }));", "E0277"),
            ("let _ = step(|x: u8| x).with_plugin(plugin().async_output(|x: u8, _: Context| async move { Ok::<_, ()>(x) }));", "E0271"),
            ("let _ = try_step(|x: u8| Err::<u8,_>(x)).with_plugin(plugin().recover(|_: u8| String::new()));", "E0271"),
            ("let _ = step_with(|v: u8, _: &Context<String>| v).run_with(&Context::new(()), 1);", "E0308"),
            ("let _ = concurrent(step(|n: u8| n)).split(|w, _: ()| w.job(true));", "E0308"),
            ("let _ = concurrent(step(|n: u8| n)).split(|w, _: ()| w.job(1)).join(|_: bool| ());", "E0631"),
            ("let _ = plugin().on_finally(|| {}).on_finally(|| {});", "E0599"),
            ("let _ = pipe(step(|x: u8| x)).steps().last().previous();", "E0599"),
            ("let _ = try_step(|i: u8| Err::<u8,_>(i)).with_plugin(plugin().recover(|n: u8| n)).without_plugin(\"recover\");", "E0599"),
            ("trait HasDb {} #[step] fn read<S: HasDb>(ctx: &Context<S>) {} let _ = read.run_with(&Context::new(()), ());", "E0277"),
            ("#[step] fn check(n: u8) -> Result<u8,u8> { Err(n) } #[pipe] fn flow(){ pipe(check) } let _ = flow.with_plugin(plugin().recover(|x:u8|x)).steps().check().with_plugin(plugin().recover(|x:u8|x));", "E0271"),
            ("let _ = try_step(|x: u8| Err::<u8,u8>(x)).with_plugin(plugin().on_error(|x: u8| Err::<u8,u16>(x.into()))).with_plugin(plugin().recover(|x: u8| x));", "E0631"),
            ("#[pipe] fn invalid() {}", "a named pipeline cannot be empty"),
            ("#[pipe] fn invalid() { first; pipe(second); }", "use a named step or a named pipeline"),
            ("#[pipe] fn invalid() { let x = first; second; }", "use a named step or a named pipeline"),
            ("#[step] fn one(n: u8) -> u8 { n } #[step] fn two(s: String) -> String { s } "
             "#[pipe] fn mismatch() { one; two; }", "E0271"),
            ("#[pipe] fn invalid(x: u8) { pipe(x) }", "named pipes take no arguments"),
            ("#[pipe] fn invalid() { pipe(step(|x: u8| x)) }", "use a named step or a named pipeline"),
            ("#[pipe] async fn invalid() { pipe(item) }", "declare a plain fn with inferred pipeline types"),
            ("#[step] fn invalid(a: &Context, b: &Context) {}", "only one context can be injected"),
            ("#[step] fn invalid(c: &mut Context) {}", "take &Context<S> and use application state for controlled mutation"),
            ("fn get_id()->&'static str { \"id\" } #[step(id = get_id())] fn dynamic() {}", "E0015"),
            ("#[plugin(error)] fn bad(e: u8, input: &mut u8) -> u8 { e }", "borrow the effective input as &T in an error hook"),
            ("#[plugin(error)] fn bad(e: u8, input: u8) -> u8 { e }", "borrow the effective input as &T in an error hook"),
            ("#[plugin(input)] fn bad(x: &str, y: u8) {}", "too many value parameters for this hook"),
            ("#[plugin] impl Rules { #[input] fn a(&self,x:&u8){} #[input] fn b(&self,x:&u8){} }", "duplicate hook"),
            ("trait Read {} trait Write {} impl Read for () {} #[derive(Clone)] struct P; "
             "#[plugin] impl P { #[input] fn read<S: Read>(&self,x:&u8,c:&Context<S>){} "
             "#[output] fn write<App: Write>(&self,x:&u8,c:&Context<App>){} } "
             "let _ = step(|v:u8|v).with_plugin(P).run_with(&Context::new(()),1);", "E0277"),
            ("let _ = pipe(step(|x: u8| x)).steps().last().edit(|_| step(|v: u8| v.to_string()));", "E0271"),
            ("let _ = step(|x: std::rc::Rc<u8>| *x);", "E0277"),
            ("let _ = step(|x: u8| std::rc::Rc::new(x));", "E0277"),
            ("let _ = step(|x: u8| x).with_plugin(plugin().on_finally(|| {})).run(true);", "E0308"),
            ("let _ = concurrent(step(|x:u8| x)).split(|h, v: u8| h.job(v).with_context((), Capture::None));", "E0599"),
        ]:
            results.append(rejected("use convee::prelude::*;\nfn main() { " + source + " }\n", code))
        assert all(results), "compile-fail diagnostic mismatch"
        # Test a real dependent binary across optional backends. Do not
        # reuse the deliberate compiler failure left in the previous step.
        (app / "src/main.rs").write_text("fn main() {}\n")
        (app / "tests").mkdir()
        (app / "tests/package_integration.rs").write_bytes(
            (ROOT / "verification/package_integration.rs").read_bytes()
        )
        run("cargo", "test", "--offline", "--features", "runtime", "--test", "package_integration",
            env={**os.environ, "CARGO_TARGET_DIR": str(ROOT / "target")})
        archives = {}
        for folder in [sdk, macros]:
            pack = ROOT / "target/package" / (folder.name + ".crate")
            archives[folder.name] = {
                "sha256": hashlib.sha256(pack.read_bytes()).hexdigest(),
                "bytes": pack.stat().st_size,
                "files": sorted(str(p.relative_to(folder)) for p in folder.rglob("*") if p.is_file()),
            }
        summary = dict(version=VERSION, archives=archives, examples=["quickstart", "attributes", "batch", "package_integration"],
                       compilerRejections=len(results), passed=True)
        (TARGET / "packages.json").write_text(json.dumps(summary, indent=2) + "\n")
