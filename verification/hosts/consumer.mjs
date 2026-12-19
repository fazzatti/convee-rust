// Use the pinned SDK's compiled consumer without modifying its sources.
import {
  copyFile,
  mkdir,
  readdir,
  readFile,
  writeFile,
} from "node:fs/promises";
import { createRequire } from "node:module";
import { fileURLToPath, pathToFileURL } from "node:url";

const runtime = process.argv[2];
const ref = new URL("../../examples/document/reference/", import.meta.url);
const root = new URL(".artifacts/runtime-consumer/", ref);
const generated = new URL("../generated/", ref);
const dest = new URL("document/", root);
await mkdir(dest, { recursive: true });
for (const name of await readdir(generated)) {
  if (!/^(document[.].*[.]wasm|document[.]js|modules[.]ts)$/.test(name)) {
    continue;
  }
  // The manifest generator emits a plain object literal with no type annotations.
  await copyFile(
    new URL(name, generated),
    new URL(name.replace(/\.ts$/, ".js"), dest),
  );
}
for (
  const name of [
    "document-bindings.mjs",
    "document_integration.mjs",
    "document.worker.mjs",
  ]
) {
  let source = await readFile(new URL(name, import.meta.url), "utf8");
  if (runtime === "browsers" && name === "document.worker.mjs") {
    source = source.replace(
      '"./package/workers/index.js"',
      '"@convee/workers"',
    );
  }
  await writeFile(new URL(name, root), source);
}
const results = [];
const expected = 16;
function record(host, mode, version, result) {
  if (result.error || new Set(result.checks).size !== expected) {
    throw new Error(JSON.stringify({ host, mode, result }));
  }
  results.push({ host, mode, version, ...result });
  console.log(
    `${host} ${mode} ${version} passed ${result.checks.length} guest checks`,
  );
}

async function browsers() {
  const require = createRequire(new URL("test/runtime/package.json", ref));
  const vite = await import(pathToFileURL(require.resolve("vite")).href);
  const playwright = require("playwright");
  const { conveeWorkers } = await import(
    new URL("package/workers/vite.js", root)
  );
  const config = {
    root: fileURLToPath(root),
    configFile: false,
    logLevel: "warn",
    plugins: [conveeWorkers()],
    resolve: {
      alias: {
        "@convee/workers": fileURLToPath(
          new URL("package/workers/index.js", root),
        ),
      },
    },
    build: { outDir: "document-dist", target: "esnext", assetsInlineLimit: 0 },
    server: { host: "127.0.0.1", port: 0 },
    preview: { host: "127.0.0.1", port: 0 },
  };
  await writeFile(
    new URL("index.html", root),
    '<!doctype html><meta charset="utf-8"><script type="module" src="/document_integration.mjs"></script>',
  );
  for (const mode of ["development", "production"]) {
    if (mode === "production") await vite.build(config);
    const server = mode === "development"
      ? await vite.createServer(config)
      : await vite.preview(config);
    try {
      if (mode === "development") await server.listen();
      for (const name of ["chromium", "firefox", "webkit"]) {
        const browser = await playwright[name].launch();
        try {
          const page = await browser.newPage();
          const errors = [];
          page.on("pageerror", (error) => {
            errors.push(error.message);
            console.error(name, error.message);
          });
          page.on("console", (event) => {
            if (event.type() === "error") console.error(name, event.text());
          });
          await page.goto(server.resolvedUrls.local[0]);
          await page.waitForFunction(
            () => globalThis.documentResult !== undefined,
            null,
            { timeout: 60000 },
          );
          const result = await page.evaluate(() => globalThis.documentResult);
          if (errors.length) throw new Error(errors.join(", "));
          record(name, mode, browser.version(), result);
        } finally {
          await browser.close();
        }
      }
    } finally {
      if (mode === "development") await server.close();
      else {await new Promise((resolve, reject) =>
          server.httpServer.close((e) => e ? reject(e) : resolve())
        );}
    }
  }
}

try {
  if (runtime === "browsers") await browsers();
  else {
    if (!["node", "bun"].includes(runtime)) throw new Error("Unknown host");
    await import(new URL("document_integration.mjs", root));
    record(
      runtime,
      "esm",
      process.versions.bun ?? process.version,
      globalThis.documentResult,
    );
  }
} finally {
  await writeFile(
    new URL("document-hosts.json", root),
    JSON.stringify(results, null, 2) + "\n",
  );
}
