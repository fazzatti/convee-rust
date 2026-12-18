"""Gate LLVM branch outcomes and print the locations of missing outcomes."""
import json
import sys
from pathlib import Path

data = json.loads(Path(sys.argv[1]).read_text())["data"][0]
totals = data["totals"]["branches"]
print("Branch totals", totals)
for source in data["files"]:
    counts = source["summary"]["branches"]
    missing = counts["count"] - counts["covered"]
    if not missing:
        continue
    file = Path(source["filename"])
    lines = file.read_text().splitlines()
    print(file.relative_to(Path.cwd()), missing)
    for start, col, end, end_col, yes, no, *_ in source["branches"]:
        if yes and no:
            continue
        print(f"    {start}:{col} true={yes} false={no}", lines[start - 1].strip()[:120])
if totals["count"] == 0 or totals["count"] != totals["covered"]:
    raise SystemExit("Incomplete branch coverage")
