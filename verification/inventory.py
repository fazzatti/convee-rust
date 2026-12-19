"""Check that coverage includes the production sources in both workspace crates."""
import json
from pathlib import Path
import re
import sys


ROOT = Path(__file__).resolve().parents[1]


def sources():
    paths = set()
    for crate in ("convee", "convee-macros"):
        for path in (ROOT / crate / "src").rglob("*.rs"):
            name = path.relative_to(ROOT)
            if path.name == "unit_tests.rs" or name.is_relative_to("convee/src/proofs"):
                continue
            code = path.read_text()
            if re.search(r"^\s*#\[.*\bcoverage\s*\(\s*off\s*\)", code, re.M):
                raise ValueError(f"disabled instrumentation in {name}")
            if re.search(r"^\s*#\[(?:tokio::)?test(?:\(|\])", code, re.M):
                raise ValueError(f"move tests from {name} into unit_tests.rs")
            if name.as_posix() == "convee/src/lib.rs":
                # This crate root only declares and re-exports items.
                if re.search(r"\b(fn|impl|static|const|macro_rules)\b", code):
                    raise ValueError("review crate root coverage after adding definitions")
                continue
            paths.add(name)
    return paths


def gaps(report, missing):
    """Find the least-missed instantiation at each affected source location."""
    groups = {}
    for function in report.get("functions", ()):
        paths = [Path(path).resolve() for path in function["filenames"]]
        regions = [r for r in function["regions"] if r[7] == 0]
        if not regions or paths[0] not in missing:
            continue
        key = (paths[0], *regions[0][:2])
        groups.setdefault(key, []).append([r for r in regions if r[4] == 0])
    for (path, line, column), candidates in groups.items():
        for start, col, end, ec, *_ in min(candidates, key=len):
            content = path.read_text().splitlines()[start - 1]
            print(f"{path.relative_to(ROOT)}:{line}:{column} missed {start}:{col}-{end}:{ec} "
                  f"{content[col - 1:col + 78]}", flush=True)


def verify(report, expected):
    files = {}
    for item in report["files"]:
        name = Path(item["filename"]).resolve().relative_to(ROOT)
        if name in files:
            raise ValueError(f"duplicate coverage entry for {name}")
        files[name] = item["summary"]
    if not expected or expected != files.keys():
        missing = sorted(map(str, expected - files.keys()))
        extra = sorted(map(str, files.keys() - expected))
        raise ValueError(f"source inventory changed, missing {missing}, extra {extra}")

    for key in ("regions", "functions", "lines", "branches"):
        total = report["totals"][key]
        count = sum(row[key]["count"] for row in files.values())
        incomplete = {name: row[key] for name, row in files.items()
                      if row[key]["covered"] != row[key]["count"]}
        if incomplete or count != total["count"] or total["covered"] != count:
            for name, details in incomplete.items():
                print(f"{name} {key}: {details}", flush=True)
            gaps(report, {ROOT / path for path in incomplete})
            raise ValueError(f"coverage mismatch for {key} {total} across {count} locations")
        if key != "branches" and any(row[key]["count"] == 0 for row in files.values()):
            raise ValueError(f"a source has no {key} counters")
    print(f"Coverage inventory matches all {len(files)} instrumented production sources")


if __name__ == "__main__":
    [data] = json.loads(Path(sys.argv[1]).read_text())["data"]
    verify(data, sources())
