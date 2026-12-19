"""Require a real proof obligation to fail for each known model fault.

Run this only after verifying the unmodified models. Separate namespaces
allow all mutants to use the same solver invocation without sharing symbols.
"""
import csv
from pathlib import Path
import re
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent


def verify(solver, scratch):
    with (HERE / "model-mutants.tsv").open(newline="") as stream:
        cases = list(csv.DictReader(stream, delimiter="\t", quoting=csv.QUOTE_NONE))
    models = {file.stem: file.read_text() for file in (HERE / "models").glob("*.dfy")}
    if set(models) != {row["model"] for row in cases} or len(cases) < 30:
        raise ValueError("missing model controls")
    files = {}
    for n, case in enumerate(cases):
        source = models[case["model"]]
        start, change = case["before"], case["after"]
        if source.count(start) != 1 or start == change:
            raise ValueError(f"review fault {case}")
        broken = source.replace(start, change)
        body, count = re.subn(r"^module \w+ \{", f"module Fault{n} {{", broken, flags=re.M)
        if count != 1:
            raise ValueError(f"invalid module {case}")
        file = scratch / f"control{n}.dfy"
        file.write_text(body)
        files[file.name] = case["fault"]
    command = [solver, "verify", "--verification-time-limit", "30", "--error-limit", "0", *files]
    run = subprocess.run(command, cwd=scratch, text=True, stdout=subprocess.PIPE,
                         stderr=subprocess.STDOUT, timeout=300)
    lines = run.stdout.splitlines()
    # No type, parse, timeout or resource error may be treated as a proof failure.
    rejected = set()
    for line in lines:
        if re.search(r"timed out|out of resource|inconclusive|internal error", line, re.I):
            raise RuntimeError(line)
        if match := re.search(r"(control\d+\.dfy)\(\d+,\d+\): Error: (.+)", line):
            problem = match[2].lower()
            if re.search(r"postcondition|invariant|assertion|precondition", problem):
                rejected.add(match[1])
    if (run.returncode == 0 or rejected != files.keys()
            or not re.search(r"finished with \d+ verified, [1-9]\d* errors?", run.stdout)):
        print(run.stdout[:2400], "\n", run.stdout[-1000:])
        raise ValueError(f"unconfirmed model faults: {[files[f] for f in files.keys() - rejected]}")
    print(f"Dafny rejected all {len(rejected)} model faults across {len(models)} families")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp:
        verify(Path(sys.argv[1]).resolve(), Path(tmp))
