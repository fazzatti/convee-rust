//! Export selected, synchronous Rust processes through a generated WIT guest trait.
//! The macro uses the process's ordinary execution path, including every hook.
//! A host can bind each export separately and keep gates between calls.

use crate::{Outcome,Domain};

/// Lift a successful execution into a WIT value, or a domain error into a
/// WIT result. Runtime failures and failed cleanup cannot be mistaken for
/// recoverable application failures.
///
/// # Panics
/// Panics if execution failed at the framework boundary. With a WASM guest
/// using panic=abort, the host observes a trap and retires that session.
pub fn result<T,E:Domain>(outcome:Outcome<T,E>)->Result<T,E>{
    outcome.map_err(|error|{
        if error.cleanup.is_empty() && let Some(crate::Cause::Domain(value))=error.cause{
            return value
        }
        panic!("Convee guest execution failed outside the declared result")
    })
}

/// Implement selected functions inside a WIT-generated `impl Guest for ...`.
///
/// Each declaration supplies its WIT signature and a synchronous step or pipe.
/// Multiple arguments become one tuple. Use `try fn` for a top-level WIT
/// result whose error matches the process's application error. An undeclared
/// failure traps. Use an explicit trait method for custom error mapping.
///
/// ```
/// use convee::{export_steps, step};
/// #[step]
/// fn count(text: &str) -> u32 { text.split_whitespace().count() as u32 }
/// struct Text;
/// impl Text {
///     export_steps! { fn words(text: String) -> u32 = count; }
/// }
/// assert_eq!(Text::words("two words".into()), 2);
/// ```
#[macro_export]
macro_rules! export_steps {
    () => {};
    (try fn $name:ident($($arg:ident: $ty:ty),* $(,)?) -> $out:ty = $step:expr; $($rest:tt)*) => {
        fn $name($($arg:$ty),*) -> $out {
            $crate::guest::result(($step).run(($($arg),*)))
        }
        $crate::export_steps! { $($rest)* }
    };
    (fn $name:ident($($arg:ident: $ty:ty),* $(,)?) -> $out:ty = $step:expr; $($rest:tt)*) => {
        fn $name($($arg:$ty),*) -> $out {
            ($step).run(($($arg),*)).expect("Convee guest execution failed")
        }
        $crate::export_steps! { $($rest)* }
    };
}
