"""Check package contents, module boundaries and the public facade.

Rustc resolves imports for each supported feature set. This additional check
compares the reviewed top-level declarations and Cargo's resolved normal
dependencies. It deliberately leaves method signatures to the consumer tests.
"""
from pathlib import Path
import re
import subprocess
import tomllib

from parity.reference import SDK, read_table, require


def facade(path, source):
    items = []
    for prefix, name in re.findall(r"^( *)pub use ([^;]+);", source, re.M):
        if prefix and path != "convee/src/lib.rs":
            continue
        kind = "prelude" if prefix else "use"
        items.append(kind + ":" + "".join(name.split()).replace(",}", "}"))
    items.extend(
        f"{kind}:{name}" for kind, name in re.findall(
            r"^pub (?:async )?(fn|struct|type|trait|enum|mod|const) (\w+)", source, re.M
        )
    )
    items.extend(
        f"macro:{name}" for name in re.findall(r"^#\[macro_export\]\s*macro_rules! (\w+)", source, re.M)
    )
    return " ".join(sorted(items)) or "-"


def review():
    rows = read_table("exports.tsv")
    expected = {row["source"]: row["declarations"] for row in rows}
    require(len(expected) == len(rows), "duplicate export fixture")
    for crate in ("convee", "convee-macros"):
        src = SDK / crate / "src"
        require("#![deny(missing_docs)]" in (src / "lib.rs").read_text(), f"{crate} missing docs gate")
        for path in src.rglob("*.rs"):
            if path.name == "unit_tests.rs" or path.is_relative_to(src / "proofs"):
                continue
            name = path.relative_to(SDK).as_posix()
            actual = facade(name, path.read_text())
            require(actual == expected.pop(name, None), f"review exports in {name}\n{actual}")
    require(not expected, f"removed sources {sorted(expected)}")
    # An ordinary internal use must not count as an export, even when aliased.
    sample = "use hidden::T;\npub use here::{\n    A,\n    B,\n};\npub(crate) mod private;"
    require(facade("fixture", sample) == "use:here::{A,B}", "fixture parser")
    print(f"Reviewed {len(rows)} top-level Rust source inventories")


def dependencies():
    manifest = tomllib.loads((SDK / "convee/Cargo.toml").read_text())
    core = {"event-listener", "futures"}
    optional = {
        "macros": {"convee-macros"},
        "parallel": {"async-lock"},
        "wasm": {"async-lock"},
        "wasmtime": {"async-lock", "sha2", "wasmtime"},
        "tokio": {"tokio"},
        "smol": {"async-global-executor", "async-io"},
        "serde": {"serde"},
    }
    require(set(manifest["features"]) == {"default", *optional}, "unreviewed feature")
    require(manifest["features"]["default"] == ["macros"], "unexpected default runtime")
    require(set(manifest["dependencies"]) == core.union(*optional.values()), "unreviewed dependency")
    for name, deps in {"": set(), **optional}.items():
        cmd = [
            "cargo", "tree", "--locked", "-p", "convee", "--no-default-features",
            "--edges", "normal", "--prefix", "none", "--depth", "1", "--format", "{p}",
        ]
        if name:
            cmd.extend(["--features", name])
        rows = subprocess.check_output(cmd, cwd=SDK, text=True).splitlines()
        require(rows[0].startswith("convee v"), "unexpected Cargo tree")
        actual = {row.split()[0] for row in rows[1:]}
        require(actual == core | deps, f"unexpected dependency graph for {name!r}: {actual}")
    print("Core and all seven isolated feature graphs matched")


def archive(crate, unpacked):
    root = SDK / crate
    metadata = {"Cargo.lock", "Cargo.toml", "Cargo.toml.orig", ".cargo_vcs_info.json"}
    expected = {"README.md", "LICENSE"}
    expected.update(
        f.relative_to(root).as_posix()
        for f in (root / "src").rglob("*") if f.is_file()
        and not f.is_relative_to(root / "src/proofs")
    )
    actual = {p.relative_to(unpacked).as_posix() for p in unpacked.rglob("*") if p.is_file()}
    require("Cargo.toml" in actual and actual - metadata == expected, f"{crate}: {actual ^ expected}")
    require((unpacked / "LICENSE").read_bytes() == (SDK / "LICENSE").read_bytes(), crate)
    for name in expected:
        require((unpacked / name).read_bytes() == (root / name).read_bytes(), f"rewritten {name}")
    print(f"Checked {len(expected)} unchanged files and Cargo metadata for {crate}")


if __name__ == "__main__":
    review()
    dependencies()
