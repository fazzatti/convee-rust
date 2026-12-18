"""Gate LLVM branch outcomes and print the missing outcomes per function."""
import json
import sys
from collections import defaultdict
from pathlib import Path

data = json.loads(Path(sys.argv[1]).read_text())["data"][0]
totals = data["totals"]["branches"]
print("Branch totals", totals)
groups = defaultdict(list)
for function in data["functions"]:
    branches = function.get("branches", [])
    if branches:
        groups[Path(function["filenames"][0]), tuple(function["regions"][0][:2])].append(branches)
for (file, start), instances in sorted(groups.items()):
    def missed(branches):
        return sum((not b[4]) + (not b[5]) for b in branches)
    best = min(instances, key=missed)
    if missed(best):
        lines = file.read_text().splitlines()
        print(file.relative_to(Path.cwd()), start, missed(best))
        for line, col, _, _, yes, no, *_ in best:
            if yes and no:
                continue
            print(f"    {line}:{col} true={yes} false={no}", lines[line - 1].strip()[:120])
regions = defaultdict(list)
for function in data["functions"]:
    measured = [r for r in function["regions"] if r[7] == 0]
    if measured:
        key = (Path(function["filenames"][0]), tuple(measured[0][:2]))
        regions[key].append(measured)
for (file, start), instances in sorted(regions.items()):
    best = max(instances, key=lambda rows: sum(bool(r[4]) for r in rows))
    if any(not r[4] for r in best):
        lines = file.read_text().splitlines()
        for line, col, _, _, hits, *_ in best:
            if hits == 0:
                print(f"Missed region {file.name} {line}:{col}", lines[line - 1].strip()[:90])
if totals["count"] == 0 or totals["count"] != totals["covered"]:
    raise SystemExit("Incomplete branch coverage")
