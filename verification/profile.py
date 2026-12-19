"""Compare an existing baseline checkout and this tree using the same Rust consumer."""
import json
import os
from pathlib import Path
import shutil
from statistics import median
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
ORDER = ("before", "after", "after", "before")


def build(source, scratch):
    """Compile in isolation, using the same locked dependencies for both checkouts."""
    profile = scratch / "verification/profile"
    for path in ("Cargo.toml", "convee", "convee-macros"):
        item = source / path
        if item.is_dir():
            shutil.copytree(item, scratch / path, ignore=shutil.ignore_patterns("target"))
        else:
            shutil.copy2(item, scratch / path)
    shutil.copytree(ROOT / "verification/profile", profile, ignore=shutil.ignore_patterns("target"))
    binaries = {}
    for mode, args in (("time", []), ("alloc", ["--features", "allocations"])):
        out = scratch / "target"
        subprocess.run(["cargo", "build", "--release", "--locked", "--target-dir", out, *args],
                       cwd=profile, check=True)
        suffix = ".exe" if os.name == "nt" else ""
        binaries[mode] = scratch / (mode + suffix)
        shutil.copy2(out / "release" / ("convee-profile" + suffix), binaries[mode])
    return binaries


def sample(binary, width):
    rows = {}
    for line in subprocess.check_output([binary], text=True).splitlines():
        name, iters, *values = line.split("\t")
        count = int(iters)
        if name in rows or count <= 0 or len(values) != width:
            raise ValueError(f"invalid profile row {line}")
        measurements = [int(v) for v in values]
        if min(measurements) < 0 or (width == 9 and min(measurements) == 0):
            raise ValueError(f"invalid measurements {line}")
        rows[name] = dict(count=count, totals=measurements)
    if not rows:
        raise ValueError("empty profile")
    return rows


def summarize(timings, allocations):
    keys = allocations["before"].keys()
    for run in [*timings, *allocations.values()]:
        if run.keys() != keys:
            raise ValueError("workloads differ")
    summary = {}
    for name in keys:
        values = {}
        for side in allocations:
            runs = [run[name] for version, run in zip(ORDER, timings, strict=True) if version == side]
            samples = [v / r["count"] for r in runs for v in r["totals"]]
            alloc = allocations[side][name]
            calls, resizes, size = [v / alloc["count"] for v in alloc["totals"]]
            values[side] = dict(medianNs=median(samples), allocations=calls, resizes=resizes, bytes=size)
        summary[name] = values
    return summary


def report(data):
    lines = ["## Rust runtime comparison", "",
             f"Baseline `{data['before'][:10]}` and candidate `{data['after'][:10]}` on one runner. "
             "Medians use uninstrumented builds. Allocation traffic is measured separately.",
             "", "| Workload | ns/op | Time change | Allocations/op | Resizes/op | Bytes/op |",
             "| --- | ---: | ---: | ---: | ---: | ---: |"]
    for name, row in data["summary"].items():
        a, b = row["before"], row["after"]
        delta = (b["medianNs"] / a["medianNs"] - 1) * 100
        lines.append(f"| {name} | {a['medianNs']:.1f} → {b['medianNs']:.1f} | {delta:+.1f}% | "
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
            binaries[side] = build(src, scratch)
        timings = [sample(binaries[side]["time"], 9) for side in ORDER]
        allocations = {side: sample(exe["alloc"], 3) for side, exe in binaries.items()}
    info.update(timings=timings, allocations=allocations, summary=summarize(timings, allocations))
    out = ROOT / "target/profile.json"
    out.parent.mkdir(exist_ok=True)
    out.write_text(json.dumps(info, indent=2) + "\n")
    report(info)


if __name__ == "__main__":
    main(Path(sys.argv[1]))
