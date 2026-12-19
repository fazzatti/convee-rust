import unittest

from runtime_mutations import classify


class MutationResult(unittest.TestCase):
    test_name = "context::unit_tests::capture"
    summary = "test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 3 filtered out; finished in 0.02s"
    signal = f"test {test_name} ... FAILED\n{summary}\n"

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
