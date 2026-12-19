"""Release preconditions and recovery, without uploading anything."""
import hashlib
import io
import json
from pathlib import Path
from shutil import copyfile
import tarfile
from tempfile import TemporaryDirectory
import unittest

from release import (PAIR, ROOT, RegistryState, confirm, docs_ready, merged_to_main, previous,
                     publication_plan, release, version_increased)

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
    def test_first_workspace_on_main_is_a_release(self):
        self.assertTrue(version_increased(VERSION, None))

    def test_unchanged_version_skips_publication(self):
        self.assertFalse(version_increased(VERSION, VERSION))

    def test_version_increase_compares_numbers(self):
        self.assertTrue(version_increased("1.10.0", "1.9.0"))

    def test_version_decrease_blocks_publication(self):
        with self.assertRaisesRegex(ValueError, "decreased"):
            version_increased("1.0.0", "1.0.1")

    def test_merge_must_introduce_this_commit_on_main(self):
        base = {"ref": "main", "repo": {"full_name": "fazzatti/convee-rust"}}
        pull = {"merged_at": "2026-12-19T10:00:00Z", "merge_commit_sha": REV, "base": base}
        self.assertTrue(merged_to_main([pull], REV))
        self.assertFalse(merged_to_main([pull], OTHER))
        self.assertFalse(merged_to_main([dict(pull, merged_at=None)], REV))
        self.assertFalse(merged_to_main([dict(pull, base=dict(base, ref="dev"))], REV))
        fork = dict(base, repo={"full_name": "someone/convee-rust"})
        self.assertFalse(merged_to_main([dict(pull, base=fork)], REV))

    def test_direct_push_has_no_release_authorization(self):
        self.assertFalse(merged_to_main([], REV))

    def test_only_the_current_main_tip_without_an_existing_tag_can_proceed(self):
        valid = [VERSION, "refs/heads/main", REV, REV, REV, None]
        confirm(*valid)
        for index, fault in [(1, "refs/heads/dev"), (2, OTHER), (3, OTHER), (4, OTHER), (5, REV)]:
            with self.subTest(index=index):
                invalid = valid.copy()
                invalid[index] = fault
                with self.assertRaises(ValueError):
                    confirm(*invalid)

    def test_first_publication_uses_the_initial_token_for_both_crates(self):
        missing, initial = publication_plan(VERSION, REV, lambda *_: RegistryState.NEW_CRATE)
        self.assertEqual(missing, ["convee-macros", "convee"])
        self.assertTrue(initial)

    def test_first_publication_resumes_with_only_the_missing_sdk(self):
        state = {"convee-macros": RegistryState.VERIFIED, "convee": RegistryState.NEW_CRATE}
        missing, initial = publication_plan(VERSION, REV, lambda name, *_: state[name])
        self.assertEqual(missing, ["convee"])
        self.assertTrue(initial)

    def test_updates_require_trusted_publishing(self):
        missing, initial = publication_plan(VERSION, REV, lambda *_: RegistryState.NEW_VERSION)
        self.assertEqual(missing, list(PAIR))
        self.assertFalse(initial)

    def test_partial_update_still_uses_trusted_publishing(self):
        state = {"convee-macros": RegistryState.VERIFIED, "convee": RegistryState.NEW_VERSION}
        missing, initial = publication_plan(VERSION, REV, lambda name, *_: state[name])
        self.assertEqual(missing, ["convee"])
        self.assertFalse(initial)

    def test_already_verified_uploads_need_no_more_registry_writes(self):
        missing, initial = publication_plan(VERSION, REV, lambda *_: RegistryState.VERIFIED)
        self.assertEqual(missing, [])
        self.assertFalse(initial)

    def test_an_unrelated_macro_crate_blocks_initial_publication(self):
        state = {"convee-macros": RegistryState.NEW_VERSION, "convee": RegistryState.NEW_CRATE}
        with self.assertRaisesRegex(ValueError, "cannot be resumed"):
            publication_plan(VERSION, REV, lambda name, *_: state[name])

    def test_sdk_without_matching_macros_blocks_publication(self):
        state = {"convee-macros": RegistryState.NEW_VERSION, "convee": RegistryState.VERIFIED}
        with self.assertRaisesRegex(ValueError, "without its required macros"):
            publication_plan(VERSION, REV, lambda name, *_: state[name])

    @staticmethod
    def small_package(name):
        return {"README.md": ROOT / name / "README.md"}

    def test_previously_uploaded_packages_must_belong_to_this_release(self):
        self.assertEqual(previous("convee", VERSION, REV, lambda *a, **k: None), RegistryState.NEW_CRATE)
        self.assertEqual(previous("convee", VERSION, REV, fixture(), self.small_package), RegistryState.VERIFIED)
        self.assertEqual(previous("convee", "2.0.0", REV, fixture()), RegistryState.NEW_VERSION)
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

    def test_main_only_workflow_requires_quality_and_merge_review_before_writes(self):
        files = ROOT / ".github/workflows"
        workflow = (files / "release.yml").read_text()
        events = workflow.split("on:\n", 1)[1].split("permissions:", 1)[0].strip()
        self.assertEqual(events, "push:\n    branches: [main]")
        self.assertIn("github.repository == 'fazzatti/convee-rust'", workflow)
        self.assertIn("github.ref == 'refs/heads/main'", workflow)
        self.assertIn("uses: ./.github/workflows/ci.yml", workflow)
        self.assertIn("BEFORE_SHA: ${{ github.event.before }}", workflow)
        self.assertIn("verification/release.py review", workflow)
        self.assertIn("if: needs.review.outputs.publish == 'true'", workflow)
        self.assertNotIn("inputs.", workflow)
        for step in ("review:\n    needs: quality", "publish:\n    needs: review",
                     "verify:\n    needs: publish",
                     "announce:\n    needs: [publish, verify]"):
            self.assertIn(step, workflow)

    def test_only_publish_can_use_the_release_environment_and_registry_credentials(self):
        workflow = (ROOT / ".github/workflows/release.yml").read_text()
        before, rest = workflow.split("\n  publish:\n")
        publish, after = rest.split("\n  verify:\n")
        self.assertIn("environment: release", publish)
        self.assertIn("id-token: write", publish)
        self.assertIn("steps.plan.outputs.initial == 'false'", publish)
        self.assertIn("steps.plan.outputs.initial == 'true' && secrets.CARGO_REGISTRY_TOKEN", publish)
        self.assertNotIn("CARGO_REGISTRY_TOKEN", before + after)
        self.assertNotIn("contents: write", before + publish)

    def test_regular_ci_has_no_registry_writes_or_duplicate_main_push(self):
        ci = (ROOT / ".github/workflows/ci.yml").read_text()
        self.assertIn("branches-ignore: [main]", ci)
        self.assertIn("  workflow_call:", ci)
        self.assertNotIn("CARGO_REGISTRY_TOKEN", ci)
        self.assertNotIn("contents: write", ci)
        for command in ci.splitlines():
            if "cargo publish " in command:
                self.assertIn("--dry-run", command)


if __name__ == "__main__":
    unittest.main()
