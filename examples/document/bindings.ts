import { jcoBindings } from "@convee/wasm/jco";
// @deno-types="./generated/document.d.ts"
import { instantiate } from "./generated/document.js";
import { modules } from "./generated/modules.ts";

export const bindings = jcoBindings({
  instantiate,
  modules,
  imports: () => ({}),
  isApplicationError: (value: unknown) => value === "zero",
});
