"""Check package contents, module boundaries and the public facade.

Rustc resolves imports for each supported feature set. This additional check
compares the reviewed top-level declarations and Cargo's resolved normal
dependencies. It deliberately leaves method signatures to the consumer tests.
"""
from pathlib import Path
import re
import subprocess
import tomllib

from inventory import sources
from parity.reference import SDK, read_table, require
from quality import scan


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


# Cross-module references are checked before cfg selection. The execution
# modules share typed callbacks. Optional backends are always leaves.
LAYERS = {
    "core": "",
    "error": "core",
    "context": "core error runtime step",
    "runtime": "context error step",
    "ownership": "context core runtime step",
    "plugin": "context core error step",
    "step": "context core error ownership plugin runtime",
    "guest": "error",
    "pipe": "context core error plugin step",
    "batch": "context core error ownership runtime step",
    "concurrent": "batch context error step",
    "parallel": "batch context core error ownership plugin runtime step",
    "wasm": "context core error ownership step",
}


def layers(paths, imports):
    lib = (SDK / "convee/src/lib.rs").read_text()
    modules = set(re.findall(r"^(?:pub )?mod (\w+);", lib, re.M))
    require(set(LAYERS) == modules, f"review layers {modules ^ set(LAYERS)}")
    owners = {m: m for m in modules}
    for module, items in re.findall(r"^pub use (\w+)::([^;]+);", lib, re.M):
        if module == "convee_macros":
            continue
        require(module in modules, module)
        for name in re.findall(r"\w+", items):
            require(owners.setdefault(name, module) == module, f"ambiguous import {name}")
    graph = {m: set() for m in modules}
    for path in paths:
        if path.parts[0] != "convee":
            continue
        source = Path(path.parts[2]).stem
        require(source in modules, f"unknown module in {path}")
        code = (SDK / path).read_text()
        # Relative paths within one component are fine. Use crate:: for
        # references across components, including aliases and re-exports.
        prefix = r"super::" * (len(path.parts) - 2 - (path.name == "mod.rs"))
        for line in code.splitlines():
            line = line.strip()
            if line.startswith("//"):
                continue
            require(not re.search(r"\b" + prefix + r"|\bconvee::|\buse crate as\b", line),
                    f"use a crate-qualified import in {path}: {line}")
        for name in imports.get(path.as_posix(), set()):
            target = owners.get(name)
            require(target is not None, f"unresolved crate import in {path}: {name}")
            if target != source:
                graph[source].add(target)
        unexpected = graph[source] - set(LAYERS[source].split())
        require(not unexpected, f"forbidden dependency from {source} to {sorted(unexpected)} in {path}")
    return graph


def review_layers():
    paths = sources()
    _, imports = scan(paths)
    graph = layers(paths, imports)
    total = sum(len(deps) for deps in graph.values())
    print(f"Reviewed {total} directed dependency edges across {len(graph)} Rust modules")


def dependencies():
    manifest = tomllib.loads((SDK / "convee/Cargo.toml").read_text())
    macros = tomllib.loads((SDK / "convee-macros/Cargo.toml").read_text())
    package = tomllib.loads((SDK / "Cargo.toml").read_text())["workspace"]["package"]
    require(set(macros["dependencies"]) == {"syn", "quote", "proc-macro2"}, "macro dependency")
    require(manifest["dependencies"]["convee-macros"]["version"] == "=" + package["version"],
            "macro and SDK versions must be released together")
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


def crate_sources(crate):
    """Map every shipped author-written file to its original in this checkout."""
    root = SDK / crate
    files = {"README.md": root / "README.md", "LICENSE": root / "LICENSE",
             "Cargo.toml.orig": root / "Cargo.toml"}
    files.update({
        f.relative_to(root).as_posix(): f
        for f in (root / "src").rglob("*") if f.is_file()
        and not f.is_relative_to(root / "src/proofs")
        and (f.suffix == ".rs" or f.name == "README.md")
    })
    return files


def archive(crate, unpacked):
    metadata = {"Cargo.lock", "Cargo.toml", ".cargo_vcs_info.json"}
    expected = crate_sources(crate)
    actual = {p.relative_to(unpacked).as_posix() for p in unpacked.rglob("*") if p.is_file()}
    require({"Cargo.toml", "Cargo.toml.orig", "Cargo.lock"} <= actual
            and actual - metadata == set(expected), f"{crate}: {(actual - metadata) ^ set(expected)}")
    package = tomllib.loads((SDK / "Cargo.toml").read_text())["workspace"]["package"]
    published = tomllib.loads((unpacked / "Cargo.toml").read_text())
    require(published["package"]["name"] == crate, f"incorrect name for {crate}")
    for key, value in package.items():
        require(published["package"][key] == value, f"{crate} metadata mismatch for {key}")
    require(not any(k in published for k in ("test", "example", "bench", "bin")), crate)
    for name, dep in published.get("dependencies", {}).items():
        require("path" not in dep and "git" not in dep, f"non-registry dependency {name}")
    require((unpacked / "LICENSE").read_bytes() == (SDK / "LICENSE").read_bytes(), crate)
    for name, original in expected.items():
        require((unpacked / name).read_bytes() == original.read_bytes(), f"rewritten {name}")
    print(f"Checked {len(expected)} unchanged files and Cargo metadata for {crate}")


if __name__ == "__main__":
    review()
    review_layers()
    dependencies()
