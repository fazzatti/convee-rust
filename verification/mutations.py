"""Require actual counterexamples for intentionally broken Rust decisions.

Every mutant builds from an isolated copy of the verified core. Command or
tool failures must never be accepted as counterexamples.
"""
import os
import re
from pathlib import Path
import shutil
import subprocess
import tempfile


SUITE = Path(__file__).resolve().parent
ROOT = SUITE.parent
DECISIONS = [
    ("!terminal && matches!", "terminal && matches!", "ownership_and_recovery_safety"),
    ("incoming <= bound - used", "incoming < bound - used", "admission_matches_unbounded_sum"),
    ("active < global && local < limit", "active <= global && local < limit", "dispatch_preserves_both_limits"),
    ("parent || (previous && !same)", "parent || (previous && same)", "direct_child_routing"),
    ("tag == 1 || tag == 2", "tag == 1", "history_respects_policy"),
    ("failed && !hook_failed", "failed || hook_failed", "recovery_and_completion"),
    ("expected==current&&active==0", "expected==current||active==0", "late_idle_events_cannot_retire_renewed_work"),
    ("Err(combine(fault,release))", "Err(combine(release,fault))", "declared_guest_failures_are_the_only_reusable_failures"),
]


def run():
    with tempfile.TemporaryDirectory() as temp:
        root = Path(temp)
        suite = root / "verification"
        suite.mkdir()
        for name in ("Cargo.toml", "Cargo.lock"):
            shutil.copy2(SUITE / name, suite / name)
        src = root / "convee" / "src"
        shutil.copytree(ROOT / "convee" / "src" / "proofs", src / "proofs")
        source = (ROOT / "convee" / "src" / "core.rs").read_text()
        for original, replacement, harness in DECISIONS:
            # Ignore rustfmt whitespace only when locating this exact expression.
            pattern = r"\s*".join(re.escape(c) for c in original if not c.isspace())
            mutated, matches = re.subn(pattern, replacement, source)
            if matches != 1:
                raise RuntimeError(f"expected one match for {original!r}, got {matches}")
            (src / "core.rs").write_text(mutated)
            cmd = ["cargo", "kani", "--harness", harness, "--output-format", "terse"]
            proc = subprocess.run(
                cmd, cwd=suite, text=True, stderr=subprocess.STDOUT,
                env={**os.environ, "CARGO_TERM_COLOR": "never"},
                stdout=subprocess.PIPE, timeout=120, check=False,
            )
            if proc.returncode == 0 or "VERIFICATION:- FAILED" not in proc.stdout or harness not in proc.stdout:
                print(proc.stdout)
                raise RuntimeError(f"no counterexample for {harness}")
            print(f"Counterexample confirmed for {harness}", flush=True)


if __name__ == "__main__":
    run()
