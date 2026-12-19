"""Audit the entire pinned TypeScript test tree and replay its BDD suites.

A passing describe block is not a case. Check leaves, including multiplicity
when a loop registers several cases under the same title. A pinned revision
and a line-level inventory keep the association with each declaration stable.
"""

from collections import Counter, defaultdict
from csv import DictReader
import os
from pathlib import Path
import re
import subprocess
import sys

HERE = Path(__file__).resolve().parent
SDK = HERE.parents[1]
REF = SDK / "examples/document/reference"
REVISION = "8309494b229c7e74bc932cfe20e8bf6e3bc59e59"


def require(ok, message):
    if not ok:
        raise ValueError(message)


def read_table(name):
    with (HERE / name).open(encoding="utf-8", newline="") as stream:
        return list(DictReader(stream, delimiter="\t", quoting=3))


def git(*args):
    return subprocess.check_output(["git", *args], cwd=REF, text=True).strip()


def inventory():
    require(git("rev-parse", "HEAD") == REVISION, "review and pin the reference revision")
    require(not git("status", "--porcelain", "--untracked-files=no"), "dirty TypeScript source")
    expected = {}
    files = git("ls-files", "*.test.ts").splitlines()
    for path in files:
        lines = (REF / path).read_text().splitlines()
        if path.startswith("test/types/"):
            expected[f"{path}:1"] = ("positive", None)
        owner = None
        for number, line in enumerate(lines, 1):
            key = f"{path}:{number}"
            if re.match(r"\s*it\s*\(", line):
                expected[key] = ("it", None)
            if match := re.match(r"\s*//\s*@ts-expect-error\s+(.+)", line):
                expected[key] = ("reject", match[1])
            if match := re.search(r"const (fresh|persistent)Contracts:", line):
                owner = match[1]
            if match := re.match(r"\s+(\w+): exact<", line):
                expected[key] = ("wit", f"{owner}.{match[1]}")

    rows = read_table("cases.tsv")
    seen = set()
    for row in rows:
        key, kind = row["source"], row["kind"]
        require(key not in seen and key in expected, f"duplicate or stale row {key}")
        seen.add(key)
        want_kind, label = expected[key]
        require(kind == want_kind and (not label or label == row["contract"]), key)
        require(bool(row["contract"]) and (int(row["cases"]) > 0) == (kind == "it"), key)
    require(seen == expected.keys(), f"missing declarations {expected.keys() - seen}")
    require({r["source"].split(":")[0] for r in rows} == set(files), "unclassified test file")
    counts = Counter(r["kind"] for r in rows)
    require(counts == dict(it=495, reject=147, wit=118, positive=7), counts)
    print(f"Inventory covers all {len(files)} TypeScript test files at {REVISION}: {counts}", flush=True)
    return rows


def leaves(output):
    # Deno 2.9.6 pretty output has a path per step in parallel mode. The
    # three serial suites have one level of indentation below describe().
    path = None
    parallel = defaultdict(list)
    for line in output.splitlines():
        if header := re.fullmatch(r"running \d+ tests? from \./(.+\.test\.ts)", line):
            path = header[1]
        if step := re.fullmatch(r"\./(.+\.test\.ts) => (.+) \.\.\. ok \(.+?\)", line):
            parallel[step[1]].append(step[2])
        elif child := re.fullmatch(r"  (\S.*) \.\.\. ok \(.+?\)", line):
            require(path, "test without file")
            yield path, child[1]
    for path, paths in parallel.items():
        parents = set()
        for title in paths:
            parts = title.split(" ... ")
            parents.update(" ... ".join(parts[:i]) for i in range(1, len(parts)))
        for title in paths:
            if title not in parents:
                yield path, title.split(" ... ")[-1]


def check_outcomes(rows, results):
    observed = Counter(results)
    for row in rows:
        if row["kind"] != "it":
            continue
        path = row["source"].split(":")[0]
        title = row["contract"]
        count = int(row["cases"])
        if count == 1:
            require(observed[path, title] > 0, f"missing {path} {title}")
            observed[path, title] -= 1
        else:
            pattern = ".+?".join(re.escape(s) for s in re.split(r"\$\{[^}]+\}", title))
            matches = [k for k in observed if k[0] == path and re.fullmatch(pattern, k[1])]
            total = sum(observed[k] for k in matches)
            require(total == count, f"{path} {title}: expected {count}, got {total}")
            for key in matches:
                del observed[key]
    require(not +observed, f"unmatched tests {+observed}")
    require(len(results) == 1032, "reference suite shrank")


def run_task(task):
    result = subprocess.run(
        ["deno", "task", task], cwd=REF, env={**os.environ, "NO_COLOR": "1"},
        text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=600,
    )
    if result.returncode:
        print(result.stdout)
        result.check_returncode()
    output = re.sub(r"\x1b\[[0-9;]*m", "", result.stdout)
    print(task, output.strip().splitlines()[-1], flush=True)
    return output


def replay():
    rows = inventory()
    results = []
    run_task("test:types")
    for task in ("test", "test:architecture", "test:resources", "test:tooling"):
        output = run_task(task)
        require(re.search(r"^ok \| \d+ passed \(\d+ steps\) \| 0 failed ", output, re.M), task)
        results.extend(leaves(output))
    check_outcomes(rows, results)
    print(f"Verified {len(results)} individual BDD cases. No unclassified or missing cases.", flush=True)
    for task in ("test:consumer", "test:depth", "test:stress", "docs:examples"):
        run_task(task)


if __name__ == "__main__":
    if sys.argv[1:] == ["--inventory"]:
        inventory()
    else:
        replay()
