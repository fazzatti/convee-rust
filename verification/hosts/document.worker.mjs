import { worker } from "./package/workers/index.js";
import { wasm } from "./package/wasm/index.js";
import { bindings } from "./document-bindings.mjs";

export default worker(wasm({ bindings }).step("summary"), {
  module: import.meta.url,
});
