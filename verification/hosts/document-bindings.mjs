import { jcoBindings } from "./package/wasm/jco.js";
import { instantiate } from "./document/document.js";
import { modules } from "./document/modules.js";

export const bindings = jcoBindings({
  instantiate,
  modules,
  imports: () => ({}),
  isApplicationError: (error) => error === "zero",
});
