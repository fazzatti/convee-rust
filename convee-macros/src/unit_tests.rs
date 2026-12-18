use super::*;

#[test]
fn rejects_ambiguous_pipe_declarations() {
    for f in [
        parse_quote!(fn x(){pipe(a).map(b)}),
        parse_quote!(fn x(a:i32){pipe(a)}),
        parse_quote!(fn x(){}),
        parse_quote!(fn x(){pipe(step(|i|i))}),
    ] {
        assert!(pipes::expand(quote!(),f).is_err());
    }
    assert!(pipes::expand(quote!(),parse_quote!(fn x(){pipe(a).then(a)})).is_ok());
}

#[test]
fn rejects_invalid_steps() {
    assert!(expand_step(quote!(name="x"),parse_quote!(fn f(){})).is_err());
    assert!(expand_step(quote!(),parse_quote!(fn f(&self){})).is_err());
}

#[test]
fn diagnostics_for_missing_and_duplicate_hooks() {
    for item in [
        parse_quote!(struct Invalid;),
        parse_quote!(impl Example {const LIMIT:u8=10;}),
        parse_quote!(impl Example {
            #[input] fn apply(&self,x:u8)->u8{x}
            #[input] fn again(&self,x:u8)->u8{x}
        }),
    ] {
        assert!(plugins::expand(quote!(),item).is_err());
    }
    for kind in [quote!(bad),quote!(input),quote!(error)] {
        assert!(plugins::expand(kind,parse_quote!(fn f(){})).is_err());
    }
}
