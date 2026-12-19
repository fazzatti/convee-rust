// Rebuild the exact Rust guest used in the TypeScript SDK's ABI tests.
import { execFileSync } from "node:child_process";
import { readFile, writeFile } from "node:fs/promises";
import { componentNew } from "@bytecodealliance/jco";

const root = new URL("./reference/examples/rust-abi/", import.meta.url);
execFileSync("cargo", [
  "build",
  "--locked",
  "--release",
  "--target",
  "wasm32-unknown-unknown",
], {
  cwd: root,
  stdio: "inherit",
});
const core = await readFile(
  new URL(
    "target/wasm32-unknown-unknown/release/convee_rust_abi.wasm",
    root,
  ),
);
const component = await componentNew(core);
await writeFile(
  new URL("./generated/abi.component.wasm", import.meta.url),
  component,
);
