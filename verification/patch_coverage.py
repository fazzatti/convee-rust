"""Check the TypeScript patch target against Rust's instrumented production lines."""
import json
import os
from pathlib import Path
import re
import subprocess
import sys

from inventory import ROOT, sources
from quality import check, read_lines


def git(*args):
    return subprocess.check_output(["git", *args], cwd=ROOT, text=True).strip()


def baseline(ref):
    # A new default branch has no prior commit. Use the empty tree for that event.
    if ref == "0" * 40:
        return git("hash-object", "-t", "tree", os.devnull)
    commit = git("rev-parse", "--verify", "--end-of-options", ref + "^{commit}")
    return git("merge-base", commit, "HEAD")


def additions(diff):
    changed = set()
    for line in diff.split("\n"):
        if not line.startswith("@@"):
            continue
        match = re.match(r"^@@ -\d+(?:,\d+)? \+(\d+)(?:,(\d+))? @@", line)
        check(match, f"malformed hunk: {line}")
        start, count = int(match[1]), int(match[2] or 1)
        check(not count or start > 0, line)
        added = set(range(start, start + count))
        check(not (changed & added), f"overlapping hunks: {line}")
        changed.update(added)
    return changed


def changes(base, paths):
    # Query per path to support spaces, new files and filenames with non-ASCII bytes.
    names = [":(literal)" + str(p) for p in sorted(paths)]
    git("ls-files", "--error-unmatch", "--", *names)
    check(not git("diff", "--name-only", "HEAD", "--", *names), "commit production changes first")
    for path, name in zip(sorted(paths), names, strict=True):
        diff = git("diff", "--no-renames", "--no-color", "--no-ext-diff", "--no-textconv",
                   "--text", "--unified=0", base, "HEAD", "--", name)
        if diff:
            yield path, additions(diff)


def measure(deltas, files):
    details = []
    total = covered = 0
    for name, lines in deltas:
        check(name in files, f"missing coverage for {name}")
        hits = files[name]
        scoped = lines & hits.keys()
        misses = sorted(n for n in scoped if not hits[n])
        details.append(dict(file=str(name), changed=len(lines), instrumented=sorted(scoped),
                            missing=misses, outsideInstrumentation=sorted(lines - scoped)))
        total += len(scoped)
        covered += len(scoped) - len(misses)
    return dict(lines=total, covered=covered, missed=total - covered,
                percent=100 * covered / total if total else None, files=details)


def summary(report):
    total, hits = report["lines"], report["covered"]
    if total:
        text = f"{hits}/{total} changed instrumented lines covered ({report['percent']:.2f}%)."
    else:
        text = "No instrumented production lines changed."
    skipped = sum(len(row["outsideInstrumentation"]) for row in report["files"])
    return (f"## Patch coverage\n\n{text} {skipped} changed source lines have no line counter. "
            f"Base {report['base'][:12]} · head {report['head'][:12]}.\n")


def enforce(report):
    gaps = {row["file"]: row["missing"] for row in report["files"] if row["missing"]}
    check(not gaps and report["covered"] == report["lines"], f"uncovered patch lines: {gaps}")


def main(lcov, output, ref):
    paths = sources()
    base = baseline(ref)
    report = measure(changes(base, paths), read_lines(lcov.read_text(), paths))
    report.update(base=base, head=git("rev-parse", "HEAD"), target=100, threshold=0)
    output.write_text(json.dumps(report, indent=2) + "\n")
    text = summary(report)
    print(text, flush=True)
    if path := os.getenv("GITHUB_STEP_SUMMARY"):
        with open(path, "a") as stream:
            stream.write(text)
    enforce(report)


if __name__ == "__main__":
    main(Path(sys.argv[1]), Path(sys.argv[2]), os.environ.get("PATCH_BASE", "origin/main"))
