// This fixture runs against the compiled package in the isolated consumer.
import { concurrent, pipe, plugin } from "./package/index.js";
import { persistentWasm, wasm, WasmError } from "./package/wasm/index.js";
import { parallel } from "./package/workers/index.js";
import { bindings } from "./document-bindings.mjs";
import definition from "./document.worker.mjs";

const checks = [];
function equal(actual, expected, label) {
  if (actual !== expected) {
    throw new Error(`${label}: expected ${expected}, received ${actual}`);
  }
  checks.push(label);
}

async function exercise() {
  const source = "  Olá\t世界 🌍  ";
  const guest = wasm({ bindings });
  const normalize = guest.step("normalize", { id: "clean" });
  const count = guest.step("countWords", { id: "count" });
  const trace = [];
  normalize.use(
    plugin().onOutput((value) => {
      trace.push(value);
      return value + " extra";
    }),
  );
  equal(await pipe([normalize, count])(source), 4, "hook between exports");
  equal(trace.join("|"), "olá\t世界 🌍", "unicode");
  equal(await guest.step("summary")(source), 3, "guest pipeline");
  const fresh = guest.step("increment");
  equal(await fresh(), 1, "first instance");
  equal(await fresh(), 1, "fresh instance");
  const persistent = persistentWasm({ bindings, reopenOnUse: true });
  try {
    await persistent.ready();
    const next = persistent.step("increment");
    equal(await next(), 1, "persistent instance");
    const division = persistent.step("divide");
    equal(await division(8, 2), 4, "WIT success");
    let failed = false;
    try {
      await division(8, 0);
    } catch (e) {
      failed = e instanceof WasmError && e.code === "WASM_APPLICATION" &&
        e.cause === "zero";
    }
    equal(failed, true, "typed application failure");
    equal(await next(), 2, "domain failure keeps instance");
    const reverse = persistent.step("reverse");
    const bytes = await reverse(Uint8Array.of(1, 0, 255));
    await reverse(new Uint8Array(2_000_000));
    equal(bytes.join(","), "255,0,1", "owned result after memory growth");
    let trapped = false;
    try {
      await persistent.step("trap")();
    } catch (e) {
      trapped = e instanceof WebAssembly.RuntimeError;
    }
    equal(trapped, true, "trap");
    equal(await next(), 1, "new session after trap");
    await persistent.close();
    equal(await next(), 1, "reopened generation");
  } finally {
    await persistent.dispose();
  }
  const inputs = [source, "one", "one two", ""];
  const grouped = (handle, texts) => texts.map((s) => handle.job(s));
  const join = (values) => values.join(",");
  const local = concurrent({
    tasks: { count: guest.step("summary") },
    concurrency: 2,
    split: ({ count }, texts) => grouped(count, texts),
    join,
  });
  equal(await local(inputs), "3,1,2,0", "local async fan-out");
  const remote = parallel({
    workers: { count: { worker: definition, count: 2 } },
    split: ({ count }, texts) => grouped(count, texts),
    join,
  });
  equal(await remote(inputs), "3,1,2,0", "dedicated workers");
  equal(await remote(["a b c"]), "3", "transient worker reuse");
  return { checks };
}

try {
  const result = await exercise();
  console.log(JSON.stringify(result));
  globalThis.documentResult = result;
} catch (error) {
  globalThis.documentResult = { error: String(error), checks };
  throw error;
}
