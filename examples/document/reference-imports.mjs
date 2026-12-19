import { readFile, writeFile } from "node:fs/promises";

// Overlay only the pinned reference SDK modules for the interoperability suite.
const read = async (path) =>
  JSON.parse(await readFile(new URL(path, import.meta.url), "utf8"));
const { imports } = await read("./deno.json");
const reference = await read("./reference/deno.json");
for (const [name, entry] of Object.entries(reference.imports)) {
  if (name === "@/" || name.startsWith("@convee") || name === "@test/") {
    if (!entry.startsWith("./")) throw new Error("Expected a local SDK import");
    imports[name] = "./reference/" + entry.slice(2);
  }
}
await writeFile(
  new URL("./reference.json", import.meta.url),
  JSON.stringify({ imports }, null, 2) + "\n",
);
