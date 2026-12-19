// Generate outcomes from the pinned SDK, including its native worker fixture.
import { concurrent, step } from "@convee";
import { parallel, persistentParallel } from "@convee/workers";
import definition, { type Input } from "@test/workers/registry.ts";

const tasks = {
  operation: {
    concurrency: 2,
    run: step(async (input: Input) => {
      await Promise.resolve();
      if (input.operation === "error") throw new Error("No document");
      return { value: (input.value ?? 0) + 1 };
    }),
  },
};
const workers = { operation: { worker: definition, count: 2 } };

function plan<T>(mask: number, job: (input: Input) => T) {
  const jobs = Array.from(
    { length: 6 },
    (_, i) => job({ operation: mask & (1 << i) ? "error" : "value", value: i }),
  );
  return [[1, 0], [3, 2], [5, 4], [0, 5]].map(([a, b]) =>
    [jobs[a], jobs[b]] as const
  );
}

function encode(value: unknown): number {
  if (typeof value !== "object" || value === null) {
    throw new Error("Invalid outcome");
  }
  if ("status" in value && value.status === "rejected") return -1;
  if (!("value" in value)) throw new Error("Missing result");
  if ("status" in value && value.status === "fulfilled") {
    return encode(value.value);
  }
  if (typeof value.value !== "number") throw new Error("Invalid result");
  return value.value;
}

const rows: string[] = [];
for (const mode of ["all", "collect"] as const) {
  const local = concurrent({
    mode,
    tasks,
    split: ({ operation }, mask: number) => plan(mask, operation.job),
    join: (values) => values.flat().map(encode).join(","),
  });
  await using owner = persistentParallel({
    mode,
    workers,
    split: ({ operation }, mask: number) => plan(mask, operation.job),
    join: (values) => values.flat().map(encode).join(","),
  });
  await owner.ready();
  for (const [kind, unit] of [["CNC", local], ["WRK", owner.step]] as const) {
    for (let mask = 0; mask < 64; mask++) {
      let row: string;
      try {
        row = await unit(mask);
      } catch (error) {
        if (
          !(error instanceof Error) || !("code" in error) ||
          !(error.cause instanceof AggregateError)
        ) throw error;
        row = [error.code, error.cause.errors.length].join(",");
      }
      rows.push([mode, kind, mask, row].join("|"));
    }
  }
}

// Identical calls have different state boundaries depending on ownership.
const one = { operation: { worker: definition, count: 1 } };
const fresh = parallel({
  workers: one,
  split: ({ operation }) => [operation.job({ operation: "state" })] as const,
  join: ([v]) => v.counter,
});
await using persistent = persistentParallel({
  workers: one,
  reopenOnUse: true,
  split: ({ operation }) => [operation.job({ operation: "state" })] as const,
  join: ([v]) => v.counter,
});
const calls = [
  await fresh(),
  await fresh(),
  await persistent.step(),
  await persistent.step(),
];
await persistent.close();
calls.push(await persistent.step());
rows.push("state|" + calls.join(","));
console.log(rows.join("\n"));
