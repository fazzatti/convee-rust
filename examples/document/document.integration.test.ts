import { describe, it } from "@std/testing/bdd";
import { pipe, plugin } from "@convee";
import { persistentWasm, wasm, WasmError } from "@convee/wasm";
import { bindings } from "@document/bindings";

function check(condition: boolean) {
  if (!condition) throw new Error("Unexpected component result");
}

describe("Rust component from Convee TypeScript", () => {
  it("retains the individual pipeline boundaries", async () => {
    // Pay preparation once. Each invocation still starts with clean guest memory.
    const fresh = wasm({ bindings });
    await fresh.preload();
    const trace: string[] = [];
    // Record the intermediate value and deliberately add a fourth word. A
    // single summary call below keeps the original three-word result.
    const normalize = fresh.step("normalize").use(
      plugin().onOutput((text: string) => {
        trace.push(text);
        return text + " extra";
      }),
    );
    const words = pipe([normalize, fresh.step("countWords")]);
    const input = "  Olá\t世界 🌍  ";
    check(await words(input) === 4);
    check(trace.length === 1 && trace[0] === "olá\t世界 🌍");
    check(await fresh.step("summary")(input) === 3);
    const inc = fresh.step("increment");
    check(await inc() === 1 && await inc() === 1);
  });

  it("WIT results preserve a reusable instance and traps retire it", async () => {
    // Keep one session across calls and dispose it when the test scope exits.
    await using owner = persistentWasm({ bindings, reopenOnUse: true });
    await owner.ready();
    const inc = owner.step("increment");
    const divide = owner.step("divide");
    check(await inc() === 1);
    check(await divide(9, 3) === 3);
    // A declared WIT error leaves the counter alive. The next increment
    // must continue from one even after the rejected division.
    let caught = false;
    try {
      await divide(9, 0);
    } catch (error) {
      caught = error instanceof WasmError &&
        error.code === "WASM_APPLICATION" &&
        error.cause === "zero";
    }
    check(caught);
    check(await inc() === 2);
    // Force a much larger allocation after saving a small result. The
    // earlier bytes belong to the caller and must remain readable.
    const reverse = owner.step("reverse");
    const before = await reverse(Uint8Array.of(0, 255, 12));
    await reverse(new Uint8Array(2_000_000));
    check(before.join(",") === "12,255,0");
    // A trap retires this guest. Its replacement starts from zero, and
    // a later close and reopen creates another fresh counter.
    let trapped = false;
    try {
      await owner.step("trap")();
    } catch (error) {
      trapped = error instanceof WebAssembly.RuntimeError;
    }
    check(trapped);
    check(await inc() === 1);
    await owner.close();
    check(await inc() === 1);
  });
});
