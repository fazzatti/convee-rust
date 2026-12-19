# Pipelines

Start with `pipe(first)` and append compatible steps with `.then(next)`. The final value becomes the pipeline output. A nested pipe behaves as one child, with its own plugin lifecycle.

```rust
use convee::prelude::*;

let words = step(|s: String| s.split_whitespace().count()).named("words");
let plural = step(|n: usize| format!("{n} words"));
let label = pipe(words.clone()).then(plural).named("label");
let extended = label.steps().last().previous()
    .with_plugin(plugin().on_output(|n: usize| n + 1));
assert_eq!(label("a b".into()).unwrap(), "2 words");
assert_eq!(extended("a b".into()).unwrap(), "3 words");

let display = chain![label, step(|s: String| s.to_uppercase())];
assert_eq!(display("a b".into()).unwrap(), "2 WORDS");
```

Each connection checks types at compile time. A tuple or vector remains one value. The first unrecovered child failure skips later children. The parent can recover from the child failure, including a failure in a child's input or output hook. `Either::Left` identifies a failure in the prefix and `Either::Right` identifies the appended child. A single async child makes the entire chain async.

```compile_fail
use convee::prelude::*;
let _ = pipe(step(|v: u8| v.to_string())).then(step(|v: u32| v + 1));
```

## Named selection

With the default `macros` feature, use `#[pipe]` to list named steps or pipelines in execution order. Separate names with semicolons and use at least one name. A module path such as `text::trim` generates the selector `.trim()`. Select a direct child with `.steps().name()`. Use `.get()` for the child alone or `.with_plugin(...)` to derive the whole pipeline. Repeated uses of a child get suffixes such as `.count_2()`.

```rust
#[cfg(feature = "macros")]
mod text {
    use convee::prelude::*;

    #[step]
    pub fn trim(value: &str) -> String { value.trim().into() }

    #[step]
    pub fn count(value: &str) -> usize { value.split_whitespace().count() }

    #[pipe]
    pub fn analyze() {
        trim;
        count;
    }
}
#[cfg(feature = "macros")]
{
    use convee::prelude::*;
    let version = text::analyze
        .with_plugin(plugin().on_output(|n: usize| n * 10))
        .steps().trim().with_plugin(plugin().on_output(|s: String| s + " end"))
        .steps().count().with_plugin(plugin().on_output(|n: usize| n + 1));
    assert_eq!(version(" one ".into()).unwrap(), 30);
    assert_eq!(text::analyze(" one ".into()).unwrap(), 1);
}
```

The final semicolon is optional. A single `pipe(first).then(next)` expression is also valid as the whole body. Use the builder directly for closures or steps chosen at runtime.

Use `.without_plugin(id)` at a selected position to remove type-preserving hooks only there. Use `.edit(...)` for a typed change such as undoing a recovery or editing a nested pipe. The closure receives the selected step and must return one with the same input and output types. The compiler checks the new error type against the surrounding chain.

```rust
use convee::prelude::*;

let add = step(|n: u32| n + 1).named("add");
let twice = pipe(add.clone()).then(add.clone());
let policy = plugin().named("double").on_output(|n: u32| n * 2);
let guarded = twice.steps().last().with_plugin(policy);
let plain = guarded.steps().last().without_plugin("double");
assert_eq!(guarded(1).unwrap(), 6);
assert_eq!(plain(1).unwrap(), 3);
assert_eq!(plain.children(), vec![add.id(), add.id()]);
assert!(plain.validate().is_ok());
```

A derived child must still fit the enclosing plugins. If the changed error type is incompatible, attach a matching outer recovery to the new chain.

## Identity

Use `.named(...)` for stable names in manual chains. `children()` lists direct IDs and `validate()` checks them without running. Reuse of one definition is allowed. Two different definitions with the same direct ID, or a child sharing its parent's ID, produce `PIP_DUPLICATE` before any lifecycle hooks run. Context history keeps the last completion per ID.

## Run a complete example

- [Build a pipeline from closures](https://github.com/fazzatti/convee-rust/blob/64a76e766e91014df271d1ea0c2b50dcd5fe960c/examples/pipelines/compose.rs) — Turn a line of inventory data into a label, then nest the same conversion in an export.
- [Customize one child of a named pipeline](https://github.com/fazzatti/convee-rust/blob/64a76e766e91014df271d1ea0c2b50dcd5fe960c/examples/pipelines/named-child.rs) — Add a channel-specific prefix before counting words, then decorate the completed receipt.
- [Edit one use of a repeated step](https://github.com/fazzatti/convee-rust/blob/64a76e766e91014df271d1ea0c2b50dcd5fe960c/examples/pipelines/selected-occurrence.rs) — Apply a correction after the second of three identical increments, then undo it.

See the [commands and expected results](https://github.com/fazzatti/convee-rust/tree/64a76e766e91014df271d1ea0c2b50dcd5fe960c/examples/pipelines) or the [complete lesson index](https://github.com/fazzatti/convee-rust/tree/64a76e766e91014df271d1ea0c2b50dcd5fe960c/examples).
