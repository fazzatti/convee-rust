"""Exercise the actual packaged crates through an independent application."""

import json
import os
import re
import subprocess
import tarfile
import tempfile
import tomllib
from pathlib import Path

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
    assert (path / "README.md").is_file()
    return path


def snippets(source):
    return re.findall(r"^```rust\n(.*?)^```", source.read_text(), re.S | re.M)


def rejected(source, code, artifact):
    process = subprocess.run(
        [
            "rustc",
            "--edition=2024",
            "--crate-name=consumer",
            "--emit=metadata",
            "--error-format=json",
            "--extern", f"convee={artifact}",
            "-L", f"dependency={artifact.parent}",
            "-",
        ],
        input=source,
        text=True,
        capture_output=True,
    )
    errors = [json.loads(line) for line in process.stderr.splitlines()]
    assert process.returncode != 0, source
    codes = [e["code"]["code"] for e in errors if e.get("code")]
    if code not in codes:
        print("Unexpected diagnostic", codes, source.splitlines()[1], "expected", code, flush=True)
        print("\n".join(e["message"][:180] for e in errors[:2]), flush=True)
        return False
    print("Rejected as expected", code, source.splitlines()[1], flush=True)
    return True


if __name__ == "__main__":
    os.chdir(ROOT)
    run("cargo", "package", "--workspace", "--locked", "--no-verify")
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
[dependencies]
convee = {{ path = "../{sdk.name}" }}
[patch.crates-io]
convee-macros = {{ path = "../{macros.name}" }}
""")
        (app / "src/main.rs").write_text("fn main() {}\n")
        os.chdir(app)
        os.environ["CARGO_TARGET_DIR"] = str(TARGET)
        for name, source in [("quickstart", ROOT / "README.md"), ("attributes", macros / "README.md")]:
            (example,) = snippets(source)
            (app / "examples" / f"{name}.rs").write_text(example)
            run("cargo", "run", "--offline", "--example", name)
        output = run("cargo", "build", "--offline", "--message-format=json", capture_output=True)
        items = [json.loads(line) for line in output.stdout.splitlines()]
        (artifact,) = [
            Path(path) for item in items if item.get("target", {}).get("name") == "convee"
            for path in item["filenames"] if path.endswith(".rlib")
        ]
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
            ("#[step] fn check(n: u8) -> Result<u8,u8> { Err(n) } #[pipe] fn flow(){ pipe(check) } let _ = flow.with_plugin(plugin().recover(|x:u8|x)).steps().check().with_plugin(plugin().recover(|x:u8|x));", "E0277"),
        ]:
            results.append(rejected("use convee::prelude::*;\nfn main() { " + source + " }\n", code, artifact))
        assert all(results), "compile-fail diagnostic mismatch"
