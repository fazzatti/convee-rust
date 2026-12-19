"""Require evidence by mutation identity. A passing percentage alone can hide omissions."""
from collections import Counter
import json
import re
import sys

from reference import REF, REVISION, SDK, git, read_table, require


def inventory(rows):
    origins = Counter(r["origin"] for r in rows)
    require(origins == {"catalog": 47, "condition": 33}, f"review mutation inventory {origins}")
    require(len({r["id"] for r in rows}) == len(rows), "duplicate TypeScript mutation ID")
    modules = {r["typescript"] for r in read_table("modules.tsv")}
    mutants = {r["id"]: r["test"] for r in read_table("../runtime-mutants.tsv")}
    original = {r["source"] for r in read_table("cases.tsv") if r["kind"] == "it"}
    diagnostic = {kind + ":" + r["source"] for kind, path in
                  [("rust", "rust-reject.tsv"), ("reject", "reject.tsv")] for r in read_table(path)}
    for row in rows:
        key, src, mode = row["id"], row["file"], row["route"]
        require(src in modules and row["behavior"].strip(), key)
        if row["origin"] == "catalog":
            require(re.fullmatch(r"[a-z0-9-]+", key), key)
        else:
            require(re.fullmatch(re.escape(src) + r":[1-9]\d*", key), key)
        links = row["evidence"].split(",")
        require(len(links) == len(set(links)), key)
        for link in links:
            if mode == "mutation":
                require(link in mutants, (key, link))
            elif mode == "reference":
                require(link.startswith("ts:") and link[3:] in original, (key, link))
            elif mode == "compiler":
                require(link in diagnostic, (key, link))
            else:
                require(mode == "test" and re.fullmatch(r"sdk/\w+", link), (key, link))
    return {"origin": dict(origins), "routes": dict(Counter(r["route"] for r in rows)),
            "rust": len(mutants)}


def validate(rows, report, target):
    if target == "reference":
        expected = {r["id"]: (r["file"], r["origin"] == "catalog") for r in rows}
    else:
        require(target == "rust", target)
        expected = {r["id"]: (r["file"], r["test"]) for r in read_table("../runtime-mutants.tsv")}
    actual = report["results"]
    require(len(actual) == len(expected) == report["total"] == report["killed"], "incomplete report")
    require(Counter(r["id"] for r in actual) == Counter(expected.keys()), "different mutation IDs")
    for row in actual:
        label = row["critical"] if target == "reference" else row["test"]
        require(expected[row["id"]] == (row["file"], label), f"mismatched origin {row['id']}")
        require(row["status"] == "killed", f"undetected fault {row['id']}")


if __name__ == "__main__":
    [target] = sys.argv[1:]
    if target == "reference":
        require(git("rev-parse", "HEAD") == REVISION, "wrong reference suite")
        path = REF / ".artifacts/mutation/report.json"
    else:
        path = SDK / "target/mutation/report.json"
    rows = read_table("faults.tsv")
    summary = inventory(rows)
    validate(rows, json.loads(path.read_text()), target)
    print(f"Validated {target} mutation identities against {summary}")
