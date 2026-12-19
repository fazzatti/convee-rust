# Plugins and hook order

[Lesson index](../README.md) · [SDK guide](../../convee/src/plugin/README.md)

Keep the body reusable. These examples change behavior for one caller, follow a recovery through every hook, and turn configuration into a reusable Rust type.

Run these commands from `examples/` with Rust 1.88 or later. Each program is independent. The checks stop execution if a result differs from the explanation.

<a id="one-plugin"></a>

## Attach a one-off input policy

Reuse a badge printer and trim stray whitespace for just one caller. Follow [`one-plugin.rs`](one-plugin.rs).

```sh
cargo run --locked --quiet --bin one-plugin
```

1. Keep the original definition alive and derive the configured one with `with_plugin`.
2. Removal by ID creates another local definition. The final comparison verifies that its output agrees with the original.

Expected output

```text
Kiosk [Ada] / original [ Ada ]
```

**Try it yourself** — Replace the input rule with an output rule that trims the formatted string. Notice why whitespace inside the brackets survives.

<a id="hook-order"></a>

## Follow the four hook phases

Observe how two policies transform a value, recover a failure and run cleanup. Follow [`hook-order.rs`](hook-order.rs).

```sh
cargo run --locked --quiet --bin hook-order
```

1. The first policy trims before the second inspects the input. The body receives exactly what the inspector prints.
2. Failed parsing triggers recovery. The fallback 20 passes through calibration before the second policy sees 22.
3. Cleanup proceeds in registration order. Compare the lines with the hook declarations to see the phase boundaries.

Expected output

```text
input [??]
body received ??
recovered missing as 20
output 22
sensor cleanup
log cleanup
```

**Try it yourself** — Supply a numeric reading of 18. The output stays 22 and the recovery line disappears.

<a id="configured-plugin"></a>

## Compose reusable plugin types

Share a normalizer, then choose a different validation policy for each label printer. Follow [`configured-plugin.rs`](configured-plugin.rs).

```sh
cargo run --locked --quiet --bin configured-plugin
```

1. A free input hook changes the label. The two-method plugin reads its own configuration on input and output.
2. Derive two printers from the same base. Only the smaller rejects a four-byte name. Observe that the prefix is added after the check.

Expected output

```text
Narrow rejected. Wide printed L/rust.
```

**Try it yourself** — Try a non-ASCII label. Compare the byte count used here with a character count before choosing a real display limit.
