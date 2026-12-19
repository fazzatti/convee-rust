"""Reconcile each pinned TypeScript source, public declaration and policy with its evidence."""
from collections import Counter
import json
from pathlib import Path
import re
import sys

import faults
from reference import REF, REVISION, SDK, git, read_table, require


SCHEMAS = {
    "surface": "entry export kind declaration capability",
    "members": "declaration member capability rust",
    "capabilities": "capability route source rust evidence semantics",
    "modules": "typescript rust capabilities",
    "errors": "declaration code route rust capability semantics",
    "abi": "case route exports",
    "faults": "id file origin route evidence behavior",
    "checks": "kind name jobs route policy",
    "tools": "source task rust",
    "support": "source route task jobs scope",
}
ROUTES = {"native", "adapted", "compiler", "reference"}
EXTERNAL = {("task", "package:publish"), ("publish", "publish"), ("policy", "upload")}
JS_ABI = {"invalid-javascript-inputs", "javascript-coercions"}


def split(cell):
    items = cell.split(",")
    require(all(items) and len(items) == len(set(items)), f"empty or duplicate link {cell}")
    return set(items)


def exact(area, actual, expected):
    left, right = Counter(actual), Counter(expected)
    require(left == right, f"{area}: missing {right - left}, unexpected {left - right}")


def load_tables():
    tables = {}
    for name, fields in SCHEMAS.items():
        rows = read_table(name + ".tsv")
        require(rows and list(rows[0]) == fields.split(), f"review schema of {name}")
        for i, row in enumerate(rows, 2):
            require(None not in row and all(v and v == v.strip() for v in row.values()),
                    f"{name}:{i} malformed row")
        tables[name] = rows
    return tables


def api(manifest, config, tables):
    owners, members = set(), set()
    for d in manifest["declarations"]:
        # Overloads can repeat a declaration, but not change its owner.
        owners.add((d["name"], d["path"]))
        members.update((d["name"], m) for m in d["members"])
    entries = manifest["entries"]
    exact("entry points", (x["entry"] for x in entries), config["exports"].keys())
    symbols = []
    for item in entries:
        entry = item["entry"]
        if not item["exported"]:
            require(entry == "./workers/entry", f"empty export map {entry}")
            symbols.append((entry, "-", "bootstrap"))
        for export in item["exported"]:
            require(isinstance(export["typeOnly"], bool), f"unknown export kind {export}")
            symbols.append((entry, export["name"], "type" if export["typeOnly"] else "value"))
    rows = tables["surface"]
    exact("exports", ((r["entry"], r["export"], r["kind"]) for r in rows), symbols)
    exact("declarations", ((r["export"], r["declaration"]) for r in rows
                           if r["kind"] != "bootstrap"), owners)
    for row in rows:
        if row["kind"] == "bootstrap":
            require(row["declaration"] == config["exports"][row["entry"]].removeprefix("./")
                    and row["capability"] == "bootstrap", row)
    exact("direct members", ((r["declaration"], r["member"]) for r in tables["members"]), members)
    return {"entries": len(entries), "exports": dict(Counter(k for _, _, k in symbols)),
            "direct_members": len(members), "declarations_with_members": len({n for n, _ in members})}


def files(tracked, tables):
    cases = {r["source"].partition(":")[0] for r in read_table("cases.tsv")}
    proofs = {r["source"] for r in read_table("proofs.tsv")}
    composition = {r["source"] for r in read_table("composition.tsv")}
    modules = [r["typescript"] for r in tables["modules"]]
    exact("production TypeScript", modules,
          (p for p in tracked if p.startswith("src/") and p.endswith(".ts")
           and not p.endswith(".test.ts")))
    groups = {
        "modules": modules, "test_files": cases, "formal_sources": proofs,
        "translations": {p + ".gen" for p in proofs}, "composition": composition,
        "tools_and_fixtures": [r["source"] for r in tables["tools"]],
        "support": [r["source"] for r in tables["support"]],
    }
    exact("tracked files", (p for group in groups.values() for p in group), tracked)
    return {k: len(v) for k, v in groups.items()}


def capabilities(tables, rust):
    rows = tables["capabilities"]
    used = {r["capability"] for k in ("members", "surface", "errors") for r in tables[k]}
    for row in tables["modules"]:
        used.update(split(row["capabilities"]))
    exact("capabilities", (r["capability"] for r in rows), used)
    by_name = {r["capability"]: r for r in rows}
    for row in rows:
        require(row["route"] in ROUTES, row)
        if row["route"] == "reference":
            require(row["source"] == "-" and row["capability"] in {"vite", "wire", "bootstrap"}, row)
            continue
        path, _, name = row["source"].partition("#")
        require(path in rust and name and re.search(r"\b" + re.escape(name) + r"\b", rust[path]), row)
    for row in tables["modules"]:
        group = [by_name[n] for n in split(row["capabilities"])]
        if all(r["route"] == "reference" for r in group):
            require(row["rust"] == "-", row)
        else:
            require(split(row["rust"]) <= rust.keys(), row)
    return by_name


def errors(tables, by_name, rust):
    codes = set()
    for module in tables["modules"]:
        path = module["typescript"]
        if path.endswith("/error.ts") or path == "src/error/index.ts":
            for code in re.findall(r'"([A-Z]{2,5}_[0-9A-Z_]+|UNEXPECTED)"', (REF / path).read_text()):
                codes.add((path, code))
    rows = tables["errors"]
    exact("error codes", ((r["declaration"], r["code"]) for r in rows), codes)
    diagnostics = {prefix + ":" + r["source"]: r["code"] for prefix, name in
                   [("reject", "reject.tsv"), ("rust", "rust-reject.tsv")] for r in read_table(name)}
    for r in rows:
        dest, cap = r["rust"], by_name[r["capability"]]
        require(r["route"] in ROUTES, r)
        if r["route"] == "compiler":
            require(any(diagnostics.get(link) == dest for link in split(cap["evidence"])), r)
        elif r["route"] == "reference":
            require(dest == "-" and cap["route"] == "reference", r)
        else:
            require((dest == r["code"]) == (r["route"] == "native"), r)
            require(any(f'"{dest}"' in src for src in rust.values()), r)
    return dict(Counter(r["route"] for r in rows))


def abi(rows):
    profile = json.loads((REF / "test/fixtures/wasm-abi-profile.json").read_text())
    exact("ABI cases", (r["case"] for r in rows), profile["cases"])
    world = (REF / "examples/rust-abi/wit/world.wit").read_text()
    functions = re.findall(r"^\s*export\s+([\w-]+):\s*func\(", world, re.M)
    exports = set()
    for row in rows:
        if row["case"] in JS_ABI:
            require(row["route"] == "reference" and row["exports"] == "-", row)
        else:
            require(row["route"] == "native", row)
            exports.update(split(row["exports"]))
    exact("WIT exports", exports, functions)
    return {"exports": len(exports), "cases": dict(Counter(r["route"] for r in rows)),
            "excluded": profile["excluded"]}


def jobs(path):
    source = path.read_text().split("\njobs:\n", 1)[1]
    names = re.findall(r"^  ([\w-]+):$", source, re.M)
    require(names and len(set(names)) == len(names), f"review jobs in {path}")
    return set(names)


def quality(config, tables):
    tasks = set(config["tasks"])
    checks = tables["checks"]
    inventory = {"task": tasks, "policy": {"project", "patch", "upload"}}
    for name in ("ci", "publish"):
        inventory[name] = jobs(REF / ".github/workflows" / (name + ".yml"))
    exact("quality policies", ((r["kind"], r["name"]) for r in checks),
          ((kind, name) for kind, names in inventory.items() for name in names))
    policies = (REF / ".codecov.yml").read_text()
    for section in ("project", "patch"):
        require(re.search(rf"^    {section}:\n      default:\n        target: 100%\n        threshold: 0%$",
                          policies, re.M), f"review {section} target")
    available, linked = jobs(SDK / ".github/workflows/ci.yml"), set()
    for row in checks:
        require(row["route"] in {"adapted", "both", "external"}, row)
        external = (row["kind"], row["name"]) in EXTERNAL
        require(external == (row["jobs"] == "-") == (row["route"] == "external"), row)
        if not external:
            linked.update(split(row["jobs"]))
    exact("Rust jobs", linked, available)
    for row in tables["tools"] + tables["support"]:
        require(row["task"] in tasks, row)
        if "rust" in row:
            for link in split(row["rust"]):
                target = (SDK / link).resolve()
                require(target.is_relative_to(SDK) and target.exists(), row)
        else:
            require(row["route"] in {"external", "both", "adapted", "reference"}, row)
            if row["route"] == "external":
                require(row["task"] == "package:publish" and row["jobs"] == "-", row)
            else:
                require(split(row["jobs"]) <= available, row)
    return {k: len(v) for k, v in inventory.items()}


def audit(manifest, tables):
    require(git("rev-parse", "HEAD") == REVISION, "wrong reference revision")
    require(not git("status", "--porcelain", "--untracked-files=no"), "dirty reference")
    tracked = git("ls-files").splitlines()
    config = json.loads((REF / "deno.json").read_text())
    rust = {r["source"]: (SDK / r["source"]).read_text() for r in read_table("exports.tsv")}
    counts = files(tracked, tables)
    surface = api(manifest, config, tables)
    by_name = capabilities(tables, rust)
    return {
        "revision": REVISION, "version": config["version"], "tracked": len(tracked),
        "files": counts, "public": surface, "checks": quality(config, tables),
        "capabilities": dict(Counter(c["route"] for c in by_name.values())),
        "mutations": faults.inventory(tables["faults"]),
        "errors": errors(tables, by_name, rust), "abi": abi(tables["abi"]),
    }


if __name__ == "__main__":
    from overview import write_report
    raw = Path(sys.argv[1]).read_text()
    data = load_tables()
    result = audit(json.loads(raw), data)
    print(json.dumps(result, indent=2))
    write_report(result, data, raw)
