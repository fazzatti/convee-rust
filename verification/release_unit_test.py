"""Release preconditions and recovery, without uploading anything."""
import hashlib
import io
import json
from pathlib import Path
from shutil import copyfile
import tarfile
from tempfile import TemporaryDirectory
import unittest

from release import PAIR, ROOT, confirm, docs_ready, pending, previous, release

REV = "a" * 40
OTHER = "b" * 40
VERSION = "1.0.0"


def fixture(sha=REV, dirty=False, path="convee", yanked=False, checksum=None, extra=(), readme=True):
    record = {"git": {"sha1": sha, "dirty": dirty}, "path_in_vcs": path}
    entries = [(".cargo_vcs_info.json", json.dumps(record).encode()),
               ("Cargo.toml", b"normalized"), ("Cargo.lock", b"generated")]
    if readme:
        entries.append(("README.md", (ROOT / "convee/README.md").read_bytes()))
    data = io.BytesIO()
    with tarfile.open(fileobj=data, mode="w:gz") as archive:
        for name, blob in [*entries, *extra]:
            info = tarfile.TarInfo(f"convee-{VERSION}/{name}")
            info.size = len(blob)
            archive.addfile(info, io.BytesIO(blob))
    body = data.getvalue()
    row = {"name": "convee", "vers": VERSION, "yanked": yanked,
           "cksum": checksum or hashlib.sha256(body).hexdigest()}

    def get(url, missing=False):
        return json.dumps(row).encode() if missing else body
    return get


class Release(unittest.TestCase):
    def test_only_a_matching_requested_tag_at_the_current_tip_can_proceed(self):
        valid = [VERSION, "refs/heads/main", "v" + VERSION, REV, REV, REV, None]
        confirm(*valid)
        for index, fault in [(1, "refs/heads/dev"), (2, "v1.0.1"), (3, OTHER),
                             (4, OTHER), (5, OTHER), (6, REV)]:
            with self.subTest(index=index):
                invalid = valid.copy()
                invalid[index] = fault
                with self.assertRaises(ValueError):
                    confirm(*invalid)

    def test_macros_first_and_resume_without_republishing(self):
        for count in range(3):
            with self.subTest(published=count):
                plan = pending(VERSION, REV, lambda name, *_: name in PAIR[:count])
                self.assertEqual(plan, list(PAIR[count:]))
        with self.assertRaisesRegex(ValueError, "without its required macros"):
            pending(VERSION, REV, lambda name, *_: name == "convee")

    @staticmethod
    def small_package(name):
        return {"README.md": ROOT / name / "README.md"}

    def test_previously_uploaded_packages_must_belong_to_this_release(self):
        self.assertFalse(previous("convee", VERSION, REV, lambda *a, **k: None))
        self.assertTrue(previous("convee", VERSION, REV, fixture(), self.small_package))
        self.assertFalse(previous("convee", "2.0.0", REV, fixture()))
        for opts in [dict(sha=OTHER), dict(dirty=True), dict(path="other"),
                     dict(yanked=True), dict(checksum="wrong")]:
            with self.subTest(opts=opts):
                with self.assertRaises(ValueError):
                    previous("convee", VERSION, REV, fixture(**opts), self.small_package)

    def test_a_correct_commit_id_cannot_substitute_for_package_contents(self):
        # Every fixture has an internally consistent registry checksum and VCS
        # record. The comparison with the independent checkout must still fail.
        for opts, message in [
            (dict(readme=False), "incomplete archive"),
            (dict(readme=False, extra=[("README.md", b"different")]), "changed source"),
            (dict(extra=[("README.md", b"duplicate")]), "unexpected archive entry"),
            (dict(extra=[("build.rs", b"additional script")]), "unexpected package file"),
            (dict(extra=[("../outside", b"extra")]), "unexpected package file"),
        ]:
            with self.subTest(message=message):
                with self.assertRaisesRegex(ValueError, message):
                    previous("convee", VERSION, REV, fixture(**opts), self.small_package)

    def test_registry_error_is_not_a_missing_crate(self):
        def broken(*args, **kwargs):
            raise TimeoutError("network interrupted")
        with self.assertRaises(TimeoutError):
            previous("convee", VERSION, REV, broken)
        with self.assertRaises(ValueError):
            previous("convee", VERSION, REV, lambda *a, **k: b"")

    def test_docs_must_match_version_crate_and_html(self):
        def lookup(version=VERSION, ok=True, html=b"rustdoc convee_macros"):
            def get(url, missing):
                self.assertTrue(missing)
                if url.endswith("status.json"):
                    return json.dumps(dict(name=PAIR[0], version=version, doc_status=ok))
                self.assertTrue(url.endswith("/convee_macros/index.html"))
                return html
            return get

        self.assertTrue(docs_ready(PAIR[0], VERSION, lookup()))
        self.assertFalse(docs_ready(PAIR[0], VERSION, lookup(ok=False)))
        self.assertFalse(docs_ready(PAIR[0], VERSION, lookup(html=b"not documentation")))
        self.assertFalse(docs_ready(PAIR[0], VERSION, lambda *a, **k: None))
        with self.assertRaises(ValueError):
            docs_ready(PAIR[0], VERSION, lookup(version="1.1.0"))

    def test_manifest_and_notes_drift_prevents_publishing(self):
        version, notes = release()
        with TemporaryDirectory() as temp:
            root = Path(temp)
            for path in ["Cargo.toml", "CHANGELOG.md", *(name + "/Cargo.toml" for name in PAIR)]:
                (root / path).parent.mkdir(exist_ok=True)
                copyfile(ROOT / path, root / path)
            self.assertEqual(release(root), (version, notes))
            (root / "CHANGELOG.md").write_text("## 999.0.1\nwrong version")
            with self.assertRaisesRegex(ValueError, "note"):
                release(root)
            path = root / "convee/Cargo.toml"
            path.write_text(path.read_text().replace("=" + version, "^" + version))
            with self.assertRaisesRegex(ValueError, "dependency"):
                release(root)

    def test_registry_and_tag_writes_require_the_manual_workflow(self):
        files = ROOT / ".github/workflows"
        workflow = (files / "release.yml").read_text()
        events = workflow.split("on:\n", 1)[1].split("permissions:", 1)[0]
        self.assertIn("  workflow_dispatch:", events)
        for event in ["push:", "workflow_run:", "pull_request:", "schedule:"]:
            self.assertNotIn(event, events)
        self.assertIn("github.ref == 'refs/heads/main'", workflow)
        self.assertIn("uses: ./.github/workflows/ci.yml", workflow)
        for step in ("publish:\n    needs: quality", "verify:\n    needs: publish",
                     "announce:\n    needs: [publish, verify]"):
            self.assertIn(step, workflow)
        ci = (files / "ci.yml").read_text()
        self.assertNotIn("CARGO_REGISTRY_TOKEN", ci)
        self.assertNotIn("contents: write", ci)
        for command in ci.splitlines():
            if "cargo publish " in command:
                self.assertIn("--dry-run", command)


if __name__ == "__main__":
    unittest.main()
