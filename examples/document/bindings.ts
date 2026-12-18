import { jcoBindings } from "@convee/wasm/jco";
// @deno-types="@document/types"
import { instantiate } from "@document/guest";
import { modules } from "@document/assets";

export const bindings = jcoBindings({
  instantiate,
  modules,
  imports: () => ({}),
  isApplicationError: (value: unknown) => value === "zero",
});
