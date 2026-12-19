# Plugins

A plugin supplies one or more hooks. Attach it to a step, pipeline or batch with `with_plugin`. Every attachment derives a new definition. For a one-off adjustment, invoke the derived value immediately.

```rust
use convee::prelude::*;

let parse = try_step(|text: String| text.parse::<u32>());
let policy = plugin().named("quantity")
    .on_input(|s: String| s.trim().to_owned())
    .recover(|_: std::num::ParseIntError| 0u32)
    .on_output(|n: u32| n.min(99))
    .on_finally(|| {});
assert!(policy.info().supports(Phase::Input));
let bounded = parse.with_plugin(policy);
assert_eq!(bounded(" 107 ".into()).unwrap(), 99);
assert_eq!(bounded("none".into()).unwrap(), 0);
assert!(bounded.without_last_plugin()("none".into()).is_err());
assert!(parse(" 107 ".into()).is_err());
```

## Hook order

| Phase | Methods | What happens |
| --- | --- | --- |
| Input | `inspect_input`, `edit_input`, `on_input`, `on_input_with`, `try_input`, `async_input` | Each registration transforms the previous effective input. A rejection skips the body |
| Error | `on_error`, `on_error_with_input`, `on_error_with`, `recover`, `async_error`, `async_error_with` | A failed body supplies its typed error. Return `Err(next)` to continue or `Ok(output)` to recover |
| Output | `inspect_output`, `edit_output`, `on_output`, `on_output_with`, `try_output`, `async_output` | Transform the successful or recovered output |
| Finally | `on_finally`, `on_finally_with`, `try_finally`, `async_finally` | Run all cleanup handlers, including those whose earlier hooks were skipped |

An inspector takes `&T` and returns unit. An editor takes `&mut T` and forwards the edited value. Neither changes the error type. A borrowed hook can reuse its argument across readers. An edit preserves versions that a live context or retained snapshot can still observe. For a replacement value, use `on_input` or `on_output`.

```rust
use convee::prelude::*;

let policy = plugin()
    .edit_input(|s: &mut String| s.make_ascii_lowercase())
    .inspect_output(|n: &usize| assert_eq!(*n, 2));
let count = step_ref(|s: &String| s.matches("ok").count());
assert_eq!(count.with_plugin(policy)("OK ok".into()).unwrap(), 2);
```

The finalizer builder checks the callback signature immediately. Use `on_finally` for a synchronous callback returning `()`, `try_finally` for a synchronous `Result<(), H>`, or `async_finally` for a future resolving to `Result<(), H>`.

Registrations run in attachment order within each phase. Handler declaration order is immaterial. A rejected input or output skips recovery at that level. An enclosing pipe can handle it. An unwinding error handler stops sibling recovery. Cleanup failures are aggregated in registration order.

`on_failure`, `async_error` and `async_error_with` have access to the full `ConveeError` and effective input, including runtime and child cleanup failures. A successful return from those handlers explicitly accepts the failure. Prefer typed domain recovery when cleanup failures must remain visible.

```rust
use convee::prelude::*;

let scale = plugin().named("scale")
    .on_input_with(|n: u32, c: &Context<u32>| {
        c.invocation().set("original", n);
        n * c.state()
    })
    .on_finally_with(|c: &Context<u32>| {
        let input = c.invocation().remove::<u32>("original").unwrap();
        c.local().set("last", *input);
    });
let unit = step(|n: u32| n).with_plugin(scale);
let ctx = Context::new(3u32);
assert_eq!(unit.run_with(&ctx, 4).unwrap(), 12);
assert_eq!(ctx.plugin_state("scale").get::<u32>("last").as_deref(), Some(&4));
assert_eq!(unit.without_plugin("scale").run_with(&ctx, 4).unwrap(), 4);
```

Use `async_error_with` when recovery needs services or the current invocation. The frame remains available across an await. A copied context loses access to the live frame when that hook exits.

```rust
use convee::prelude::*;
use std::sync::Arc;

async fn example() {
    let load = async_step(|key: u32| async move { Err::<u32, _>(key) });
    let cached = load.with_plugin(plugin().async_error_with(
        |error: ConveeError<u32>, key: Arc<u32>, ctx: Context<u32>| async move {
            if *key == 7 { Ok(*ctx.state()) } else { Err(error) }
        },
    ));
    assert_eq!(cached.run_with(&Context::new(42u32), 7).await.unwrap(), 42);
}
# tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(example());
```

`plugins()` returns registration metadata. `without_plugin(id)` omits matching outer registrations when the error type stays the same. `without_last_plugin()` restores the previous type even when the most recent plugin changed it.

Use `#[plugin(input)]` on a single hook, or `#[plugin]` on a configuration's inherent implementation. A borrowed handler can observe `&T` or modify the current `&mut T` in place. Returning a value replaces the current value. A by-value handler returning `()` or `Result<(), E>` receives an independent clone and forwards the original on success. Use `&T` for read-only validation to avoid this clone.

```rust
#[cfg(feature = "macros")]
mod rules {
    use convee::prelude::*;

    #[plugin(input)]
    pub fn normalize(s: &mut String) { s.make_ascii_lowercase(); }

    #[derive(Clone)]
    pub struct Limit(pub usize);

    #[plugin]
    impl Limit {
        #[input]
        fn check(&self, text: &String) -> Result<(), &'static str> {
            if text.len() <= self.0 { Ok(()) } else { Err("too long") }
        }

        #[output]
        fn suffix(&self, s: String) -> String { s + "!" }
    }
}
#[cfg(feature = "macros")]
{
    use convee::prelude::*;
    let shout = step(|s: String| s).with_plugin(rules::normalize).with_plugin(rules::Limit(3));
    assert_eq!(shout("ABC".into()).unwrap(), "abc!");
    assert!(shout("ABCD".into()).is_err());
}
```

A plugin needs at least one hook. The builder accepts one registration per phase. Use `.as_async()` before attaching asynchronous hooks to synchronous definitions.

```compile_fail
use convee::prelude::*;
let _ = step(|n: u8| n).with_plugin(plugin());
```

```compile_fail
use convee::prelude::*;
let delayed = plugin().async_output(|n: u8, _: Context| async move { Ok::<_, ()>(n) });
let _ = step(|n: u8| n).with_plugin(delayed);
```

## Run a complete example

- [Attach a one-off input policy](https://github.com/fazzatti/convee-rust/blob/64a76e766e91014df271d1ea0c2b50dcd5fe960c/examples/plugins/one-plugin.rs) — Reuse a badge printer and trim stray whitespace for just one caller.
- [Follow the four hook phases](https://github.com/fazzatti/convee-rust/blob/64a76e766e91014df271d1ea0c2b50dcd5fe960c/examples/plugins/hook-order.rs) — Observe how two policies transform a value, recover a failure and run cleanup.
- [Compose reusable plugin types](https://github.com/fazzatti/convee-rust/blob/64a76e766e91014df271d1ea0c2b50dcd5fe960c/examples/plugins/configured-plugin.rs) — Share a normalizer, then choose a different validation policy for each label printer.

See the [commands and expected results](https://github.com/fazzatti/convee-rust/tree/64a76e766e91014df271d1ea0c2b50dcd5fe960c/examples/plugins) or the [complete lesson index](https://github.com/fazzatti/convee-rust/tree/64a76e766e91014df271d1ea0c2b50dcd5fe960c/examples).
