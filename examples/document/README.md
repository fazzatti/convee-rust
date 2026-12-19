# A document pipeline in Rust and TypeScript

One [Rust library](src/lib.rs) defines two steps, `normalize` and `count_words`, and a pipeline named `summary`. The [WIT world](wit/world.wit) also exposes division, byte reversal, an instance-local counter and an intentional trap. Only functions listed in the world cross the component boundary.

[Lesson index](../README.md) · [WASM host lessons](../wasm/README.md) · [Guest guide](../../convee/src/guest/README.md)

## What to watch for

1. Start with [the native Rust definitions](src/lib.rs). The same input contains three words separated by spaces and a tab. Normalization keeps all three, including the non-Latin text and emoji.
2. Match the Rust exports to [the WIT contract](wit/world.wit). The `try fn` declaration for division transports an application error through a WIT result.
3. Read [the host bindings](bindings.ts) and [the host tests](document.integration.test.ts) together. A host hook changes the intermediate string. A call to the already-composed guest pipeline leaves no host boundary for that hook.
4. Observe the counter after a rejected division and after a trap. Only the trap needs a new instance. A retained byte array also survives a later call that grows guest memory.

## Try the example

Run these commands in `examples/document`. The build uses Rust with the `wasm32-unknown-unknown` target, Node 22.12 or newer, npm and Deno 2.

```sh
cargo test --locked
rustup target add wasm32-unknown-unknown
npm ci --ignore-scripts
npm run build
deno test --config=deno.json --allow-read=generated --allow-env=JCO_DEBUG document.integration.test.ts
```

The Rust test reports one passing test named `native_half_of_the_contract`. The Deno suite should pass both cases. Its first case checks **four words through separate exports and three through the guest pipeline**. Its second case checks that the counter advances from one to two after a declared error and starts at one again after a trap. The deliberate trap is caught by the test.

To try a change, replace the added word in the host hook with two words and change the first expected count from four to five. The guest's own summary still returns three. When editing Rust or WIT, rerun the build before running Deno so the generated assets and declarations correspond to the new code.

[build.mjs](build.mjs) embeds the WIT description from `wit-bindgen` into a component and emits Jco bindings, TypeScript declarations and SHA-256 digests of the core assets. [bindings.ts](bindings.ts) supplies those assets to Convee. The Rust host loads `generated/document.component.wasm` directly. The TypeScript host uses the generated JavaScript and core assets. Generated files stay outside source control.

## Keep the intermediate hook

```ts
import { pipe, plugin } from "@convee";
import { wasm } from "@convee/wasm";
import { bindings } from "@document/bindings";

const exports = wasm({ bindings });
await exports.preload();

const normalize = exports.step("normalize").use(
  plugin().onOutput((text: string) => text + " extra"),
);
const count = pipe([normalize, exports.step("countWords")]);

console.log(await count("  Two words ")); // 3
console.log(await exports.step("summary")("  Two words ")); // 2
```

The same guest works with the Rust host using the `wasmtime` feature. Rust binds the WIT spelling `count-words`. TypeScript uses Jco's `countWords`.

```rust
use convee::{prelude::*, wasm::component::Component};

async fn count(text: String) -> u32 {
    let module = wasm(Component::file("generated/document.component.wasm"));
    let exports = module.fresh();
    let normalize = exports.unary::<String, String>("normalize")
        .with_plugin(plugin().on_output(|s: String| s + " extra"));
    let words = exports.unary::<String, u32>("count-words");
    pipe(normalize).then(words)(text).await.unwrap()
}
```

The [native tests](tests/native_integration.rs), [TypeScript tests](document.integration.test.ts) and [Wasmtime tests](../../verification/abi/tests/component_integration.rs) cover the guest from each side. The counter demonstrates fresh and persistent lifetimes. The division error is declared and keeps an instance usable. The trap forces retirement.

CI also runs against the [pinned reference SDK](https://github.com/fazzatti/convee/tree/8309494b229c7e74bc932cfe20e8bf6e3bc59e59). See [verification](../../verification/README.md) to repeat the ABI and lifecycle comparisons.
