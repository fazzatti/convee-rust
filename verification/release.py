"""Check release identity, resume a partial upload safely and verify public docs.

Network probes are read-only. Cargo and GitHub writes live only in the release
workflow. This file never reads registry credentials.
"""
import argparse
from enum import Enum, auto
import hashlib
import io
import json
import os
from pathlib import Path
import re
import subprocess
import tarfile
from time import monotonic, sleep
import tomllib
from urllib.error import HTTPError, URLError
from urllib.request import Request, urlopen

from architecture import crate_sources

ROOT = Path(__file__).resolve().parents[1]
PAIR = ("convee-macros", "convee")
AGENT = "convee-release (https://github.com/fazzatti/convee-rust)"


def check(condition, message):
    if not condition:
        raise ValueError(message)


def release(root=ROOT):
    manifest = tomllib.loads((root / "Cargo.toml").read_text())
    version = manifest["workspace"]["package"]["version"]
    check(re.fullmatch(r"(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)", version),
          "expected a stable x.y.z version")
    for name in PAIR:
        package = tomllib.loads((root / name / "Cargo.toml").read_text())
        check(package["package"]["name"] == name and package["package"]["version"] == {"workspace": True},
              f"{name} must use the workspace version")
        if name == "convee":
            check(package["dependencies"]["convee-macros"]["version"] == "=" + version,
                  "SDK and macro dependency versions differ")
    changelog = (root / "CHANGELOG.md").read_text()
    sections = re.split(r"^## (.+)$", changelog, flags=re.M)
    check(len(sections) >= 3 and sections[1] == version and sections[2].strip(),
          "first release note must match the workspace version")
    return version, sections[2].strip()


def fetch(url, missing=False):
    request = Request(url, headers={"User-Agent": AGENT, "Accept": "*/*"})
    try:
        with urlopen(request, timeout=30) as response:
            check(response.url.startswith("https://"), "insecure redirect")
            return response.read(12_000_000)
    except HTTPError as error:
        if missing and error.code == 404:
            return None
        raise


def check_contents(content, name, version, sha, sources=crate_sources):
    """Compare packaged sources in memory. Never extract registry files onto disk."""
    prefix = f"{name}-{version}/"
    expected = sources(name)
    metadata = {".cargo_vcs_info.json", "Cargo.toml", "Cargo.lock"}
    seen = set()
    with tarfile.open(fileobj=io.BytesIO(content), mode="r|gz") as archive:
        for member in archive:
            path = member.name.removeprefix(prefix)
            check(member.isfile() and member.name == prefix + path and path not in seen,
                  f"unexpected archive entry {member.name}")
            seen.add(path)
            if path in expected:
                original = expected[path].read_bytes()
                check(member.size == len(original) and archive.extractfile(member).read() == original,
                      f"changed source for {name}: {path}")
            elif path == ".cargo_vcs_info.json":
                check(member.size < 4096, "invalid VCS metadata")
                source = json.load(archive.extractfile(member))
                git_info = source["git"]
                check(source["path_in_vcs"] == name and not git_info.get("dirty")
                      and git_info["sha1"] == sha, f"{name} {version} belongs to a different revision")
            else:
                check(path in metadata and member.size <= 2_000_000, f"unexpected package file {path}")
    check(seen == set(expected) | metadata, f"incomplete archive for {name}")


class RegistryState(Enum):
    NEW_CRATE = auto()
    NEW_VERSION = auto()
    VERIFIED = auto()


def previous(name, version, sha, get=fetch, sources=crate_sources):
    """Treat a version as published only after verifying its exact source revision."""
    raw = get(f"https://index.crates.io/co/nv/{name}", missing=True)
    if raw is None:
        return RegistryState.NEW_CRATE
    entries = [json.loads(line) for line in raw.splitlines() if line.strip()]
    check(entries and all(row["name"] == name for row in entries), f"wrong index for {name}")
    matches = [row for row in entries if row["vers"] == version]
    if not matches:
        return RegistryState.NEW_VERSION
    row, = matches
    check(not row.get("yanked"), f"{name} {version} was yanked")
    filename = f"{name}-{version}"
    content = get(f"https://static.crates.io/crates/{name}/{filename}.crate")
    check(hashlib.sha256(content).hexdigest() == row["cksum"], f"{name} archive checksum differs")
    check_contents(content, name, version, sha, sources)
    return RegistryState.VERIFIED


def publication_plan(version, sha, lookup=previous):
    macros, sdk = (lookup(crate, version, sha) for crate in PAIR)
    if sdk == RegistryState.VERIFIED:
        check(macros == RegistryState.VERIFIED, "SDK indexed without its required macros, investigate before proceeding")
        return [], False
    # A partial first upload can leave the matching macros indexed before the SDK.
    # Never send the initial token to update an existing crate.
    if macros == RegistryState.VERIFIED:
        return ["convee"], sdk == RegistryState.NEW_CRATE
    check(macros == sdk, "only one crate exists and the pair cannot be resumed")
    return list(PAIR), sdk == RegistryState.NEW_CRATE


def docs_ready(name, version, get=fetch):
    status = get(f"https://docs.rs/crate/{name}/{version}/status.json", missing=True)
    if not status:
        return False
    record = json.loads(status)
    check((record["name"], record["version"]) == (name, version), "wrong docs.rs release")
    if record["doc_status"] is not True:
        return False
    module = name.replace("-", "_")
    page = get(f"https://docs.rs/{name}/{version}/{module}/index.html", missing=True)
    return bool(page and b"rustdoc" in page and module.encode() in page)


def wait_for_docs(version, budget=900):
    remaining = set(PAIR)
    end = monotonic() + budget
    while remaining:
        for name in sorted(remaining):
            try:
                if docs_ready(name, version):
                    remaining.remove(name)
                    print(f"Verified https://docs.rs/{name}/{version}/")
            except (TimeoutError, URLError) as error:
                print(f"Waiting for docs.rs for {name}: {error}", flush=True)
        if remaining:
            check(monotonic() < end, f"docs.rs not verified for {sorted(remaining)}. Check the build logs.")
            sleep(20)


def git(*args):
    return subprocess.check_output(["git", *args], cwd=ROOT, text=True).strip()


def merged_to_main(pulls, sha):
    return any(pr["merged_at"] and pr["merge_commit_sha"] == sha
               and pr["base"]["ref"] == "main" and pr["base"]["repo"]["full_name"] == "fazzatti/convee-rust"
               for pr in pulls)


def version_increased(version, prior):
    if prior is None:
        return True
    current = tuple(map(int, version.split(".")))
    previous_version = tuple(map(int, prior.split(".")))
    check(current >= previous_version, f"workspace version decreased from {prior} to {version}")
    return current > previous_version


def review_merge(version, sha, before):
    check(re.fullmatch("[0-9a-f]{40}", before) and before != "0" * 40, "missing previous main commit")
    prior = None
    if git("ls-tree", "--name-only", before, "--", "Cargo.toml"):
        prior = tomllib.loads(git("show", f"{before}:Cargo.toml"))["workspace"]["package"]["version"]
    if not version_increased(version, prior):
        print(f"Workspace version {version} is unchanged. Skipping publication.")
        return False
    pulls = json.loads(subprocess.check_output(
        ["gh", "api", f"repos/fazzatti/convee-rust/commits/{sha}/pulls"], text=True,
    ))
    if not merged_to_main(pulls, sha):
        print("No merged pull request for this main commit. Skipping publication.")
        return False
    return True


def confirm(version, ref, sha, head, remote, tag):
    check(ref == "refs/heads/main", "use the main branch")
    check(re.fullmatch("[0-9a-f]{40}", sha) and sha == head == remote, "main moved, run again")
    check(not tag, f"tag v{version} already exists")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=["check", "review", "plan", "confirm", "docs"])
    args = parser.parse_args()
    version, notes = release()
    if args.mode == "check":
        print(f"Matched both manifests and the release notes for v{version}")
        return
    if args.mode == "docs":
        wait_for_docs(version)
        return
    sha = os.environ["GITHUB_SHA"]
    if args.mode == "review" and not review_merge(version, sha, os.environ["BEFORE_SHA"]):
        return
    refs = git("ls-remote", "--refs", "origin", "refs/heads/main", f"refs/tags/v{version}")
    data = {name: value for value, name in (line.split() for line in refs.splitlines())}
    confirm(version, os.environ["GITHUB_REF"], sha,
            git("rev-parse", "HEAD"), data.get("refs/heads/main"), data.get(f"refs/tags/v{version}"))
    check(not git("status", "--porcelain", "--untracked-files=normal"), "release requires clean sources")
    todo, initial = publication_plan(version, sha)
    if args.mode == "review":
        with open(os.environ["GITHUB_OUTPUT"], "a") as output:
            print("publish=true", file=output)
    elif args.mode == "plan":
        with open(os.environ["GITHUB_OUTPUT"], "a") as output:
            print(f"initial={str(initial).lower()}", file=output)
            print(f"macros={str(PAIR[0] in todo).lower()}", file=output)
            print(f"sdk={str(PAIR[1] in todo).lower()}", file=output)
            print(f"tag=v{version}", file=output)
    else:
        check(not todo, "the exact package pair must be indexed before tagging")
        (Path(os.environ["RUNNER_TEMP"]) / "convee-notes.md").write_text(notes + "\n")


if __name__ == "__main__":
    main()
