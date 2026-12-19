# Convee attribute macros

Use the `convee` crate's default `macros` feature. Its prelude re-exports the attributes alongside the ordinary constructors. Keep the dependency named `convee` so the generated paths resolve.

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
