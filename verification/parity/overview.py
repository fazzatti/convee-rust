"""Build a reviewer index from the same rows that passed the parity audit."""
from collections import Counter
import json
import os
from pathlib import Path

from reference import REVISION, SDK, read_table


def table(headings, rows):
    def line(values):
        return "| " + " | ".join(str(v).replace("|", "\\|") for v in values) + " |"
    return [line(headings), line(["---"] * len(headings)), *map(line, rows), ""]


def write_report(result, tables, raw):
    root = SDK / "target/parity"
    root.mkdir(parents=True, exist_ok=True)
    (root / "reference.json").write_text(raw)
    (root / "report.json").write_text(json.dumps(result, indent=2) + "\n")
    baseline = f"https://github.com/fazzatti/convee/blob/{REVISION}/"
    sdk = "https://github.com/fazzatti/convee-rust/blob/" + os.getenv("GITHUB_SHA", "feat/rust-sdk") + "/"
    caps = {r["capability"]: r for r in tables["capabilities"]}
    tests = Counter()
    for case, mapping in zip(read_table("cases.tsv"), read_table("routes.tsv"), strict=True):
        if case["kind"] == "it":
            tests[mapping["route"]] += int(case["cases"])

    def code(name):
        return chr(96) + name + chr(96)

    def dest(name):
        cap = caps[name]
        if cap["route"] == "reference":
            return cap["rust"]
        return f'[{code(cap["rust"])}]({sdk}{cap["source"].partition("#")[0]})'

    def source(row):
        return f'[{code(row["export"])}]({baseline}{row["declaration"]})'

    public = result["public"]
    totals = public["exports"]
    summary = [
        "# Convee SDK parity", "",
        f'[TypeScript {result["version"]}]({baseline}deno.json) · '
        f'[Rust verification guide]({sdk}verification/README.md#sdk-parity)', "",
        f'{result["tracked"]} files across {public["entries"]} package entries. '
        f'{totals["value"]} runtime exports, {totals["type"]} type exports, '
        f'one worker bootstrap and {public["direct_members"]} directly declared members.', "",
        "Native means the capability has a Rust counterpart. Adapted covers differences in semantics or APIs. "
        "Compiler marks static checks. Reference keeps host-specific behavior in the original suite.", "",
        *table(["Scope", "Capabilities", "Error codes", "BDD cases"], [
            (route, result["capabilities"].get(route, 0), result["errors"].get(route, 0),
             tests.get(route, 0)) for route in ("native", "adapted", "compiler", "reference")
        ]),
        "Counts describe mapping scope. Consult the execution jobs for test results. "
        "The sdk-parity artifact includes the full index, raw declarations and evidence tables.", "",
    ]
    if "GITHUB_STEP_SUMMARY" in os.environ:
        with Path(os.environ["GITHUB_STEP_SUMMARY"]).open("a") as stream:
            stream.write("\n".join(summary))
    out = [
        *summary, "## Runtime exports", "",
        *table(["Entry", "TypeScript", "Rust or host", "Scope"], [
            (code(r["entry"]), source(r) if r["kind"] == "value" else "module side effects",
             dest(r["capability"]), caps[r["capability"]]["route"])
            for r in tables["surface"] if r["kind"] != "type"
        ]),
        "## Semantics and evidence", "",
        *table(["Capability", "Behavior", "Evidence"], [
            (code(k), r["semantics"], "<br>".join(map(code, r["evidence"].split(","))))
            for k, r in caps.items()
        ]),
        "## Errors", "",
        *table(["TypeScript", "Scope", "Rust", "Meaning"], [
            (code(r["code"]), r["route"], code(r["rust"]), r["semantics"]) for r in tables["errors"]
        ]),
        "## Verification and delivery", "",
        *table(["Kind", "Name", "Scope", "Jobs", "Policy"], [
            (r["kind"], code(r["name"]), r["route"], r["jobs"].replace(",", ", "), r["policy"])
            for r in tables["checks"]
        ]),
        "## Fault detection", "",
        "A mutation link points to a Rust change exercising the same behavior. The two implementations "
        "can use different failure mechanisms. Compiler and test links cover other native contracts.", "",
        *table(["TypeScript mutation", "Route", "Evidence", "Behavior"], [
            (code(r["id"]), r["route"], "<br>".join(map(code, r["evidence"].split(","))),
             r["behavior"]) for r in tables["faults"]
        ]),
        "## Component ABI", "",
        "The original profile excludes " + ", ".join(result["abi"]["excluded"]) + ".", "",
        *table(["Case", "Scope", "WIT functions"], [
            (r["case"], r["route"], r["exports"].replace(",", ", ")) for r in tables["abi"]
        ]),
        "## Type exports", "",
        *table(["Entry", "Type", "Capability", "Rust or host"], [
            (code(r["entry"]), source(r), code(r["capability"]), dest(r["capability"]))
            for r in tables["surface"] if r["kind"] == "type"
        ]),
        "## Direct members", "",
        "Each row identifies one direct member name. Overloads and inherited members can share names.", "",
        *table(["Declaration", "Member", "Capability", "Rust or host"], [
            (code(r["declaration"]), code(r["member"]), r["capability"], r["rust"])
            for r in tables["members"]
        ]),
    ]
    (root / "overview.md").write_text("\n".join(out))
