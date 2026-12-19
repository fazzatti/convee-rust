import { jcoBindings } from "@convee/wasm/jco";
// @deno-types="@document/types"
import { instantiate } from "@document/guest";
import { modules } from "@document/assets";

// Pair generated component code with its exact asset manifest. Build a fresh
// imports object per guest. Only the error declared by divide is recoverable.
export const bindings = jcoBindings({
  instantiate,
  modules,
  imports: () => ({}),
  isApplicationError: (value: unknown) => value === "zero",
});
