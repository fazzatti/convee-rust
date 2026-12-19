"""Check how the comparison accounts for different iteration counts and paired runs."""
import importlib.util
from pathlib import Path
import unittest
from unittest.mock import patch

# Load the adjacent script even when the standard library profiler is already imported.
spec = importlib.util.spec_from_file_location("comparison", Path(__file__).with_name("profile.py"))
profile = importlib.util.module_from_spec(spec)
spec.loader.exec_module(profile)


class Comparison(unittest.TestCase):
    def setUp(self):
        self.timings = []
        for i, side in enumerate(profile.ORDER):
            count = 2 if side == "before" else 4
            ns = 10 if side == "before" else 6 + 2 * (i // 2)
            self.timings.append({"task": dict(count=count, totals=[ns * count] * 8 + [10000])})
        self.allocation = {"task": dict(count=8, totals=[24, 0, 64])}
        self.allocations = dict.fromkeys(profile.ORDER, self.allocation)

    def test_reversed_pairs_ties_outliers_and_per_operation_costs(self):
        result = profile.summarize(self.timings, self.allocations)["task"]
        self.assertEqual(result["before"]["medianNs"], 10)
        self.assertEqual(result["after"]["medianNs"], 11)
        self.assertEqual(result["after"]["allocations"], 3)
        self.assertEqual(result["after"]["bytes"], 8)
        self.assertEqual(result["after"]["resizes"], 0)
        self.assertEqual(result["fasterPairs"], 2)
        self.assertEqual([round(v) for v in result["pairedDeltasPercent"]], [-40, -20, 0, 20, 40, 60])

    def test_missing_process_allocation_build_or_workload_is_an_error(self):
        for runs, stats in [(self.timings[:-1], self.allocations),
                            (self.timings, {"before": self.allocation}),
                            ([{}] + self.timings[1:], self.allocations)]:
            with self.assertRaises(ValueError):
                profile.summarize(runs, stats)

    def test_isolated_workloads_start_the_binary_separately(self):
        with patch.object(profile.subprocess, "check_output") as launch:
            launch.side_effect = lambda args, **kw: "".join(
                f"{name}\t8\t0\t0\t0\n" for name in (args[1:] or profile.EXPECTED)
            )
            result = profile.run_all("allocator", 3)
            self.assertEqual(result.keys(), profile.EXPECTED.union(profile.ISOLATED))
            self.assertEqual(launch.call_count, 1 + len(profile.ISOLATED))

    def test_missing_duplicate_or_invalid_measurements_are_rejected(self):
        with patch.object(profile.subprocess, "check_output") as launch:
            valid = "".join(f"{name}\t8\t0\t0\t0\n" for name in profile.EXPECTED)
            launch.return_value = valid
            self.assertEqual(profile.sample("allocator", 3).keys(), profile.EXPECTED)
            for row, width in [("", 3), (valid * 2, 3), ("x\t0\t0\t0\t0", 3),
                               ("x\t1\t0\t0", 3), ("x\t1\t0\t0\t-1", 3),
                               ("x\t1" + "\t0" * 9, 9)]:
                launch.return_value = row
                with self.assertRaises(ValueError):
                    profile.sample("invalid", width)


if __name__ == "__main__":
    unittest.main()
