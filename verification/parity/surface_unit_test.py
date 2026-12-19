"""Exercise negative controls against the very same declarations used for review."""
import json
from pathlib import Path
import sys
import unittest
from unittest.mock import patch

import evidence
import faults
from reference import REF, read_table
from surface import abi, api, audit, load_tables, quality


class AuditTest(unittest.TestCase):
    def setUp(self):
        self.tables = load_tables()
        self.config = json.loads((REF / "deno.json").read_text())

    def test_missing_or_duplicate_row_in_every_area(self):
        for key, rows in self.tables.items():
            for change in (rows[1:], rows + rows[:1]):
                with self.subTest(area=key, count=len(change)):
                    with self.assertRaises(ValueError):
                        audit(self.manifest, self.tables | {key: change})

    def test_mutation_report_must_match_each_named_fault_even_at_full_score(self):
        rows = self.tables["faults"]
        results = [dict(id=r["id"], file=r["file"], critical=r["origin"] == "catalog",
                        status="killed") for r in rows]
        report = dict(total=80, killed=80, results=results)
        faults.validate(rows, report, "reference")
        for change in [dict(id=results[1]["id"]), dict(critical=False), dict(file="wrong"),
                       dict(status="invalid"), dict(status="timeout"), dict(status="survived")]:
            with self.subTest(change=change), self.assertRaises(ValueError):
                changed = [results[0] | change, *results[1:]]
                faults.validate(rows, report | {"results": changed}, "reference")

    def test_unrelated_rust_test_cannot_kill_a_mapped_mutation(self):
        results = [dict(r, status="killed") for r in read_table("../runtime-mutants.tsv")]
        report = dict(total=len(results), killed=len(results), results=results)
        faults.validate(self.tables["faults"], report, "rust")
        results[0]["test"] = "unrelated"
        with self.assertRaisesRegex(ValueError, "mismatched origin"):
            faults.validate(self.tables["faults"], report, "rust")

    def test_changed_type_export(self):
        row = next(r for r in self.tables["surface"] if r["kind"] == "type")
        row["kind"] = "value"
        with self.assertRaisesRegex(ValueError, "exports"):
            api(self.manifest, self.config, self.tables)

    def test_member_moved_between_declarations(self):
        self.tables["members"][0]["declaration"] = "Step"
        with self.assertRaisesRegex(ValueError, "direct members"):
            api(self.manifest, self.config, self.tables)

    def test_invalid_source_anchor(self):
        self.tables["capabilities"][0]["source"] = "convee/src/lib.rs#missing_implementation"
        with self.assertRaises(ValueError):
            audit(self.manifest, self.tables)

    def test_dangling_rust_test(self):
        self.tables["capabilities"][0]["evidence"] = "sdk/does_not_exist"
        with patch.object(evidence, "read_table", self.read):
            with self.assertRaisesRegex(ValueError, "does_not_exist"):
                evidence.passed("sdk", "test some_other_test ... ok\ntest result: ok.\n")

    def test_dangling_javascript_test(self):
        row = next(r for r in self.tables["capabilities"] if r["route"] == "reference")
        row["evidence"] = "ts:src/workers/transport.unit.test.ts:0"
        with patch.object(evidence, "read_table", self.read):
            with self.assertRaises(ValueError):
                evidence.targets()

    def read(self, name):
        return self.tables["capabilities"] if name == "capabilities.tsv" else read_table(name)

    def test_incorrect_compiler_diagnostic(self):
        row = next(r for r in self.tables["errors"] if r["route"] == "compiler")
        row["rust"] = "E0000"
        with self.assertRaises(ValueError):
            audit(self.manifest, self.tables)

    def test_missing_job_and_external_side_effect(self):
        for name, jobs in [("bench", "missing-job"), ("package:publish", "test")]:
            with self.subTest(task=name):
                tables = load_tables()
                row = next(r for r in tables["checks"] if r["name"] == name)
                row["jobs"] = jobs
                with self.assertRaises(ValueError):
                    quality(self.config, tables)

    def test_javascript_coercion_is_not_a_rust_abi_export(self):
        rows = self.tables["abi"]
        row = next(r for r in rows if r["case"] == "javascript-coercions")
        row.update(route="native", exports="echo-identifier")
        with self.assertRaises(ValueError):
            abi(rows)


if __name__ == "__main__":
    AuditTest.manifest = json.loads(Path(sys.argv.pop(1)).read_text())
    unittest.main()
