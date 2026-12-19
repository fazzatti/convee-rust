import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from runtime_mutations import classify, report


class MutationResult(unittest.TestCase):
    test_name = "context::unit_tests::capture"
    summary = "test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 3 filtered out; finished in 0.02s"
    signal = f"test {test_name} ... FAILED\n{summary}\n"

    def test_summary_records_every_failure_without_counting_timeouts(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp)
            records = [dict(id=str(i), status=status) for i, status in
                       enumerate(["killed", "invalid", "timeout", "survived"])]
            with patch.dict("os.environ", {"GITHUB_STEP_SUMMARY": str(path / "step.md")}):
                result = report(records, path)
            self.assertEqual((result["killed"], result["total"], result["score"]), (1, 4, 25))
            self.assertEqual(json.loads((path / "report.json").read_text())["results"], records)
            self.assertIn("2 (timeout)", (path / "step.md").read_text())

    def test_exact_summary_with_or_without_terminal_colors(self):
        for line in (self.signal, self.signal.replace("FAILED", "\x1b[31mFAILED\x1b[0m")):
            self.assertEqual(classify(self.test_name, 101, line), "killed")

    def test_infrastructure_and_another_test_cannot_kill_a_mutant(self):
        for code, output in [
            (101, "error: could not compile"), (101, self.summary),
            (-9, self.signal), (1, self.signal), (101, self.signal * 2),
            (101, self.signal.replace(self.test_name, "wrong")),
            (101, self.signal.replace("1 failed", "0 failed")),
        ]:
            self.assertEqual(classify(self.test_name, code, output), "invalid")

    def test_timeout_has_priority_over_partial_failure(self):
        self.assertEqual(classify(self.test_name, 101, self.signal, timed_out=True), "timeout")

    def test_success_is_a_survivor_even_when_output_mentions_failure(self):
        self.assertEqual(classify(self.test_name, 0, self.signal), "survived")


if __name__ == "__main__":
    unittest.main()
