"""Compare the SDK models against the checked-in LemmaScript translations.

Each reference suite has its own global declarations (including different
Option types). Preserve the original equations and proofs inside distinct
namespaces and replace only their relative includes with the exact sources.
Run after the pinned checkout's test:formal revalidated the translations.
"""
from pathlib import Path
import re
import subprocess
from tempfile import TemporaryDirectory

from reference import HERE, REF, REVISION, git, require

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


def verify():
    require(git("rev-parse", "HEAD") == REVISION, "unexpected reference")
    require(not git("status", "--porcelain", "--", "verification", "test/formal"), "stale proofs")
    modules = "".join(reference_modules())
    bridge = (HERE / "bridge.dfy").read_text()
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
