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
    path = Path(function["filenames"][0])
    if branches and path.is_relative_to(Path.cwd()) and path.is_file() and "tests" not in path.parts and not path.name.endswith("tests.rs"):
        groups[path, tuple(function["regions"][0][:2])].append(branches)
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
if totals["count"] == 0 or totals["count"] != totals["covered"]:
    raise SystemExit("Incomplete branch coverage")
