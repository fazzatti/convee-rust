"""Run every advertised local lesson and verify the output readers will see."""
import os
from pathlib import Path
import re
import subprocess
import tomllib

ROOT = Path(__file__).resolve().parents[1] / "examples"


def check(good, message):
    if not good:
        raise ValueError(message)


def main():
    manifest = tomllib.loads((ROOT / "Cargo.toml").read_text())
    bins = manifest["bin"]
    paths = {item["path"] for item in bins}
    actual = {file.relative_to(ROOT).as_posix() for file in ROOT.glob("*/*.rs")}
    check(paths == actual and len(paths) == len(bins), f"Review lesson files {actual ^ paths}")
    index = (ROOT / "README.md").read_text()
    commands = []
    for item in bins:
        name = item["name"]
        path = ROOT / item["path"]
        features = item.get("required-features", [])
        cmd = ["cargo", "run", "--locked", "--quiet"]
        if features:
            cmd.extend(["--features", ",".join(features)])
        cmd.extend(["--bin", name])
        command = " ".join(cmd)
        guide = (path.parent / "README.md").read_text()
        anchor = f'<a id="{name}"></a>'
        check(guide.count(anchor) == 1, f"Missing or duplicate lesson anchor for {name}")
        section = guide.split(anchor)[1].split('<a id="')[0]
        link = f"]({path.parent.name}/README.md#{name})"
        rows = [line for line in index.splitlines() if line.startswith("| ") and link in line]
        check(len(rows) == 1 and f"]({item['path']})" in rows[0] and f"`{command}`" in rows[0],
              f"Missing or inconsistent index entry for {name}")
        check(command in path.read_text() and f"]({path.name})" in section, f"Missing source link for {name}")
        check(f"```sh\n{command}\n```" in section, f"Wrong command for {name}")
        expected, = re.findall(r"^```text\n(.*?)^```", section, re.M | re.S)
        check(expected.strip(), f"Empty example output for {name}")
        commands.append((name, cmd, expected))
    check(len(commands) == len({name for name, *_ in commands}) > 0, "Duplicate or missing examples")
    # Build once for each feature combination and execute the exact documented
    # commands. A slow first compile gets its own budget, separate from the run.
    groups = {}
    for name, cmd, _ in commands:
        groups.setdefault(tuple(cmd[4:-2]), []).extend(["--bin", name])
    for flags, targets in groups.items():
        subprocess.run(["cargo", "build", "--locked", *flags, *targets], cwd=ROOT,
                       check=True, timeout=900)
    for name, cmd, expected in commands:
        result = subprocess.run(cmd, cwd=ROOT, stdout=subprocess.PIPE, text=True,
                                check=True, timeout=90, env={**os.environ, "CARGO_NET_OFFLINE": "true"})
        check(result.stdout == expected, f"{name}: expected {expected!r}, got {result.stdout!r}")
        print(f"Verified {name}", flush=True)
    print(f"Verified {len(commands)} runnable lessons and their documented output")


if __name__ == "__main__":
    main()
