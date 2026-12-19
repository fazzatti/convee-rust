use super::*;

#[test]
fn rejects_ambiguous_pipe_declarations() {
    assert!(
        pipes::expand(
            quote!(dynamic),
            parse_quote!(
                fn x() {
                    pipe(a)
                }
            )
        )
        .is_err()
    );
    for f in [
        parse_quote!(
            fn x() {
                pipe(a, b)
            }
        ),
        parse_quote!(
            fn x() {
                pipe(a).then(b, c)
            }
        ),
        parse_quote!(
            fn x() {
                pipe(a).map(b)
            }
        ),
        parse_quote!(
            fn x(a: i32) {
                pipe(a)
            }
        ),
        parse_quote!(
            fn x() {}
        ),
        parse_quote!(
            fn x() {
                pipe(step(|i| i))
            }
        ),
    ] {
        assert!(pipes::expand(quote!(), f).is_err());
    }
    assert!(
        pipes::expand(
            quote!(),
            parse_quote!(
                fn x() {
                    pipe(a).then(a)
                }
            )
        )
        .is_ok()
    );
}

#[test]
fn ordered_names_and_builder_expressions_generate_the_same_pipeline() {
    let expand = |body: &str| {
        let item = syn::parse_str(&format!("fn flow() {{ {body} }}")).unwrap();
        pipes::expand(quote!(), item).unwrap().to_string()
    };
    for (names, builder) in [
        ("one;", "pipe(one)"),
        ("one", "pipe(one);"),
        ("a; b", "pipe(a).then(b)"),
        (
            "text::trim; text::trim; count;",
            "pipe(text::trim).then(text::trim).then(count)",
        ),
    ] {
        assert_eq!(expand(names), expand(builder));
    }
}

#[test]
fn named_lists_reject_statements_that_would_change_or_hide_execution() {
    for body in [
        "a; let x = b; c;",
        "a; b();",
        "a; pipe(b).then(c)",
        "pipe(a); b;",
        "a; #[cfg(any())] b;",
        "a; <T as Stages>::b;",
        "a; make_stage!();",
        "a; |x| x",
        "a; return b;",
    ] {
        let item = syn::parse_str(&format!("fn flow() {{ {body} }}")).unwrap();
        let error = pipes::expand(quote!(), item).unwrap_err();
        assert_eq!(error.to_string(), "use a named step or a named pipeline");
    }
}

#[test]
fn rejects_invalid_steps() {
    assert!(
        expand_step(
            quote!(name = "x"),
            parse_quote!(
                fn f() {}
            )
        )
        .is_err()
    );
    assert!(
        expand_step(
            quote!(),
            parse_quote!(
                fn f(&self) {}
            )
        )
        .is_err()
    );
}

#[test]
fn diagnostics_for_missing_and_duplicate_hooks() {
    assert!(
        plugins::expand(
            quote!(output),
            parse_quote!(
                fn pair(x: (u8, u8)) -> (u8, u8) {
                    x
                }
            )
        )
        .is_ok()
    );
    for item in [
        parse_quote!(
            struct Invalid;
        ),
        parse_quote!(impl Example {const LIMIT:u8=10;}),
        parse_quote!(impl Example {
            #[input] fn apply(&self,x:u8)->u8{x}
            #[input] fn again(&self,x:u8)->u8{x}
        }),
    ] {
        assert!(plugins::expand(quote!(), item).is_err());
    }
    assert!(
        plugins::expand(
            quote!(error),
            parse_quote!(
                async fn send(e: String) -> Result<u8, u16> {
                    unimplemented!()
                }
            )
        )
        .is_ok()
    );
    assert!(
        plugins::expand(
            quote!(output),
            parse_quote!(
                fn out(x: u8, c: &Context) -> u8 {
                    x
                }
            )
        )
        .is_ok()
    );
    assert!(
        plugins::expand(
            quote!(finally),
            parse_quote!(
                fn release(c: &Context) {}
            )
        )
        .is_ok()
    );
    assert!(
        plugins::expand(
            quote!(error),
            parse_quote!(
                fn recover(e: u8, c: &Context) -> u8 {
                    0
                }
            )
        )
        .is_ok()
    );
    for kind in [quote!(bad), quote!(input), quote!(error)] {
        assert!(
            plugins::expand(
                kind,
                parse_quote!(
                    fn f() {}
                )
            )
            .is_err()
        );
    }
}

#[test]
fn accepts_plain_context_and_lifetime_arguments() {
    assert!(
        expand_step(
            quote!(),
            parse_quote!(
                fn plain(ctx: &Context) {}
            )
        )
        .is_ok()
    );
    let t: Type = parse_quote!(Result<&'static str, &'static str>);
    assert_eq!(params(&t, "Result").unwrap().len(), 2);
    let s: Type = parse_quote!(Holder<'a, u32>);
    assert_eq!(params(&s, "Holder").unwrap().len(), 1);
}

#[test]
fn malformed_meta_and_inner_chains_are_rejected() {
    assert!(
        expand_step(
            quote!(id),
            parse_quote!(
                fn f() {}
            )
        )
        .is_err()
    );
    assert!(
        plugins::expand(
            quote!(),
            parse_quote!(
                fn bad() {}
            )
        )
        .is_err()
    );
    assert!(
        pipes::expand(
            quote!(),
            parse_quote!(
                fn bad() {
                    other(a).then(b)
                }
            )
        )
        .is_err()
    );
    assert!(!result(&parse_quote!(->Result<u8>)).2);
    let mut p: syn::Path = parse_quote!(T);
    p.segments.clear();
    assert!(
        params(
            &Type::Path(syn::TypePath {
                qself: None,
                path: p
            }),
            "T"
        )
        .is_none()
    );
}

#[test]
fn attribute_expansion_preserves_input_and_hook_contracts() {
    assert!(
        expand_step(
            quote!(id = "args"),
            parse_quote!(
                async fn example(v: &[u8], s: String) -> Result<u32, ()> {
                    unimplemented!()
                }
            )
        )
        .is_ok()
    );
    assert!(
        plugins::expand(
            quote!(),
            parse_quote!(impl Rules {
                fn helper(&self){}
                #[input] fn add(&self,v:&mut u8){}
                #[error] fn recover(&self,e:u8,v:&u8)->Recovery<u8,u16>{Err(2)}
                #[output] fn check(&self,v:&u8){}
                #[finally] fn finish(&self,c:&Context<State>){}
            })
        )
        .is_ok()
    );
}

#[test]
fn borrowed_fallible_hook_and_single_argument_are_typed() {
    assert!(
        expand_step(
            quote!(),
            parse_quote!(
                fn sum(s: &str) -> usize {
                    s.len()
                }
            )
        )
        .is_ok()
    );
    assert!(
        plugins::expand(
            quote!(input),
            parse_quote!(
                fn reject(v: u8) -> Result<u8, ()> {
                    Ok(v)
                }
            )
        )
        .is_ok()
    );
}

#[test]
fn recognized_fallible_cleanup_and_inspection() {
    for item in [
        parse_quote!(
            fn check(n: &u32) -> Result<(), E> {
                unimplemented!()
            }
        ),
        parse_quote!(
            fn check(n: u32) -> Result<u32, E> {
                unimplemented!()
            }
        ),
    ] {
        assert!(plugins::expand(quote!(output), item).is_ok());
    }
    assert!(
        plugins::expand(
            quote!(finally),
            parse_quote!(
                fn close() -> Result<(), E> {
                    unimplemented!()
                }
            )
        )
        .is_ok()
    );
}

#[test]
fn context_injection_requires_read_only_access_and_one_parameter() {
    for item in [
        parse_quote!(
            fn first(ctx: &mut Context) {}
        ),
        parse_quote!(
            fn second(a: &Context, b: &Context) {}
        ),
    ] {
        assert!(expand_step(quote!(), item).is_err());
    }
    assert!(
        expand_step(
            quote!(),
            parse_quote!(
                fn mutate(v: &mut [u8], c: Context) {
                    v.reverse()
                }
            )
        )
        .is_ok()
    );
    assert!(
        plugins::expand(
            quote!(input),
            parse_quote!(
                fn adjust(v: &mut u8, c: &mut Context) {}
            )
        )
        .is_err()
    );
    assert!(
        plugins::expand(
            quote!(input),
            parse_quote!(
                fn adjust<'a>(v: &'a u8) {}
            )
        )
        .is_err()
    );
    assert!(
        plugins::expand(
            quote!(input),
            parse_quote!(
                fn adjust<S: Read>(v: u8, c: &Context<S>) -> u8 {
                    v
                }
            )
        )
        .is_ok()
    );
    assert!(
        plugins::expand(
            quote!(output),
            parse_quote!(
                fn adjust<S>(v: u8, c: Context<S>) -> u8
                where
                    S: Read,
                {
                    v
                }
            )
        )
        .is_ok()
    );
}

#[test]
fn named_pipes_cannot_silently_discard_signature_qualifiers() {
    for declaration in [
        parse_quote!(
            async fn p() {
                pipe(a)
            }
        ),
        parse_quote!(
            const fn p() {
                pipe(a)
            }
        ),
        parse_quote!(
            unsafe fn p() {
                pipe(a)
            }
        ),
        parse_quote!(
            extern "C" fn p() {
                pipe(a)
            }
        ),
        parse_quote!(
            fn p<T>() {
                pipe(a)
            }
        ),
        parse_quote!(
            fn p()
            where
                u8: Send,
            {
                pipe(a)
            }
        ),
        parse_quote!(
            fn p() -> u32 {
                pipe(a)
            }
        ),
    ] {
        let error = pipes::expand(quote!(), declaration).unwrap_err();
        assert!(error.to_string().contains("inferred pipeline types"));
    }
}

#[test]
fn invalid_plugin_attributes_receivers_and_arity_are_diagnosed_at_the_source() {
    for item in [
        parse_quote!(impl Trait for Example{#[input] fn f(&self,v:&u8){}}),
        parse_quote!(
            impl<T> Example<T> {
                #[input]
                fn f(&self, v: &u8) {}
            }
        ),
        parse_quote!(impl Example where Self:Send {#[input] fn f(&self,v:&u8){}}),
        parse_quote!(impl Example{#[input(key)] fn f(&self,v:&u8){}}),
        parse_quote!(impl Example{#[input] #[output] fn f(&self,v:&u8){}}),
        parse_quote!(impl Example{#[input] fn f(v:&u8){}}),
        parse_quote!(impl Example{#[input] fn f(self,v:&u8){}}),
        parse_quote!(impl Example{#[input] fn f(&mut self,v:&u8){}}),
        parse_quote!(impl Example{#[input] fn f(self:&Self,v:&u8){}}),
        parse_quote!(impl Example{#[finally] fn f(&self,v:u8){}}),
        parse_quote!(impl Example{#[input] fn f(&self,x:&u8,y:&u8){}}),
        parse_quote!(impl Example{#[error] fn f(&self,e:u8,x:u8,y:u8)->u8{0}}),
        parse_quote!(impl Example{#[output] fn f(&self,v:&u8,a:&Context,b:&Context){}}),
    ] {
        assert!(plugins::expand(quote!(), item).is_err());
    }
    assert!(plugins::expand(quote!(output), parse_quote!(impl Example{})).is_err());
}

#[test]
fn payloads_distinguish_explicit_static_and_transient_borrows() {
    let step = expand_step(
        quote!(),
        parse_quote!(
            fn inspect(tag: &'static str, dynamic: &str) -> usize {
                tag.len() + dynamic.len()
            }
        ),
    )
    .unwrap();
    assert!(step.to_string().contains("'static str"));
    let val: Type = parse_quote!(&'a [u8]);
    assert!(borrowed(&val).is_some());
    let hook = plugins::expand(
        quote!(output),
        parse_quote!(
            /// Keep the incoming value available after observation.
            fn inspect(tag: String) {}
        ),
    )
    .unwrap();
    assert!(hook.to_string().contains("Clone :: clone"));
    assert!(
        plugins::expand(
            quote!(error),
            parse_quote!(
                fn recover(error: &'static str, text: &str) -> usize {
                    text.len()
                }
            ),
        )
        .is_ok()
    );
    for bad in [
        parse_quote!(
            fn repair(e: u8, data: &mut u32) -> u8 {
                1
            }
        ),
        parse_quote!(
            fn repair(e: u8, data: String) -> u8 {
                1
            }
        ),
    ] {
        let err = plugins::expand(quote!(error), bad).unwrap_err();
        assert!(err.to_string().contains("borrow the effective input"));
    }
}

#[test]
fn hook_state_parameters_are_local_even_inside_qualified_types() {
    let expanded = plugins::expand(
        quote!(),
        parse_quote!(impl Example {
            #[input]
            fn enter<C: Read>(&self, n: u8, c: Context<C>) -> u8 where
                <C as Read>::Value: Copy,
                ::application::C: Ready
            { n }
            #[output]
            fn finish<T>(&self, n: u8, c: &Context<T>) -> u8 where T: Write { n }
        }),
    )
    .unwrap()
    .to_string();
    assert!(expanded.contains("__ConveeState : Read"));
    assert!(expanded.contains("__ConveeState : Write"));
    assert!(expanded.contains("< __ConveeState as Read > :: Value"));
    assert!(expanded.contains(":: application :: C"));
}

#[test]
fn forwarding_requires_borrows_and_preserves_explicit_unit_results() {
    for (attr, sig) in [
        ("pass", "fn f(i: u8) {}"),
        ("pass", "fn f() {}"),
        ("pass", "fn f(i: &u8, n: u8) {}"),
        ("pass", "fn f(i: &u8) -> usize { 0 }"),
        ("pass", "fn f(i: &u8) -> (u8,) { (0,) }"),
        ("id =", "fn f(i: &mut u8) {}"),
        ("pass", "fn f(i: &u8) -> Result<u8, u8> { Ok(0) }"),
        ("pass, pass", "fn f(i: &u8) {}"),
        ("id = 1, id = 2", "fn f(i: &u8) {}"),
        ("tag", "fn f(i: &u8) {}"),
        ("pass = 1", "fn f(i: &u8) {}"),
    ] {
        assert!(expand_step(attr.parse().unwrap(), syn::parse_str(sig).unwrap()).is_err());
    }
    for (attr, sig, output) in [
        ("", "fn f(i: &mut u8) {}", "u8"),
        ("", "fn f(i: &mut u8) -> () {}", "()"),
        ("", "fn f(i: &mut u8) -> u32 { 0 }", "u32"),
        ("", "fn f(i: &u8) -> Result<u8, u16> { Ok(0) }", "u8"),
        ("pass", "fn f(i: &u8) -> Result<(), u16> { Ok(()) }", "u8"),
        ("pass, id = \"set\"", "fn f(i: &mut u8) {}", "u8"),
        ("pass", "fn f(i: &u8, x: &mut u32) {}", "(u8 , u32)"),
        ("", "fn f(x: u8, y: &mut u8) {}", "()"),
        ("", "fn f(i: u8, _: &Context) -> u8 { i }", "u8"),
    ] {
        let generated = expand_step(attr.parse().unwrap(), syn::parse_str(sig).unwrap()).unwrap();
        assert!(
            generated
                .to_string()
                .contains(&format!("type Output = {output} ;"))
        );
    }
}

#[test]
fn borrowed_gates_can_forward_or_replace_success_values() {
    let mutable = plugins::expand(
        quote!(error),
        parse_quote!(
            fn recover(e: &mut String, i: &u16) -> u16 {
                *i
            }
        ),
    )
    .unwrap();
    assert!(mutable.to_string().contains("& mut __v"));
    for (sig, method) in [
        ("fn f(n: &u8) {}", "add_input_inline"),
        (
            "fn f(n: &mut u8) -> Result<(), u8> { Ok(()) }",
            "try_input_inline",
        ),
        ("fn f(n: &u8) -> u8 { *n }", "add_input_inline"),
        (
            "fn f(n: &u8) -> Result<u8, u8> { Ok(*n) }",
            "try_input_inline",
        ),
        ("fn f(n: &u8, c: &Context) {}", "add_input_payload"),
        ("async fn f(n: &u8) {}", "add_input_payload"),
        (
            "async fn f(n: &u8) -> Result<(), u8> { Ok(()) }",
            "try_input_payload",
        ),
        (
            "fn f(n: u8, c: &Context) -> Result<u8, u8> { Ok(n) }",
            "try_input_payload",
        ),
        ("fn f(n: u8) -> u8 { n }", "add_input_inline"),
        ("fn f(n: u8) {}", "add_input_inline"),
    ] {
        let generated = plugins::expand(quote!(input), syn::parse_str(sig).unwrap()).unwrap();
        assert!(generated.to_string().contains(method));
    }
}

#[test]
fn only_error_handlers_with_no_input_or_context_can_release_the_input() {
    for (sig, pure) in [
        ("fn fallback(e: u8) -> u8 { e }", true),
        ("fn fallback(e: &u8) -> u8 { *e }", true),
        ("fn fallback(e: u8, v: &u8) -> u8 { *v }", false),
        ("fn fallback(e: u8, ctx: &Context) -> u8 { e }", false),
    ] {
        let hook = plugins::expand(quote!(error), syn::parse_str(sig).unwrap()).unwrap();
        assert_eq!(hook.to_string().contains("recover_error"), pure);
    }
}
