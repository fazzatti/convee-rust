"""Install the packaged pair from an isolated sparse registry or from crates.io."""
import argparse
from contextlib import contextmanager, nullcontext
import hashlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
import re
import subprocess
from tempfile import TemporaryDirectory
from threading import Thread
import tomllib

from release import check_contents, git

ROOT = Path(__file__).resolve().parents[1]
CRATES = ("convee-macros", "convee")
CRATES_IO = "https://github.com/rust-lang/crates.io-index"


def require(value, message):
    if not value:
        raise ValueError(message)


def staged_files(package, version, base):
    """Use Cargo's own normalized metadata and the exact archives destined for upload."""
    data = {"/config.json": json.dumps({"dl": base + "/dl/{crate}/{version}"}).encode()}
    for crate in CRATES:
        path = f"co/nv/{crate}"
        metadata = json.loads((package / "tmp-registry/index" / path).read_text())
        body = (package / f"{crate}-{version}.crate").read_bytes()
        require(metadata["name"] == crate and metadata["vers"] == version, f"wrong index row for {crate}")
        require(hashlib.sha256(body).hexdigest() == metadata["cksum"], f"checksum mismatch for {crate}")
        check_contents(body, crate, version, git("rev-parse", "HEAD"))
        print(f"Matched every packaged source in {crate} with the checked-out commit")
        # Only the release pair lives here. Upstream dependencies keep their
        # real source. A reference to the macro crate must resolve locally.
        for dep in metadata["deps"]:
            name = dep.get("package") or dep["name"]
            # An explicit crates.io URL in Cargo's overlay also needs remapping.
            # In an index row, null means the registry serving this package.
            dep["registry"] = None if name in CRATES else CRATES_IO
        data["/" + path] = json.dumps(metadata).encode() + b"\n"
        data[f"/dl/{crate}/{version}"] = body
    return data


@contextmanager
def stage(version):
    """Serve exactly five objects on loopback and close the server even on Cargo failure."""
    class Handler(BaseHTTPRequestHandler):
        def do_GET(self):
            body = data.get(self.path)
            if body is None:
                self.send_error(404)
                return
            self.send_response(200)
            self.send_header("Content-Length", str(len(body)))
            self.send_header("Content-Type", "application/octet-stream")
            self.end_headers()
            self.wfile.write(body)

    with ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
        base = "http://127.0.0.1:" + str(server.server_port)
        data = staged_files(ROOT / "target/package", version, base)
        thread = Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            yield "sparse+" + base + "/"
        finally:
            server.shutdown()
            thread.join()


def run(app, *args):
    result = subprocess.run(["cargo", *args], cwd=app, stdout=subprocess.PIPE, text=True,
                            check=True, timeout=720)
    return result.stdout.strip()


def consume(version, registry):
    with TemporaryDirectory(prefix="convee-install-") as folder:
        app = Path(folder)
        source = app / "src/main.rs"
        source.parent.mkdir()
        extra = ""
        if registry:
            (app / ".cargo").mkdir()
            (app / ".cargo/config.toml").write_text(f'[registries.staged]\nindex = "{registry}"\n')
            extra = ', registry = "staged"'
        manifest = f"""[package]
name = "convee-registry-reader"
version = "0.0.0"
edition = "2024"
publish = false
[workspace]
[dependencies]
convee = {{ version = "={version}"{extra} }}
[profile.dev]
debug = 0
"""
        (app / "Cargo.toml").write_text(manifest)
        quick, batch = re.findall(r"^```rust\n(.*?)^```", (ROOT / "README.md").read_text(), re.M | re.S)
        source.write_text(quick)
        output = run(app, "run", "--quiet")
        require(output == "Plain 2 / headline 3", output)
        lock = tomllib.loads((app / "Cargo.lock").read_text())
        for crate in CRATES:
            package, = [x for x in lock["package"] if x["name"] == crate]
            require(package["version"] == version and package.get("checksum"), f"unexpected {crate} package")
            require(package["source"] == (registry or "registry+" + CRATES_IO), f"unexpected {crate} source")
            print(f"Installed {crate} {version} from {package['source']}")

        # Generated paths also work for consumers that re-export a renamed
        # dependency under its canonical name at the application crate root.
        renamed = manifest.replace("convee = {", 'my_alias = { package = "convee",')
        (app / "Cargo.toml").write_text(renamed)
        source.write_text("extern crate my_alias as convee;\n" + quick)
        require(run(app, "run", "--quiet", "--locked") == output, "renamed SDK example failed")

        # Use only the runtime and features advertised by the second snippet.
        manifest = manifest.replace("convee = {", 'convee = { features = ["tokio"],')
        manifest += '\n[dependencies.tokio]\nversion = "1"\nfeatures = ["macros", "rt", "time"]\n'
        (app / "Cargo.toml").write_text(manifest)
        source.write_text(batch)
        require(run(app, "run", "--quiet") == "Rust steps / 4 words", "batch output changed")
        print("Verified plain, renamed and async consumers without path or patch overrides")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--public", action="store_true", help="resolve the release from crates.io")
    args = parser.parse_args()
    version = tomllib.loads((ROOT / "Cargo.toml").read_text())["workspace"]["package"]["version"]
    with (nullcontext(None) if args.public else stage(version)) as registry:
        consume(version, registry)
