"""Check whether existing Rust tests catch each reviewed behavior change.

One temporary build contains all alternatives. Each invocation of a test
binary runs in a fresh process with at most one enabled. The normal crates
never contain a switch. No failure to build, timeout, abort, or misleading
line of output counts as a detected mutation.
"""
from collections import defaultdict
import csv
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
SWITCH = "CONVEE_TEST_MUTATION"


def classify(case, code, output, timed_out=False):
    if timed_out:
        return "timeout"
    plain = re.sub(r"\x1b\[[0-9;]*m", "", output)
    if code == 0:
        return "survived"
    failed = re.findall(r"^test (\S+) \.\.\. FAILED$", plain, re.M)
    summaries = re.findall(
        r"^test result: FAILED\. 0 passed; 1 failed; 0 ignored; 0 measured; \d+ filtered out; finished in [0-9.]+s$",
        plain, re.M,
    )
    if code == 101 and failed == [case] and len(summaries) == 1:
        return "killed"
    return "invalid"


def catalog():
    with (ROOT / "verification/runtime-mutants.tsv").open(newline="") as f:
        cases = list(csv.DictReader(f, delimiter="\t", quoting=csv.QUOTE_NONE))
    ids = {r["id"] for r in cases}
    if len(ids) != len(cases) or len(ids) < 136 or any(not re.fullmatch("[a-z0-9-]+", v) for v in ids):
        raise ValueError("invalid or reduced fault inventory")
    return cases


def prepare(temp, cases):
    for file in ("Cargo.toml", "Cargo.lock"):
        shutil.copy2(ROOT / file, temp / file)
    for crate in ("convee", "convee-macros"):
        shutil.copytree(ROOT / crate, temp / crate, ignore=shutil.ignore_patterns("target", ".git"))
    src = temp / "convee/src"
    changes = defaultdict(list)
    for row in cases:
        path = (src / row["file"]).resolve()
        if not path.is_relative_to(src.resolve()) or path.name.endswith("tests.rs"):
            raise ValueError(path)
        changes[path].append(row)
    for path, edits in changes.items():
        code = path.read_text()
        ranges = []
        for edit in edits:
            before, after = [edit[k].replace("\\n", "\n") for k in ("before", "after")]
            if before == after or code.count(before) != 1:
                raise ValueError(f"review {path}: {edit}")
            offset = code.index(before)
            end = offset + len(before)
            # Leave a statement's terminating semicolon outside the expression.
            suffix = ""
            if before.endswith(";") and after.endswith(";"):
                before, after, suffix = before[:-1], after[:-1], ";"
            key = json.dumps(edit["id"])
            change = f"(if crate::core::switched({key}) {{ {after} }} else {{ {before} }}){suffix}"
            ranges.append((offset, end, change))
        previous = len(code)
        for start, end, change in sorted(ranges, reverse=True):
            if end > previous:
                raise ValueError(f"overlapping edits {path}:{start}")
            code = code[:start] + change + code[end:]
            previous = start
        path.write_text(code)
    with (src / "core.rs").open("a") as out:
        print(f"""
pub(crate) fn switched(id: &str) -> bool {{
    std::env::var_os("{SWITCH}").is_some_and(|value| value == id)
}}
""", file=out)


def compile_suite(temp, env):
    result = subprocess.run([
        "cargo", "test", "--locked", "-p", "convee", "--lib", "--tests", "--no-run",
        "--features", "parallel,wasm,tokio,smol,serde", "--message-format=json",
    ], cwd=temp, env=env, stdout=subprocess.PIPE, text=True, timeout=660)
    executables = set()
    for line in result.stdout.splitlines():
        record = json.loads(line)
        if record["reason"] == "compiler-message" and record["message"]["level"] == "error":
            print(record["message"]["rendered"])
        if record["reason"] == "compiler-artifact" and record["profile"]["test"] and record["executable"]:
            executables.add(record["executable"])
    result.check_returncode()
    tests = {}
    for binary in sorted(executables):
        listing = subprocess.check_output([binary, "--list"], text=True, cwd=temp, env=env)
        for name in re.findall(r"^(\S+): test$", listing, flags=re.M):
            short = name.split("::")[-1]
            if short in tests:
                raise ValueError(f"ambiguous test name {name}")
            tests[short] = (binary, name)
    return tests


def report(records, directory):
    killed = sum(row["status"] == "killed" for row in records)
    total = len(records)
    summary = {
        "score": 100 * killed / total, "killed": killed, "total": total,
        "methodology": "A passing baseline and a failed assertion in exactly the targeted test "
                       "are required. Build errors, aborts and timeouts are invalid.",
        "results": records,
    }
    directory.mkdir(parents=True, exist_ok=True)
    (directory / "report.json").write_text(json.dumps(summary, indent=2) + "\n")
    if path := os.getenv("GITHUB_STEP_SUMMARY"):
        with open(path, "a") as out:
            print(f"## Rust mutations\n\nDetected {killed} of {total} changes.\n", file=out)
            for row in records:
                if row["status"] != "killed":
                    print(f"- {row['id']} ({row['status']})", file=out)
    return summary


def run():
    cases = catalog()
    env = {**os.environ, "CARGO_TARGET_DIR": str(ROOT / "target/runtime-mutants"),
           "CARGO_TERM_COLOR": "never", "RUST_BACKTRACE": "0"}
    env.pop(SWITCH, None)
    with tempfile.TemporaryDirectory() as tmp:
        temp = Path(tmp)
        prepare(temp, cases)
        tests = compile_suite(temp, env)
        required = sorted({case["test"] for case in cases})
        for short in required:
            exe, name = tests[short]
            result = subprocess.run(
                [exe, "--exact", name, "--color", "never", "--test-threads=1"], cwd=temp, env=env,
                text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=30,
            )
            if result.returncode or f"test {name} ... ok\n" not in result.stdout:
                raise RuntimeError(f"bad baseline for {name}\n{result.stdout}")
        print(f"All {len(required)} independent baselines passed", flush=True)
        failures = []
        records = []
        directory = ROOT / "target/mutation"
        directory.mkdir(parents=True, exist_ok=True)
        for case in cases:
            exe, name = tests[case["test"]]
            try:
                result = subprocess.run(
                    [exe, "--exact", name, "--color", "never", "--test-threads=1"],
                    cwd=temp, env={**env, SWITCH: case["id"]}, timeout=30, text=True,
                    stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                )
                output = result.stdout
                status = classify(name, result.returncode, output)
            except subprocess.TimeoutExpired:
                status = "timeout"
                output = ""
            print(status, case["id"], "by", name, flush=True)
            records.append(dict(case, status=status))
            (directory / (case["id"] + ".log")).write_text(output or status)
            if status != "killed":
                print(output[-1500:])
                failures.append((case["id"], status))
        report(records, directory)
        if failures:
            raise RuntimeError(f"undetected or invalid faults: {failures}")
        print(f"Detected all {len(cases)} Rust runtime mutations across {len({c['file'] for c in cases})} files")


if __name__ == "__main__":
    run()
