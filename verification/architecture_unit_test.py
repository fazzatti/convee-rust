"""Protect backend isolation for both crate paths and facade imports."""
from pathlib import Path
import unittest

from architecture import layers


class LayerTests(unittest.TestCase):
    def check_edge(self, path, target):
        source = Path("convee/src") / path
        return layers([source], {source.as_posix(): {target}})

    def test_typed_imports_map_through_the_facade(self):
        graph = self.check_edge("parallel/worker.rs", "BatchError")
        self.assertEqual(graph["parallel"], {"batch"})
        graph = self.check_edge("concurrent/mod.rs", "Step")
        self.assertEqual(graph["concurrent"], {"step"})

    def test_lower_levels_cannot_load_a_backend(self):
        for path, name in (("core.rs", "WorkerSlot"), ("batch/mod.rs", "parallel"),
                           ("concurrent/mod.rs", "Worker"), ("parallel/threads.rs", "WasmError"),
                           ("wasm/mod.rs", "concurrent"), ("error/mod.rs", "Plugin")):
            with self.subTest(path=path, name=name):
                with self.assertRaisesRegex(ValueError, "forbidden dependency"):
                    self.check_edge(path, name)

    def test_unreviewed_symbols_fail_closed(self):
        with self.assertRaisesRegex(ValueError, "unresolved crate import"):
            self.check_edge("batch/job.rs", "NewBackend")


if __name__ == "__main__":
    unittest.main()
