"""Negative controls for the zero-tolerance changed-line policy."""
from pathlib import Path
import unittest
from tempfile import TemporaryDirectory
from unittest.mock import patch

import patch_coverage
from patch_coverage import additions, baseline, changes, enforce, git, measure, summary


FILE = Path("convee/src/example.rs")


class PatchCoverageTests(unittest.TestCase):
    def test_new_file_modification_deletion_and_code_that_looks_like_a_hunk(self):
        patch = """@@ -0,0 +1,2 @@
+@@ -0,0 +7 @@
+first
@@ -5 +6 @@ fn main() {
-old
+new
@@ -9,2 +9,0 @@
-delete
-delete"""
        self.assertEqual(additions(patch), {1, 2, 6})
        self.assertEqual(additions(""), set())
        for diff in ("@@ ?", "@@ -0,0 +0 @@", "@@ -1 +1 @@\n@@ -2 +1 @@"):
            with self.subTest(diff=diff), self.assertRaises(ValueError):
                additions(diff)

    def test_patch_uses_only_changed_instrumented_lines(self):
        report = measure([(FILE, {1, 2, 4})], {FILE: {1: 1, 2: 5, 3: 0}})
        enforce(report)
        self.assertEqual(report["percent"], 100)
        self.assertEqual(report["files"][0]["outsideInstrumentation"], [4])
        self.assertEqual(report["files"][0]["instrumented"], [1, 2])

    def test_incomplete_coverage_and_missing_files_fail(self):
        report = measure([(FILE, {1, 2})], {FILE: {1: 1, 2: 0}})
        self.assertEqual(report["percent"], 50)
        with self.assertRaisesRegex(ValueError, r"example.rs.*\[2\]"):
            enforce(report)
        with self.assertRaisesRegex(ValueError, "missing coverage"):
            measure([(FILE, {2})], {})

    def test_merge_base_diff_uses_committed_content(self):
        with TemporaryDirectory() as tmp, patch.object(patch_coverage, "ROOT", Path(tmp)):
            git("init", "--quiet", "--initial-branch=trunk")
            path = Path("a file.rs")
            new = Path("added.rs")

            def commit():
                git("add", ".")
                git("-c", "user.name=Fixture", "-c", "user.email=test@example.invalid",
                    "-c", "commit.gpgSign=false", "commit", "--quiet", "-m", "coverage fixture")

            (Path(tmp) / path).write_text("a\nb\nc\n")
            commit()
            base = git("rev-parse", "HEAD")
            self.assertEqual(dict(changes(baseline("0" * 40), {path})), {path: {1, 2, 3}})
            git("switch", "--quiet", "-c", "topic")
            (Path(tmp) / path).write_text("a\nmodified\nc\nnew\n")
            (Path(tmp) / new).write_text("d\ne\n")
            commit()
            self.assertEqual(baseline("trunk"), base)
            self.assertEqual(dict(changes(base, {path, new})), {path: {2, 4}, new: {1, 2}})
            self.assertEqual(list(changes(baseline("HEAD"), {path, new})), [])
            (Path(tmp) / path).write_text("uncommitted\n")
            with self.assertRaisesRegex(ValueError, "commit production changes"):
                list(changes(base, {path, new}))

    def test_no_measured_changes_is_explicit(self):
        for changed in ([], [(FILE, set())], [(FILE, {3})]):
            report = measure(changed, {FILE: {1: 0}})
            enforce(report)
            self.assertIsNone(report["percent"])
            self.assertIn("No instrumented", summary(dict(report, base="a", head="b")))


if __name__ == "__main__":
    unittest.main()
