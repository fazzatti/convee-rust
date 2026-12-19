// Drive the exact TypeScript release used for interoperability. Each row
// is compared with the Rust API on the same input and fault schedule.
import { makePlugin, makeUnit, modes } from "@test/support/runtime.ts";

const rows: string[] = [];
for (const mode of modes) {
  for (let mask = 0; mask < 256; mask++) {
    const trace: string[] = [];
    function visit(name: string, bit: number) {
      trace.push(name);
      if (mask & bit) throw new Error(name);
    }

    const gate = makePlugin({
      input(v) {
        visit("input", 1);
        return Number(v) + 1;
      },
      error() {
        visit("translate", 4);
        return new Error("replacement");
      },
      output(v) {
        visit("output", 32);
        return Number(v) + 2;
      },
      finally() {
        visit("release", 64);
      },
    }, "gate");
    const recover = makePlugin({
      error() {
        visit("recover", 8);
        return mask & 16 ? new Error("propagate") : 5;
      },
      finally() {
        visit("audit", 128);
      },
    }, "recover");
    const end = makePlugin({
      finally() {
        trace.push("end");
      },
    }, "end");
    const execute = makeUnit(mode, (v) => {
      visit("body", 2);
      return Number(v) * 2;
    }, [gate, recover, end]);
    let value: unknown;
    try {
      value = await execute(4);
    } catch {
      value = "failed";
    }
    rows.push([mode, mask, value, trace.join(",")].join("|"));
  }
}
console.log(rows.join("\n"));
