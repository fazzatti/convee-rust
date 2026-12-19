use super::*;

fn scores(source: &str) -> Vec<usize> {
    analyze(source)
        .unwrap()
        .functions
        .iter()
        .map(|f| f.complexity)
        .collect()
}

#[test]
fn loops_early_returns_short_circuit_expressions_and_guards() {
    let source = r#"
        fn dispatch() {
            let Some(slot) = next() else { return };
            for job in slot {
                if valid && (free || shared) { prepare()?; }
            }
            while waiting { loop { break; } }
            match status { Ok(v) if v > 1 => (), Ok(_) => (), Err(_) => () }
        }
    "#;
    assert_eq!(scores(source), [12]);
}

#[test]
fn nested_items_have_their_own_decisions_and_coordinates() {
    let src = "/// Documentation\nfn outer() {\n    fn inner() { check()?; }\n    let _ = || if ready { 1 } else { 0 };\n}";
    let data = analyze(src).unwrap();
    assert_eq!(scores(src), [1, 2, 2]);
    let f = &data.functions[0];
    assert_eq!((f.line, f.column, f.end), (2, 1, 5));
    let closure = &data.functions[2];
    assert_eq!(closure.name, "<closure>");
    assert_eq!((closure.line, closure.column, closure.end), (4, 13, 4));
}

#[test]
fn count_trait_defaults_impls_macros_and_async_await_without_text_matches() {
    let src = r#"
        thread_local! { static LOCAL: T = new(|| 1); }
        trait P {
            fn signature();
            fn identity() { let _ = "if || while && match ?"; }
        }
        impl P for T {
            fn signature() {
                let _ = matches!(value, Some(v) if v && ready);
                let _ = vec![if cond { 1 } else { 2 }; 3];
                let _ = format!("{}", if ready { 1 } else { 0 });
                // if match loop
                let _ = quote! { if generated { output() } };
            }
        }
        async fn finish() { async move { work().await? }.await }
    "#;
    assert_eq!(scores(src), [1, 1, 6, 2]);
    assert!(analyze("fn broken(").is_err());
}

#[test]
fn tracks_facade_names_aliases_qualified_paths_and_reexports() {
    let src = r#"
        pub use crate::{step::Unit, Step as Wrapped, context::{A, B}, pipe};
        use crate::runtime;
        fn f() { crate::core::guard(); }
    "#;
    let data = analyze(src).unwrap();
    let expected = ["step", "Step", "context", "pipe", "runtime", "core"];
    assert_eq!(data.imports, expected.map(String::from).into());
}

#[test]
#[should_panic(expected = "review macro")]
fn new_macro_syntax_needs_a_deliberate_decision() {
    scores("fn missed() { custom!(if test() { 42 }); }");
}
