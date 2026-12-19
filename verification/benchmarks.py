"""Require every TypeScript workload in the Rust benchmark and preserve raw trends."""
import json
import math
import os
from pathlib import Path
import statistics
import subprocess

from parity.reference import SDK, require

OUT = SDK / "target"
EXPECTED = {
    "direct callback baseline", "async step fresh context",
    "ten sync raw steps", "three nested async pipes",
    *(f"sync step: capture={mode}, hooks={n}"
      for mode in ("none", "outputs", "all") for n in (0, 1, 5, 20)),
}


def index(report):
    rows = report["benches"]
    by_name = {row["name"]: row for row in rows}
    require(len(rows) == len(by_name) and by_name.keys() == EXPECTED,
            f"duplicate or changed workload: {EXPECTED ^ by_name.keys()}")
    return by_name


def compare(rust, deno):
    left, right = index(rust), index(deno)
    rows = []
    for name, item in left.items():
        samples = item["samplesNs"]
        require(len(samples) == 15 and item["iterations"] > 0, name)
        require(all(math.isfinite(t) and t > 0 for t in samples), name)
        require(statistics.median(samples) == item["medianNs"], name)
        require(min(samples) == item["minNs"] and max(samples) == item["maxNs"], name)
        [result] = right[name]["results"]
        avg = result["ok"]["avg"]
        require(math.isfinite(avg) and avg >= 0, name)
        rows.append(dict(name=name, rustMedianNs=item["medianNs"], denoAvgNs=avg))
    return rows


def main():
    rust = json.loads((OUT / "bench.json").read_text())
    deno = json.loads((OUT / "typescript-bench.json").read_text())
    rows = compare(rust, deno)
    info = dict(
        rustc=subprocess.check_output(["rustc", "-Vv"], text=True),
        deno=subprocess.check_output(["deno", "--version"], text=True),
        target=rust["arch"], cpu=deno.get("cpu"), rows=rows,
    )
    (OUT / "trends.json").write_text(json.dumps(info, indent=2) + "\n")
    lines = ["## Runtime benchmarks", "", "Both harnesses ran the same 16 workload shapes. "
             "Sampling and optimization differ. Compare each column to its own earlier runs.",
             "", "| Workload | Rust median ns/op | Deno mean ns/op |", "| --- | ---: | ---: |"]
    for row in rows:
        lines.append(f"| {row['name']} | {row['rustMedianNs']:.2f} | {row['denoAvgNs']:.2f} |")
    print("\n".join(lines))
    if path := os.getenv("GITHUB_STEP_SUMMARY"):
        with open(path, "a") as out:
            print("\n".join(lines), file=out)


if __name__ == "__main__":
    main()
