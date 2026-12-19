"""Compare an existing baseline checkout and this tree using the same Rust consumer."""
import json
import os
from pathlib import Path
import shutil
from statistics import median
import subprocess
import sys
import tempfile
import tomllib

ROOT = Path(__file__).resolve().parents[1]
ORDER = ("before", "after", "after", "before") * 3
EXPECTED = {
    *(f"{kind} {policy}" for policy in ("none", "outputs", "all")
      for kind in ("scalar", "64 KiB", "64 KiB three steps", "64 KiB readers",
                   "64 KiB editors", "64 KiB validators", "64 KiB cleanup", "64 KiB nested readers")),
    "64 KiB direct call", "64 KiB shared three steps all", "step clone", "fresh context", "named step",
    "named pipeline with hook", "five hooks", "recovery success", "recovery failure",
    "validate ten", "ten steps", "previous after ten", "typed output after ten",
    "typed read", "typed miss", "64 concurrent jobs", "warm preload", "persistent binding",
    "64 KiB binding none", "8 jobs on 2 warm workers",
}
ISOLATED = (
    "isolated 64 KiB none", "isolated 64 KiB outputs", "isolated 64 KiB all",
    "isolated 16 KiB all", "isolated 256 KiB all",
    *(f"isolated 64 KiB {kind} {policy}" for kind in ("readers", "editors", "validators", "cleanup", "nested readers")
      for policy in ("none", "outputs", "all")),
    "adoption shared return", "adoption 8 async readers", "adoption 8 native readers",
    "manual Arc 8 async readers", "manual Arc 8 native readers",
)


def build(source, scratch, *, baseline):
    """Compile in isolation, using the same locked dependencies for both checkouts."""
    profile = scratch / "verification/profile"
    for path in ("Cargo.toml", "convee", "convee-macros"):
        item = source / path
        if item.is_dir():
            shutil.copytree(item, scratch / path, ignore=shutil.ignore_patterns("target"))
        else:
            shutil.copy2(item, scratch / path)
    shutil.copytree(ROOT / "verification/profile", profile, ignore=shutil.ignore_patterns("target"))
    # Change only the local crates when measuring two different SDK versions.
    # Cargo still enforces every registry package and checksum with --locked.
    version = tomllib.loads((scratch / "Cargo.toml").read_text())["workspace"]["package"]["version"]
    current = tomllib.loads((ROOT / "Cargo.toml").read_text())["workspace"]["package"]["version"]
    lock = profile / "Cargo.lock"
    body = lock.read_text()
    for crate in ("convee", "convee-macros"):
        line = f'name = "{crate}"\nversion = "{current}"'
        if body.count(line) != 1:
            raise ValueError(f"expected one local {crate} {current} in profile lockfile")
        body = body.replace(line, f'name = "{crate}"\nversion = "{version}"')
    lock.write_text(body)
    binaries = {}
    api = ["--features", "baseline"] if baseline else []
    for mode, args in (("time", []), ("alloc", ["--features", "allocations"])):
        out = scratch / "target"
        subprocess.run(["cargo", "build", "--release", "--locked", "--target-dir", out, *api, *args],
                       cwd=profile, check=True)
        suffix = ".exe" if os.name == "nt" else ""
        binaries[mode] = scratch / (mode + suffix)
        shutil.copy2(out / "release" / ("convee-profile" + suffix), binaries[mode])
    return binaries


def sample(binary, width, workload=None):
    rows = {}
    args = [binary, workload] if workload else [binary]
    for line in subprocess.check_output(args, text=True).splitlines():
        name, iters, *values = line.split("\t")
        count = int(iters)
        if name in rows or count <= 0 or len(values) != width:
            raise ValueError(f"invalid profile row {line}")
        measurements = [int(v) for v in values]
        if min(measurements) < 0 or (width == 9 and min(measurements) == 0):
            raise ValueError(f"invalid measurements {line}")
        rows[name] = dict(count=count, totals=measurements)
    required = {workload} if workload else EXPECTED
    if rows.keys() != required:
        raise ValueError(f"unexpected workload set {rows.keys() ^ required}")
    return rows


def run_all(binary, width):
    rows = sample(binary, width)
    for workload in ISOLATED:
        rows.update(sample(binary, width, workload))
    return rows


def summarize(timings, allocations):
    if len(timings) != len(ORDER) or set(allocations) != set(ORDER):
        raise ValueError("incomplete profile")
    keys = allocations["before"].keys()
    for run in [*timings, *allocations.values()]:
        if run.keys() != keys:
            raise ValueError("workloads differ")
    summary = {}
    for name in keys:
        values = {}
        for side in allocations:
            runs = [run[name] for version, run in zip(ORDER, timings, strict=True) if version == side]
            samples = [median(r["totals"]) / r["count"] for r in runs]
            alloc = allocations[side][name]
            calls, resizes, size = [v / alloc["count"] for v in alloc["totals"]]
            values[side] = dict(medianNs=median(samples), runMediansNs=samples,
                                allocations=calls, resizes=resizes, bytes=size)
        # In ABBA order the first A pairs with the first B and the second A with the second B.
        pairs = zip(values["before"]["runMediansNs"], values["after"]["runMediansNs"], strict=True)
        deltas = [(b / a - 1) * 100 for a, b in pairs]
        summary[name] = dict(**values, pairedDeltasPercent=deltas,
                             fasterPairs=sum(d < 0 for d in deltas))
    return summary


def report(data):
    lines = ["## Rust runtime comparison", "",
             f"Baseline `{data['before'][:10]}` and candidate `{data['after'][:10]}` on one runner. "
             "Times are medians of six process medians, each with nine uninstrumented samples. "
             "Faster pairs count adjacent before/after comparisons in either order. "
             "Allocation traffic is measured separately. Rows marked adoption use new APIs in the "
             "candidate and equivalent owned operations in the baseline. Manual Arc rows use "
             "explicit shared inputs in both revisions.",
             "", "| Workload | ns/op | Time change | Faster pairs | Allocations/op | Resizes/op | Bytes/op |",
             "| --- | ---: | ---: | ---: | ---: | ---: | ---: |"]
    for name, row in data["summary"].items():
        a, b = row["before"], row["after"]
        delta = (b["medianNs"] / a["medianNs"] - 1) * 100
        lines.append(f"| {name} | {a['medianNs']:.1f} → {b['medianNs']:.1f} | {delta:+.1f}% | "
                     f"{row['fasterPairs']}/{len(row['pairedDeltasPercent'])} | "
                     f"{a['allocations']:g} → {b['allocations']:g} | {a['resizes']:g} → {b['resizes']:g} | "
                     f"{a['bytes']:g} → {b['bytes']:g} |")
    print("\n".join(lines))
    if path := os.getenv("GITHUB_STEP_SUMMARY"):
        with open(path, "a") as out:
            print("\n".join(lines), file=out)


def main(baseline):
    sources = {"before": baseline.resolve(), "after": ROOT}
    info = {k: subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=p, text=True).strip()
            for k, p in sources.items()}
    info.update(order=ORDER, rustc=subprocess.check_output(["rustc", "-Vv"], text=True))
    with tempfile.TemporaryDirectory() as temp:
        binaries = {}
        for side, src in sources.items():
            scratch = Path(temp) / side
            scratch.mkdir()
            binaries[side] = build(src, scratch, baseline=side == "before")
        timings = [run_all(binaries[side]["time"], 9) for side in ORDER]
        allocations = {side: run_all(exe["alloc"], 3) for side, exe in binaries.items()}
    info.update(timings=timings, allocations=allocations, summary=summarize(timings, allocations))
    out = ROOT / "target/profile.json"
    out.parent.mkdir(exist_ok=True)
    out.write_text(json.dumps(info, indent=2) + "\n")
    report(info)


if __name__ == "__main__":
    main(Path(sys.argv[1]))
