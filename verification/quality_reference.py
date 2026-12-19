"""Compare the two quality tools, including cases that a green SDK cannot produce."""
from collections import Counter
import json
import math
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory

from parity.reference import REF, REVISION, SDK, git, require
from quality import LIMIT, crap, enforce, read_lines, scan, score


def fixtures(folder, cases):
    """Emit paired source spans. Synthetic hit counts never enter real coverage."""
    (folder / "src").mkdir()
    ts, rs = [], []
    records = ["SF:src/sample.ts"]
    wanted = {}
    for idx, (complexity, hits) in enumerate(cases):
        name = f"sample_{idx}"
        line = len(ts) + 1
        wanted[line] = (complexity, hits / 10)
        ts.append(f"function {name}(x: number) {{")
        rs.append(f"fn {name}(mut x: i32) -> i32 {{")
        for i in range(complexity - 1):
            ts.append(f"  if (x > {i}) {{ x += 1; }}")
            rs.append(f"  if x > {i} {{ x += 1; }}")
        records.extend([f"FNDA:1,{name}", f"BRDA:{line},0,0,1"])
        for i in range(10):
            records.append(f"DA:{len(ts) + 1},{int(i < hits)}")
            ts.append("  x += 1;")
            rs.append("  x += 1;")
        ts.extend(["  return x;", "}"])
        rs.extend(["  x", "}"])
    for ext, source in [("ts", ts), ("rs", rs)]:
        (folder / f"src/sample.{ext}").write_text("\n".join(source) + "\n")
    (folder / "coverage.lcov").write_text("\n".join([*records, "end_of_record", ""]))
    return wanted


def run_reference(folder, reason):
    config = REF / "deno.json"
    # Reuse just the TypeScript compiler environment allowlist.
    task = json.loads(config.read_text())["tasks"]["coverage"]
    [env] = [x for x in task.split() if x.startswith("--allow-env=")]
    run = subprocess.run([
        "deno", "run", "--config=" + str(config), env, "--allow-read=src,coverage.lcov",
        "--allow-write=.artifacts", REF / "tools/quality.ts",
    ], cwd=folder, capture_output=True, text=True, timeout=90)
    require(run.returncode == int(bool(reason)) and reason in run.stderr,
            f"unexpected reference exit {run.returncode}: {run.stderr}")
    return json.loads((folder / ".artifacts/quality.json").read_text())


def run_rust(folder, reason):
    path = (folder / "src/sample.rs").relative_to(SDK)
    lcov = (folder / "coverage.lcov").read_text().replace("SF:src/sample.ts", "SF:" + str(path))
    records = read_lines(lcov, {path})[path]
    definitions, _ = scan([path])
    functions = [score(f, records) for f in definitions]
    percent = 100 * sum(n > 0 for n in records.values()) / len(records)
    try:
        enforce(dict(functions=functions, unmeasured=sum(not f["lines"] for f in functions),
                     linePercent=percent, functionPercent=100, regionPercent=100, branchPercent=100))
    except ValueError as exc:
        message = {"Coverage requires": "coverage below 100%",
                   "complexity exceeds 20": "complexity exceeds 20:"}.get(reason)
        require(message and str(exc).startswith(message), str(exc))
    else:
        require(not reason, f"Rust failed to reject {reason}")
    return functions


def compare(cases, rejection=""):
    with TemporaryDirectory(dir=SDK / "target") as tmp:
        folder = Path(tmp)
        wanted = fixtures(folder, cases)
        ts = run_reference(folder, rejection)["functions"]
        rs = run_rust(folder, rejection)
        for values in [ts, rs]:
            require(Counter(f["line"] for f in values) == Counter(wanted.keys()), "function inventory")
        expected = {f["line"]: f for f in ts}
        for f in rs:
            line = f["line"]
            other = expected[line]
            require((f["complexity"], f["lineCoverage"]) == wanted[line], f)
            for k in ("complexity", "lineCoverage", "crapLineProxy"):
                require(math.isclose(f[k], other[k], rel_tol=1e-14), (line, k, f, other))
        return dict(cases=len(ts), outcome=rejection or "accepted")


def main():
    require(git("rev-parse", "HEAD") == REVISION, "unexpected reference toolkit")
    require(not git("status", "--porcelain", "--untracked-files=no"), "dirty reference toolkit")
    report = json.loads((REF / ".artifacts/quality.json").read_text())
    actual = report["functions"]
    require(actual and all(math.isclose(crap(f["complexity"], f["lineCoverage"]),
                                       f["crapLineProxy"], rel_tol=1e-14) for f in actual),
            "reference SDK CRAP scores disagree")
    require(LIMIT == 20, "review complexity budget")
    out = SDK / "target"
    out.mkdir(exist_ok=True)
    trials = [
        compare([(c, 10) for c in range(1, LIMIT + 1)]),
        compare([(c, 10) for c in range(1, LIMIT + 2)], "complexity exceeds 20"),
        compare([(c, hits) for c in range(1, LIMIT + 1) for hits in range(11)], "Coverage requires"),
    ]
    summary = dict(revision=REVISION, referenceFunctions=len(actual), trials=trials,
                   matchedScores=sum(s["cases"] for s in trials))
    print(json.dumps(summary))
    (out / "quality-comparison.json").write_text(json.dumps(summary, indent=2) + "\n")


if __name__ == "__main__":
    main()
