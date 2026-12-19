"""Fail CI for missing proof families, silently disabled models or broken guide links.

These are structural checks. The verification commands still have to prove the
properties, and only a failing verifier can kill a deliberately broken decision.
"""
from pathlib import Path
import re

from mutations import MUTATIONS

SUITE = Path(__file__).resolve().parent
ROOT = SUITE.parent
SRC = ROOT / "convee" / "src"

FAMILIES = {
    "diagnostics": {"ExactCatalog", "Override", "Bounded", "BothLists"},
    "worker": {"Startup", "Step", "Progress", "NoReplay", "Reachable"},
    "batch": {"PairOrder", "RoundTripAt", "Positions", "ExactJoin", "IndependentCompletions"},
    "composition": {"FilterOne", "StrictOrder", "ExactSelection", "Append", "FirstFailureWins", "ComposedFilters", "StableConcatenation", "Derivation", "LookupConflict"},
    "context": {"EffectiveVersion", "EarlierSnapshotsSurvive", "HistoryKey", "VisiblePayloads", "ReachableHistory", "CloseFrame", "HookHistory", "IndependentCompletions", "Retention", "LatestCompletionWins"},
    "guest": {"AssetByte", "LoadPolicy", "Invariant", "BoundedNoReplay", "CleanupFailureIsTerminal"},
    "lifecycle": {"ExitTrace", "PreserveCleanup", "FailureOrder", "ErrorLane", "HookOrder"},
    "ownership": {"CloseBeforeReservation", "Invariant", "AnySchedule", "TimerCannotCrossAdmission", "ReplacementBudget"},
    "scheduling": {"WarmupPreflight", "Change", "Dispatch", "Settle", "Admit", "CancelQueued"},
    "supervision": {"Preserve", "AllSchedules", "SingleTask", "DrainOwnership", "DescendantOnly"},
}


def check(condition, message):
    if not condition:
        raise ValueError(message)


def models():
    sources = {path.stem: path for path in (SUITE / "models").glob("*.dfy")}
    check(set(sources) == FAMILIES.keys(), "review model inventory")
    count = 0
    for family, required in FAMILIES.items():
        source = re.sub(r"//[^\n]*", "", sources[family].read_text())
        check(not re.search(
            r"\b(assume|axiom|extern|include)\b|\{:\s*(verify|only|focus|options|extern)|decreases\s*\*",
            source,
        ), f"unsafe or partial verification directive in {family}")
        lemmas = set(re.findall(r"\blemma\s+(\w+)", source))
        check(required <= lemmas, f"missing {family} properties {required - lemmas}")
        count += len(lemmas)
    print(f"Model inventory covers {len(sources)} families and {count} lemmas")


def production():
    core = (SRC / "core.rs").read_text()
    paths = sorted((SRC / "proofs").glob("*.rs"))
    source = "\n".join(path.read_text() for path in paths)
    harnesses = set(re.findall(r"#\[kani::proof\]\s*(?:#\[kani::unwind\(\d+\)\]\s*)?fn (\w+)", source))
    check(len(harnesses) == source.count("#[kani::proof]"), "review proof harness attributes")
    check(harnesses == MUTATIONS.keys(), f"missing harness or control {harnesses ^ MUTATIONS.keys()}")
    check(all(MUTATIONS.values()), "each harness needs at least one negative control")
    check(not re.search(r"kani::(stub|proof_for_contract|any_modifies)", source), "review Kani substitutions")
    decisions = re.findall(r"pub\(crate\) (?:async )?fn (\w+)", core)
    for name in decisions:
        check(re.search(rf"\b{name}\(", source), f"missing Kani call to {name}")
    # Only admitted leases and nonempty queues have a release operation.
    assumptions = set(re.findall(r"kani::assume\((.*?)\);", source, re.DOTALL))
    check(assumptions == {
        "active > 0",
        "queued > 0 && local <= running && fits(running, queued, pending)",
        "queued > 0 && fits(queued, running, pending)",
    }, "review the release preconditions with each added assumption")
    print(f"Found {len(harnesses)} harnesses calling {len(decisions)} production functions")


def guides():
    guides = [
        ROOT / "README.md", ROOT / "convee" / "README.md",
        ROOT / "convee-macros" / "README.md", SUITE / "README.md",
        ROOT / "examples" / "document" / "README.md",
    ]
    guides.extend(path.parent / "README.md" for path in SRC.glob("*/mod.rs")
                  if path.parent.name != "proofs")
    for guide in guides:
        markdown = guide.read_text()
        check(markdown.startswith("# "), f"missing guide title at {guide}")
        for href in re.findall(r"\]\(([^)]+)\)", markdown):
            if href.startswith("https://"):
                continue
            target = (guide.parent / href.partition("#")[0]).resolve()
            check(target.is_relative_to(ROOT) and target.exists(), f"broken link in {guide} to {href}")
    print(f"Checked local links in {len(guides)} guides")


if __name__ == "__main__":
    models()
    production()
    guides()
