;; A complete Component Model fixture. Each core instance owns its counter.
;; The exported names and WIT types below are the contract with the Rust host.
(component
  (core module $math
    ;; Share the compiled instructions without sharing this mutable global
    ;; across instances. A newly instantiated counter starts at zero.
    (global $calls (mut i32) (i32.const 0))

    ;; Two independent arithmetic exports leave room for a host-side hook.
    (func (export "double") (param i32) (result i32)
      local.get 0 i32.const 2 i32.mul)
    (func (export "square") (param i32) (result i32)
      local.get 0 local.get 0 i32.mul)

    ;; The first successful call returns one. A trap deliberately aborts one
    ;; invocation so we can observe how the owner replaces a failed instance.
    (func (export "increment") (result i32)
      global.get $calls i32.const 1 i32.add global.set $calls global.get $calls)
    (func (export "trap") unreachable))

  ;; Lift the low-level core signatures into typed component exports.
  (core instance $i (instantiate $math))
  (func (export "double") (param "value" u32) (result u32)
    (canon lift (core func $i "double")))
  (func (export "square") (param "value" u32) (result u32)
    (canon lift (core func $i "square")))
  (func (export "increment") (result u32)
    (canon lift (core func $i "increment")))
  (func (export "trap") (canon lift (core func $i "trap"))))
