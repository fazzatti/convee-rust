"""Check the metric definition, inclusive limit, and missing data failures."""
from pathlib import Path
import unittest

from quality import build, enforce, read_lines, score, verify_locations


FILE = Path("fixture.rs")
ITEM = dict(file=str(FILE), name="execute", line=2, end=5, column=1, complexity=4)
FULL = dict(count=2, covered=2, percent=100)
SUMMARY = {name: FULL for name in ("functions", "lines", "regions", "branches")}


class QualityTests(unittest.TestCase):
    def test_fraction_uses_only_instrumented_lines_inside_the_source_span(self):
        result = score(ITEM, {1: 99, 2: 1, 5: 0, 6: 82})
        self.assertEqual(result["lineCoverage"], 0.5)
        self.assertEqual(result["crapLineProxy"], 6)
        self.assertEqual(score(ITEM, {2: 1})["crapLineProxy"], 4)
        self.assertEqual(score(ITEM, {3: 0})["crapLineProxy"], 20)
        self.assertEqual(score(ITEM, {10: 1})["lines"], 0)

    def test_exact_limit_passes_and_over_budget_fails_at_full_coverage(self):
        report = dict(functions=[score(dict(ITEM, complexity=20), {2: 1})], unmeasured=0,
                      linePercent=100, branchPercent=100, functionPercent=100, regionPercent=100)
        enforce(report)
        with self.assertRaisesRegex(ValueError, "exceeds 20"):
            enforce(dict(report, functions=[score(dict(ITEM, complexity=21), {2: 1})]))
        for metric in ("linePercent", "branchPercent", "functionPercent", "regionPercent"):
            with self.assertRaisesRegex(ValueError, "coverage"):
                enforce(dict(report, **{metric: 99.999}))

    def test_lcov_rejects_missing_duplicate_and_invalid_records(self):
        record = "SF:fixture.rs\nDA:2,4,checksum\nDA:5,0\nend_of_record\n"
        self.assertEqual(read_lines(record, {FILE}), {FILE: {2: 4, 5: 0}})
        for malformed in ("", record * 2, "DA:1,0", record.replace("5,", "2,"),
                          record.replace("DA:2,4", "DA:2,-1"), record.split("end_of_")[0]):
            with self.assertRaises(ValueError):
                read_lines(malformed, {FILE})

    def test_overlapping_functions_and_independent_segment_validation(self):
        record = "SF:fixture.rs\nDA:2,3\nDA:3,3\nDA:4,7\nLF:4\nLH:4\nend_of_record\n"
        # A closure and its enclosing method share one source location.
        summaries = {FILE: {"lines": {"count": 4, "covered": 4}}}
        files = read_lines(record, {FILE}, summaries)
        segments = [[2, 1, 3, True, True, False], [4, 2, 7, True, True, False],
                    [4, 5, 0, False, False, False]]
        items = [dict(filename=str(FILE.resolve()), segments=segments)]
        verify_locations(items, files)
        with self.assertRaisesRegex(ValueError, "stale LCOV totals"):
            read_lines(record.replace("LH:4", "LH:3"), {FILE}, summaries)
        for fault in ("", "DA:3,0\n", "DA:3,4\n"):
            modified = record.replace("DA:3,3\n", fault)
            with self.assertRaisesRegex(ValueError, "source lines disagree"):
                verify_locations(items, read_lines(modified, {FILE}, summaries))

    def test_score_order_and_mismatched_reports(self):
        data = dict(files=[dict(filename=str(FILE.resolve()), summary=SUMMARY)], totals=SUMMARY)
        rows = [ITEM, dict(ITEM, column=8, name="next", complexity=8)]
        files = {FILE: {2: 1, 5: 2}}
        result = build(data, files, rows)
        enforce(result)
        self.assertEqual(result["functions"][0]["name"], "next")
        self.assertEqual(result["maxCrapLineProxy"], 8)
        with self.assertRaisesRegex(ValueError, "stale"):
            build(data, {FILE: {2: 1, 5: 0}}, rows)
        with self.assertRaisesRegex(ValueError, "duplicate"):
            build(data, files, rows * 2)
        with self.assertRaisesRegex(ValueError, "missed"):
            build(data, files, [])
        with self.assertRaisesRegex(ValueError, "without instrumented"):
            enforce(build(data, files, [dict(ITEM, line=7, end=8)]))


if __name__ == "__main__":
    unittest.main()
