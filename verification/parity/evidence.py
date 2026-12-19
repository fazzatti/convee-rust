"""Validate links to actual Rust passes, negative diagnostics and the WIT world."""
from collections import Counter
from pathlib import Path
import re
import sys

from reference import REF, SDK, read_table, require


def targets():
    cases = read_table("cases.tsv")
    rows = read_table("routes.tsv")
    require([c["source"] for c in cases] == [r["source"] for r in rows], "stale parity routes")
    negatives = {r["source"] for r in read_table("reject.tsv")}
    rust = {r["source"] for r in read_table("rust-reject.tsv")}
    tools = {
        "wit": "verification/abi/tests/abi_integration.rs",
        "architecture": "verification/architecture.py",
        "package": "verification/consumer.py",
        "formal": "verification/audit.py",
        "mutation": "verification/runtime_mutations.py",
    }
    hits = Counter()
    required = {"abi": set(), "sdk": set()}

    def check_links(key, links):
        for link in links:
            if link.startswith("reject:"):
                require(link.removeprefix("reject:") in negatives, (key, link))
            elif link.startswith("rust:"):
                require(link.removeprefix("rust:") in rust, (key, link))
            elif link.startswith("tool:"):
                name = link.removeprefix("tool:")
                require(name in tools and (SDK / tools[name]).is_file(), (key, link))
            else:
                suite, _, name = link.partition("/")
                require(suite in required and re.fullmatch(r"\w+", name), (key, link))
                required[suite].add(name)

    for case, row in zip(cases, rows, strict=True):
        key, kind = case["source"], case["kind"]
        route, scope = row["route"], row["scope"]
        links = row["evidence"].split(",")
        require(None not in row and scope and len(links) == len(set(links)), key)
        if kind == "reject":
            require(route == "compiler" and links == ["reject:" + key], key)
        elif kind == "positive":
            require(route == "compiler" and all("/" in x for x in links), key)
        elif kind == "wit":
            require(route == "abi" and links == [
                "abi/canonical_abi_round_trips_on_both_sides_of_an_import", "tool:wit",
            ], key)
        else:
            hits[route] += int(case["cases"])
            require(route in {"native", "adapted", "reference"}, key)
            require((scope == "-") == (route == "native"), f"missing scope at {key}")
        require((links == ["-"]) == (route == "reference"), key)
        if route == "reference":
            continue
        check_links(key, links)
    originals = {c["source"] for c in cases if c["kind"] == "it"}
    for row in read_table("capabilities.tsv"):
        key, links = row["capability"], row["evidence"].split(",")
        require(len(links) == len(set(links)), f"duplicate capability evidence {key}")
        if row["route"] == "reference":
            require(all(x.startswith("ts:") and x[3:] in originals for x in links), key)
        else:
            check_links(key, links)
    # A mapped Rust mutation also needs a passing test in the ordinary SDK suite.
    mutants = {r["id"]: r["test"] for r in read_table("../runtime-mutants.tsv")}
    for row in read_table("faults.tsv"):
        links = row["evidence"].split(",")
        if row["route"] == "mutation":
            check_links(row["id"], ["sdk/" + mutants[link] for link in links])
        elif row["route"] != "reference":
            check_links(row["id"], links)
    require(hits == {"native": 415, "adapted": 586, "reference": 31}, f"review routes {hits}")
    print(f"Checked {len(rows)} routes, BDD cases by scope: {dict(hits)}")
    return required


def wit():
    world = (REF / "examples/rust-abi/wit/world.wit").read_text()
    names = re.findall(r"^\s*export\s+([\w-]+):\s*func\(", world, re.M)
    require(len(names) == len(set(names)) == 59, "review ABI surface")
    camel = {re.sub(r"-(.)", lambda m: m[1].upper(), name) for name in names}
    expected = Counter(f"{owner}.{name}" for owner in ("fresh", "persistent") for name in camel)
    observed = Counter(r["contract"] for r in read_table("cases.tsv") if r["kind"] == "wit")
    require(observed == expected, f"WIT type inventory mismatch {expected - observed}, {observed - expected}")
    print("Matched 59 exports to both sets of TypeScript type assertions")


def passed(suite, log):
    names = targets()[suite]
    results = Counter(re.findall(r"^test (?:\w+::)*(\w+) \.\.\. ok$", log, re.M))
    require(results and names, f"no {suite} execution")
    require(not re.search(r" \.\.\. (?:ignored|FAILED)|test result: FAILED", log), "incomplete run")
    require("test result: ok." in log, "missing libtest summary")
    bad = {n: results[n] for n in names if results[n] != 1}
    require(not bad, f"{suite} linked tests must run and pass exactly once: {bad}")
    print(f"All {len(names)} linked {suite} tests passed once among {sum(results.values())} Rust tests")


if __name__ == "__main__":
    if sys.argv[1:] == ["reference"]:
        targets()
        wit()
    else:
        passed(sys.argv[1], Path(sys.argv[2]).read_text())
