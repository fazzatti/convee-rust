import { describe, it } from "@std/testing/bdd";
import { pipe, plugin } from "@convee";
import { persistentWasm, wasm, WasmError } from "@convee/wasm";
import { bindings } from "@document/bindings";

function check(condition: boolean) {
  if (!condition) throw new Error("Unexpected component result");
}

describe("Rust component from Convee TypeScript", () => {
  it("retains the individual pipeline boundaries", async () => {
    const fresh = wasm({ bindings });
    await fresh.preload();
    const trace: string[] = [];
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
    await using owner = persistentWasm({ bindings, reopenOnUse: true });
    await owner.ready();
    const inc = owner.step("increment");
    const divide = owner.step("divide");
    check(await inc() === 1);
    check(await divide(9, 3) === 3);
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
    const reverse = owner.step("reverse");
    const before = await reverse(Uint8Array.of(0, 255, 12));
    await reverse(new Uint8Array(2_000_000));
    check(before.join(",") === "12,255,0");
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
