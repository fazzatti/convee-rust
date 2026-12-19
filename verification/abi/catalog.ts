// Compare the complete three-part identity, including empty strings and
// distinct Unicode normalizations. The expected message varies independently.
import {
  conveeError,
  createErrorFactory,
  isConveeErrorOf,
} from "@/error/index.ts";

const rows = [];
for (const domain of ["step", "plugin", "pipe", "runtime", "core", ""]) {
  for (const source of ["convee", "env/io", "λ", "e\u0301", "é", ""]) {
    for (const code of ["RUN_001", "run_001", "🛠", ""]) {
      const kind = createErrorFactory({ domain, source })({
        code,
        message: "failed",
        build(index: number) {
          const meta = { index };
          return index % 2 === 0 ? { meta } : { meta, message: "custom" };
        },
      });
      for (let mask = 0; mask < 8; mask++) {
        const actual = conveeError({
          code: mask & 1 ? " " : code,
          source: mask & 2 ? " " : source,
          domain: mask & 4 ? " " : domain,
          message: "different",
        });
        const error = kind(mask);
        rows.push([
          domain,
          source,
          code,
          mask,
          error.message,
          isConveeErrorOf(actual, kind),
          isConveeErrorOf(error, kind),
        ]);
      }
    }
  }
}
console.log(JSON.stringify(rows));
