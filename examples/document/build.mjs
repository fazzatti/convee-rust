import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdir, readFile, writeFile } from "node:fs/promises";
import { componentNew, transpile } from "@bytecodealliance/jco";

const root = new URL("./", import.meta.url);
const dest = new URL("generated/", root);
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
    "target/wasm32-unknown-unknown/release/convee_document.wasm",
    root,
  ),
);
const component = await componentNew(core);
const { files, imports } = await transpile(component, {
  name: "document",
  instantiation: "async",
  base64Cutoff: 0,
  wasiShim: false,
  nodejsCompat: false,
  noComponentErrorWrapping: true,
});
if (imports.length) {
  throw new Error("Unexpected imports " + JSON.stringify(imports));
}

await mkdir(dest, { recursive: true });
await writeFile(new URL("document.component.wasm", dest), component);
const assets = [];
for (const [name, bytes] of Object.entries(files)) {
  const url = new URL(name, dest);
  if (!url.href.startsWith(dest.href)) throw new Error("Invalid output path");
  await writeFile(url, bytes);
  if (!name.endsWith(".wasm")) continue;
  const hash = createHash("sha256").update(bytes).digest("hex");
  assets.push(
    "  " + JSON.stringify(name) + ": { source: new URL(" +
      JSON.stringify("./" + name) + ", import.meta.url), sha256: " +
      JSON.stringify(hash) + " },",
  );
}
if (!assets.length) throw new Error("No core WASM files generated");
await writeFile(
  new URL("modules.ts", dest),
  "export const modules = {\n" + assets.join("\n") + "\n};\n",
);
console.log({
  core: core.length,
  component: component.length,
  assets: assets.length,
});
