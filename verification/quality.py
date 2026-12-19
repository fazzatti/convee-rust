"""Report the same source-line CRAP proxy and complexity budget as tools/quality.ts."""
from collections import defaultdict
import json
import os
from pathlib import Path
import subprocess
import sys

from inventory import ROOT, sources

LIMIT = 20
METHOD = (
    "Rust source syntax before expansion. Each function, implemented method and closure starts "
    "at one. Add if, for, while, loop, let-else, ?, &&, ||, extra match arms and guards. "
    "matches! is a two-arm match. Async blocks stay in their enclosing body. "
    "Nested functions and closures are scored separately. Line coverage uses the executed "
    "LCOV lines in each source span, including overlapping spans. Macro templates are opaque. "
    "CRAP uses source line coverage as a proxy and cannot establish path coverage."
)


def check(ok, message):
    if not ok:
        raise ValueError(message)


def scan(paths):
    cmd = [
        "cargo", "run", "--locked", "--quiet", "--manifest-path",
        "verification/quality/Cargo.toml", "--", *map(str, sorted(paths)),
    ]
    functions = []
    imports = defaultdict(set)
    for row in subprocess.check_output(cmd, cwd=ROOT, text=True).splitlines():
        kind, path, *data = row.split("\t")
        if kind == "import":
            imports[path].add(data[0])
            continue
        check(kind == "function", row)
        line, column, end, name, complexity = data
        functions.append(dict(file=path, line=int(line), column=int(column),
                              end=int(end), name=name, complexity=int(complexity)))
    return functions, imports


def read_lines(source, expected, summaries=None):
    """Reject stale, duplicated or incomplete files. Uninstrumented lines never count as hits."""
    files = {}
    current = None
    totals = {}
    for raw in source.splitlines():
        if raw.startswith("SF:"):
            check(current is None, "LCOV record without terminator")
            file = (ROOT / raw[3:]).resolve().relative_to(ROOT)
            check(file in expected and file not in files, f"unexpected LCOV file {file}")
            current = files[file] = {}
        elif raw.startswith("DA:"):
            check(current is not None, "line without a file")
            line, count = map(int, raw[3:].split(",")[:2])
            check(line > 0 and count >= 0 and line not in current, f"invalid line {raw}")
            current[line] = count
        elif raw.startswith(("LF:", "LH:")):
            key = raw[:2]
            check(current is not None and key not in totals, "unexpected LCOV totals")
            totals[key] = int(raw[3:])
        elif raw == "end_of_record":
            check(current, "empty coverage record")
            if summaries is not None:
                lines = summaries[file]["lines"]
                check(totals == {"LF": lines["count"], "LH": lines["covered"]},
                      f"stale LCOV totals for {file}: {totals} vs {lines}")
            totals = {}
            current = None
    check(current is None and files.keys() == expected, "missing LCOV records")
    return files


def crap(complexity, fraction):
    check(complexity >= 1 and 0 <= fraction <= 1, "invalid CRAP inputs")
    return complexity ** 2 * (1 - fraction) ** 3 + complexity


def score(function, lines):
    start, end = function["line"], function["end"]
    complexity = function["complexity"]
    check(complexity > 0 and 0 < start <= end, function)
    hits = [lines[i] for i in range(start, end + 1) if i in lines]
    covered = sum(n > 0 for n in hits)
    fraction = covered / len(hits) if hits else 0
    return dict(function, lines=len(hits), covered=covered, lineCoverage=fraction,
                crapLineProxy=crap(complexity, fraction))


def verify_locations(items, files):
    """Compare LCOV source coordinates with the file segments in the same LLVM run.

    LF and LH are aggregate function statistics. One source line can be
    counted in overlapping functions, e.g. a closure inside a method. The
    DA records instead identify individual source lines.
    """
    for item in items:
        path = Path(item["filename"]).resolve().relative_to(ROOT)
        segments = defaultdict(list)
        for line, column, hits, counted, start, gap in item["segments"]:
            segments[line].append((counted, start, gap, hits))
        check(segments, f"no LLVM segments in {path}")
        actual = {}
        wrapped = None
        for line in range(min(segments), max(segments) + 1):
            spans = segments.get(line, [])
            skipped = spans and not spans[0][0] and spans[0][1]
            entries = [hits for counted, start, gap, hits in spans if counted and start and not gap]
            if (not skipped and wrapped is not None) or any(c and start for c, start, _, _ in spans):
                actual[line] = max([wrapped or 0, *entries])
            if spans:
                counted, _, _, hits = spans[-1]
                wrapped = hits if counted else None
        delta = sorted(actual.items() ^ files[path].items())
        check(not delta, f"LCOV and LLVM source lines disagree in {path}: {delta[:10]}")


def build(data, files, functions):
    by_file = {Path(f["filename"]).resolve().relative_to(ROOT): f["summary"] for f in data["files"]}
    check(by_file.keys() == files.keys(), "different LCOV and LLVM inventories")
    check({Path(f["file"]) for f in functions} == files.keys(), "source analysis missed files")
    locations = {(f["file"], f["line"], f["column"]) for f in functions}
    check(len(locations) == len(functions), "duplicate function locations")
    rows = []
    for path, lines in sorted(files.items()):
        summary = by_file[path]
        misses = [line for line, hits in lines.items() if not hits]
        check(lines and (not misses) == (summary["lines"]["count"] == summary["lines"]["covered"]),
              f"stale LCOV for {path}")
        rows.append(dict(file=str(path), lines=len(lines), covered=len(lines) - len(misses),
                         llvmLines=summary["lines"]["count"], llvmCovered=summary["lines"]["covered"],
                         missing=misses, branches=summary["branches"]["count"],
                         coveredBranches=summary["branches"]["covered"],
                         functions=summary["functions"]["count"],
                         coveredFunctions=summary["functions"]["covered"]))
    scores = [score(f, files[Path(f["file"])]) for f in functions]
    scores.sort(key=lambda f: (-f["crapLineProxy"], f["file"], f["line"], f["column"]))
    totals = data["totals"]
    return dict(
        methodology=METHOD, complexityLimit=LIMIT, linePercent=totals["lines"]["percent"],
        functionPercent=totals["functions"]["percent"], branchPercent=totals["branches"]["percent"],
        regionPercent=totals["regions"]["percent"], instrumentedFunctions=totals["functions"]["count"],
        analyzedFunctions=len(scores), maxComplexity=max(f["complexity"] for f in scores),
        maxCrapLineProxy=scores[0]["crapLineProxy"], unmeasured=sum(f["lines"] == 0 for f in scores),
        functions=scores, rows=rows,
    )


def publish(report, output):
    output.parent.mkdir(parents=True, exist_ok=True)
    output.write_text(json.dumps(report, indent=2) + "\n")
    headline = {k: v for k, v in report.items() if k not in ("functions", "rows", "methodology", "imports")}
    print(json.dumps(headline), flush=True)
    rows = ["## Rust source complexity and coverage", "",
            f"Highest complexity **{report['maxComplexity']}** · budget **{LIMIT}** · "
            f"{report['analyzedFunctions']} source functions and closures", "",
            "| Source | Function | Complexity | Line coverage | CRAP proxy |",
            "| --- | --- | ---: | ---: | ---: |"]
    for f in report["functions"][:10]:
        coverage = f"{f['lineCoverage']:.1%}" if f["lines"] else "no lines"
        rows.append(f"| `{f['file']}:{f['line']}` | `{f['name']}`"
                    f" | {f['complexity']} | {coverage} | {f['crapLineProxy']:.2f} |")
    rows.extend(["", METHOD, ""])
    summary = "\n".join(rows)
    print(summary, flush=True)
    if path := os.getenv("GITHUB_STEP_SUMMARY"):
        with open(path, "a") as log:
            print(summary, file=log)


def enforce(report):
    offenders = [f for f in report["functions"] if f["complexity"] > LIMIT]
    check(not offenders, f"complexity exceeds {LIMIT}: {offenders}")
    check(not report["unmeasured"], "review source functions without instrumented lines: " +
          str([(f["file"], f["line"], f["name"]) for f in report["functions"] if not f["lines"]]))
    check(all(report[k] == 100 for k in ("linePercent", "functionPercent", "branchPercent", "regionPercent")),
          "coverage below 100%")


def main(llvm_json, lcov, output):
    expected = sources()
    [data] = json.loads(llvm_json.read_text())["data"]
    summaries = {Path(f["filename"]).resolve().relative_to(ROOT): f["summary"] for f in data["files"]}
    files = read_lines(lcov.read_text(), expected, summaries)
    verify_locations(data["files"], files)
    functions, imports = scan(expected)
    print(f"Inspected {len(functions)} Rust definitions using syn", flush=True)
    for f in sorted(functions, key=lambda f: -f["complexity"])[:10]:
        print(f"{f['file']}:{f['line']} {f['name']} complexity={f['complexity']}", flush=True)
    report = build(data, files, functions)
    report["imports"] = {path: sorted(names) for path, names in sorted(imports.items())}
    publish(report, output)
    enforce(report)


if __name__ == "__main__":
    main(*map(Path, sys.argv[1:]))
