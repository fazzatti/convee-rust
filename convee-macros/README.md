# Convee attribute macros

Use the `convee` crate's default `macros` feature. Its prelude re-exports the attributes alongside the ordinary constructors. Generated paths use `::convee`. Keep the dependency named `convee` or expose a renamed dependency with `extern crate my_alias as convee;` at the crate root.

```rust
use convee::prelude::*;

#[step]
fn square(n: u8) -> u16 { u16::from(n).pow(2) }

#[step]
fn render(n: u16) -> String { n.to_string() }

#[plugin(input)]
fn cap(n: &mut u8) { *n = (*n).min(10); }

#[pipe]
fn label() {
    square;
    render;
}

fn main() {
    let limited = label.steps().square().with_plugin(cap);
    assert_eq!(limited(12).unwrap(), "100");
    assert_eq!(label(12).unwrap(), "144");
}
```

## `#[step]`

Annotate a free function. The generated name is a constant step you can call, inspect, compose or derive from. Use `#[step(id = "stable-name")]` for a custom identifier. The ID must be a constant expression so that inspection and execution always agree. Named steps, pipelines and hooks reuse a small name allocation after first use. Each call still creates its own execution plan and invocation state. The macro recognizes `Result<O, E>`, plain return values and `async fn`. Use the concrete `Result` spelling for fallible functions. Multiple ordinary parameters become a tuple. The framework injects one `Context<S>` or `&Context<S>`. Generic state requirements may specify capability traits.

A borrowed argument reads the shared version. A single `&mut T` with an omitted return type edits and forwards `T`. Write `-> ()` to discard the edit. Use `#[step(pass)]` for a validator or fallible editor returning `()` or `Result<(), E>`. All data parameters must be borrowed. The input, including a tuple, becomes the output on success. Combine options as `#[step(id = "validate", pass)]`.

## `#[plugin]`

Annotate a free function with `#[plugin(input)]`, `#[plugin(output)]`, `#[plugin(error)]` or `#[plugin(finally)]`. For a configurable plugin, put `#[plugin]` on an inherent `impl` of a cloneable, thread-safe struct and annotate methods with `#[input]`, `#[output]`, `#[error]` and `#[finally]`. Use a concrete configuration type and a shared `&self` receiver. Each phase may appear once. Generic methods can name the same context state differently, such as `Context<S>` on input and `Context<App>` on output. The caller supplies one state satisfying all their trait bounds. An error hook accepts the domain error and optionally the borrowed effective input. Cleanup receives only the optional context. An observer borrows `&T`, a mutator takes `&mut T`, and a replacement takes ownership and returns `T`. An observer that takes ownership and returns `()` or `Result<(), E>` receives a clone so the original value can continue through the chain. An explicit `&'static str` stays a static reference, while a plain `&str` borrows a `String`. Errors may be returned as `Result` or `Recovery`. An async hook needs an async target.

## `#[pipe]`

Declare a plain, parameterless `fn` and list one or more named steps or pipelines in execution order. Separate names with semicolons. The last semicolon is optional. Module paths such as `text::trim` work too. The first step determines the input and the last determines the output. The compiler checks every connection.

A single `pipe(first).then(next)` expression also works as the entire body. Mixing the two forms or adding arbitrary statements fails at compile time.

Generated child selectors retain the rest of the pipeline after each edit. Repeated occurrences get numbered selectors. Use `.edit(|child| ...)` at a selector to change the selected definition and rebuild its parent. Use `.without_plugin(id)` there to omit type-preserving registrations. For closures or values assembled at runtime, compose with `pipe` or `chain!` directly.

The examples in this guide are checked against the packaged SDK. The proc macro crate itself has no runtime dependency on it.

## Choose a declaration

| Goal | Write | Caller provides |
| --- | --- | --- |
| A reader | `#[step] fn words(s: &str) -> usize` | An owned `String` |
| A validator | `#[step(pass)] fn check(s: &str) -> Result<(), E>` | The input again becomes the output on success |
| An editor | `#[step] fn trim(s: &mut String)` | An owned string, returned after editing |
| An explicit sink | `#[step] fn consume(s: &mut String) -> ()` | An owned string, then observes a unit result |
| A service | `#[step] fn load(key: u64, ctx: &Context<App>) -> String` | A key through `run_with(&context, key)` |
| A reusable policy | `#[plugin] impl Limit` | A cloneable configuration with annotated hook methods |
| A selector | `#[pipe] fn process() { read; render; }` | The first child's input |

An async child makes the complete pipeline awaitable. A synchronous target can accept an async plugin after `.as_async()`. A pure computation lifted this way still runs on the polling thread. For CPU work, choose a dedicated worker.

## Debug a composition

1. Compile each child independently. Check whether the caller needs to own a string, a vector or a tuple.
2. If inference fails after adding a hook, annotate its input and its error type. An input validation error and a body error can have different types. Keep the returned definition.
3. When applying a plugin to a child, check the child’s value at that boundary. A hook on the whole pipeline sees only the outer signature.
4. For repeated steps use the numbered selectors. If distinct definitions have identical IDs, assign unambiguous names before composition.
5. If an application renames the dependency in Cargo, expose the generated path with `extern crate my_alias as convee;` at the crate root. Prefer the published name for ordinary use.

Run [the three plugin lessons](https://github.com/fazzatti/convee-rust/tree/64a76e766e91014df271d1ea0c2b50dcd5fe960c/examples/plugins), [named pipelines](https://github.com/fazzatti/convee-rust/tree/64a76e766e91014df271d1ea0c2b50dcd5fe960c/examples/pipelines) and [trait-based context](https://github.com/fazzatti/convee-rust/blob/64a76e766e91014df271d1ea0c2b50dcd5fe960c/examples/context/capability.rs) for complete examples.
