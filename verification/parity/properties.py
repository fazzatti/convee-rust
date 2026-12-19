"""Capture inputs *inside* the six original fast-check callbacks.

The temporary module uses the pinned import map and assertions. No TypeScript
source is modified. Rust reads the rows only if all original assertions passed.
"""

from pathlib import Path
import subprocess
import tempfile

from reference import REF, require

TARGET = REF.parent / "generated"
HOOKS = {
    "async (input, operations) => {": '["fold", input, operations, operations.reduce(apply, input)]',
    "async (commands) => {": '["registry", commands, observations]',
    "fc.asyncProperty(fc.jsonValue(), async (value) => {": '["tuple", value]',
    "(cause) => {": '["diagnostic", typeof cause, typeof cause === "bigint" ? String(cause) : cause]',
    "async (values) => {": '["independent", values]',
    "fc.asyncProperty(fc.integer(), fc.boolean(), async (value, recover) => {": '["recovery", value, recover]',
}


def capture():
    source = (REF / "test/properties/models.integration.test.ts").read_text()

    def insert(anchor, extra):
        nonlocal source
        require(source.count(anchor) == 1, f"ambiguous or missing callback {anchor}")
        source = source.replace(anchor, anchor + "\n" + extra)

    for marker, row in HOOKS.items():
        prefix = "const observations: number[] = [];\n" if '"registry"' in row else ""
        insert(marker, prefix + "rows.push(" + row + ");")
    insert(
        "const expected = model.reduce(\n                (value, entry) => apply(value, entry.transform),\n                3,\n              );",
        'observations.push(command.kind === "temporary" ? apply(expected, command.transform) : expected);',
    )
    TARGET.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=TARGET) as tmp:
        suite = Path(tmp) / "captured.integration.test.ts"
        destination = Path(tmp) / "models.jsonl"
        suite.write_text(
            'import { afterAll } from "@std/testing/bdd";\nconst rows: unknown[][] = [];\n'
            + source.replace('describe("Property models", () => {', '''describe("Property models", () => {
  afterAll(() => Deno.writeTextFile(Deno.args[1], rows.map(row => JSON.stringify(row)).join("\\n")));''')
        )
        subprocess.run([
            "deno", "test", "--config=deno.json", f"--allow-write={destination}",
            str(suite), "--", "--stress", str(destination),
        ], cwd=REF, check=True, timeout=240)
        destination.replace(TARGET / "models.jsonl")


if __name__ == "__main__":
    capture()
