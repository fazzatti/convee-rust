"""Compare the SDK models against the checked-in LemmaScript translations.

Each reference suite has its own global declarations (including different
Option types). Preserve the original equations and proofs inside distinct
namespaces and replace only their relative includes with the exact sources.
The same job requires test:formal to reproduce and verify every translation.
"""
from pathlib import Path
import re
import subprocess
from tempfile import TemporaryDirectory

from reference import HERE, REF, REVISION, SDK, git, read_table, require

MODELS = HERE.parent / "models"
SOLVER = REF / ".artifacts/formal/dafny-4.11.0/dafny"


def reference_modules():
    include = re.compile(r'^include "([^"\n]+)"$', re.M)
    suites = sorted((REF / "test/formal").glob("*.dfy"))
    used = set()
    require(len(suites) == 7, "review composition suites")
    for suite in suites:
        def expand(match):
            path = (suite.parent / match[1]).resolve()
            require(path.is_relative_to(REF / "verification/src"), str(path))
            used.add(path)
            return path.read_text()

        yield "module TS" + suite.stem.title() + " {\n"
        yield include.sub(expand, suite.read_text())
        yield "\n}\n"
    for path in sorted((REF / "verification/src").rglob("*.dfy")):
        if path not in used:
            name = path.stem.title().replace("-", "")
            yield "module TS" + name + " {\n" + path.read_text() + "\n}\n"
            used.add(path)
    require(len(used) == 18, "review translated sources")


def declaration_inventory(bridge):
    """No translated contract or composition entry point may disappear silently."""
    laws = set(re.findall(r"^  (?:lemma|method)\s+(\w+)", bridge, re.M))
    models = {
        path.stem + "." + name
        for path in MODELS.glob("*.dfy")
        for name in re.findall(r"^  (?:lemma|method)\s+(\w+)", path.read_text(), re.M)
    }
    harnesses = {
        name
        for path in (SDK / "convee/src/proofs").glob("*.rs")
        for name in re.findall(r"#\[kani::proof\]\s*(?:#\[kani::unwind\(\d+\)\]\s*)?fn (\w+)", path.read_text())
    }
    for table, directory, pattern, count in [
        ("proofs.tsv", "verification/src", r"^(?:lemma (\w+)_ensures|method (\w+))\b", 40),
        ("composition.tsv", "test/formal", r"^(?:lemma|method) (\w+)\b", 20),
    ]:
        symbols = {
            (str(path.relative_to(REF)), next(v for v in match.groups() if v))
            for path in (REF / directory).rglob("*.dfy")
            for match in re.finditer(pattern, path.read_text(), re.M)
        }
        rows = read_table(table)
        require(len(rows) == len(symbols) == count, f"inventory count mismatch in {table}")
        for row in rows:
            key = (row["source"], row["contract"])
            require(key in symbols, f"duplicate or stale contract {key}")
            symbols.remove(key)
            require(row["agreement"] in laws or row["agreement"] == "-", f"unknown bridge for {key}")
            require(row["kani"] in harnesses or row["kani"] == "-", f"unknown harness for {key}")
            if table == "composition.tsv":
                require(row["model"] in models and "-" not in row.values(), f"missing model for {key}")
            else:
                require(len(row["scope"]) > 20, f"missing coverage explanation for {key}")
        print(f"Matched {len(rows)} declarations in {table}", flush=True)
    print(f"Checking {len(laws)} agreement laws", flush=True)


def verify():
    require(git("rev-parse", "HEAD") == REVISION, "unexpected reference")
    require(not git("status", "--porcelain", "--", "verification", "test/formal"), "stale proofs")
    modules = "".join(reference_modules())
    bridge = (HERE / "bridge.dfy").read_text()
    declaration_inventory(bridge)
    source = re.sub(r"//[^\n]*", "", modules + bridge)
    require(not re.search(
        r"\b(assume|axiom|extern|include)\b|\{:\s*(verify|only|focus|options|extern)|decreases\s*\*",
        source,
    ), "partial verification in parity comparison")
    with TemporaryDirectory() as scratch:
        translated = Path(scratch) / "reference.dfy"
        translated.write_text(modules)
        subprocess.run([
            SOLVER, "verify", "--unicode-char:false", "--allow-deprecation",
            "--verification-time-limit", "30", translated,
            *sorted(MODELS.glob("*.dfy")), HERE / "bridge.dfy",
        ], check=True, timeout=360)


if __name__ == "__main__":
    verify()
