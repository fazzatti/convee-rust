//! Attribute macros for typed Convee definitions. Use the re-exports in
//! `convee::prelude`. The package README contains a complete consumer example.
use proc_macro::TokenStream;
use proc_macro2::TokenStream as Tokens;
use quote::{format_ident, quote};
use syn::{
    Error, FnArg, GenericArgument, ItemFn, PathArguments, ReturnType, Type, parse_macro_input,
    parse_quote,
};

mod pipes;
mod plugins;

#[cfg(test)]
mod unit_tests;

/// Declare a single hook on a free function, or group annotated methods
/// on a Clone + Send + Sync configuration using an inherent impl.
#[proc_macro_attribute]
pub fn plugin(attr: TokenStream, item: TokenStream) -> TokenStream {
    plugins::expand(attr.into(), parse_macro_input!(item as syn::Item))
        .unwrap_or_else(Error::into_compile_error)
        .into()
}

/// Declare a typed sync or async step. An optional final `&Context<S>`
/// parameter is injected by the framework, preserving trait bounds on S.
#[proc_macro_attribute]
pub fn step(attr: TokenStream, item: TokenStream) -> TokenStream {
    expand_step(attr.into(), parse_macro_input!(item as ItemFn))
        .unwrap_or_else(Error::into_compile_error)
        .into()
}

/// Declare a named chain with typed direct-child selectors.
/// Use `pipe(first).then(next)` inside the declaration.
#[proc_macro_attribute]
pub fn pipe(attr: TokenStream, item: TokenStream) -> TokenStream {
    pipes::expand(attr.into(), parse_macro_input!(item as ItemFn))
        .unwrap_or_else(Error::into_compile_error)
        .into()
}

fn params(ty: &Type, name: &str) -> Option<Vec<Type>> {
    let Type::Path(p) = ty else { return None };
    let last = p.path.segments.last()?;
    if last.ident != name {
        return None;
    }
    let PathArguments::AngleBracketed(args) = &last.arguments else {
        return Some(Vec::new());
    };
    Some(
        args.args
            .iter()
            .filter_map(|x| {
                if let GenericArgument::Type(t) = x {
                    Some(t.clone())
                } else {
                    None
                }
            })
            .collect(),
    )
}

fn result(ret: &ReturnType) -> (Type, Type, bool) {
    let ty = match ret {
        ReturnType::Default => parse_quote!(()),
        ReturnType::Type(_, ty) => *ty.clone(),
    };
    if let Some(args) = params(&ty, "Result").or_else(|| params(&ty, "Recovery"))
        && let [value, error] = args.as_slice()
    {
        return (value.clone(), error.clone(), true);
    }
    (ty, parse_quote!(::std::convert::Infallible), false)
}

fn payload(ty: &Type) -> Type {
    match ty {
        Type::Reference(r) if matches!(&*r.elem,Type::Path(p) if p.path.is_ident("str")) => {
            parse_quote!(String)
        }
        Type::Reference(r) => match &*r.elem {
            Type::Slice(s) => {
                let t = &s.elem;
                parse_quote!(Vec<#t>)
            }
            _ => *r.elem.clone(),
        },
        _ => ty.clone(),
    }
}

fn inject_context(ty: &Type) -> syn::Result<Tokens> {
    match ty {
        Type::Reference(r) if r.mutability.is_some() => Err(Error::new_spanned(
            ty,
            "take &Context<S> and use application state for controlled mutation",
        )),
        Type::Reference(_) => Ok(quote!(&__ctx)),
        _ => Ok(quote!(__ctx.clone())),
    }
}

fn expand_step(attr: Tokens, mut item: ItemFn) -> syn::Result<Tokens> {
    let name = item.sig.ident.clone();
    let ident = format_ident!("__ConveeStep_{}", name);
    let original = format_ident!("__convee_body_{}", name);
    let vis = item.vis.clone();
    let attrs = &item.attrs;
    let mut id = quote!(stringify!(#name));
    if !attr.is_empty() {
        let expr: syn::MetaNameValue = syn::parse2(attr)?;
        if !expr.path.is_ident("id") {
            return Err(Error::new_spanned(expr.path, "expected id"));
        }
        let v = expr.value;
        id = quote!(#v);
    }
    let mut inputs = vec![];
    let mut vars = vec![];
    let mut args = vec![];
    let mut state = None;
    for arg in &item.sig.inputs {
        let FnArg::Typed(pat) = arg else {
            return Err(Error::new_spanned(arg, "expected a free function"));
        };
        let ty = &*pat.ty;
        let x = payload(ty);
        if let Some(ctx) = params(&x, "Context") {
            if state.is_some() {
                return Err(Error::new_spanned(arg, "only one context can be injected"));
            }
            state = Some(ctx.into_iter().next().unwrap_or_else(|| parse_quote!(())));
            args.push(inject_context(ty)?);
        } else {
            let slot = format_ident!("__arg{}", vars.len());
            inputs.push(x);
            match ty {
                Type::Reference(r) if r.mutability.is_some() => {
                    args.push(quote!(&mut #slot));
                    vars.push(quote!(mut #slot));
                }
                Type::Reference(_) => {
                    args.push(quote!(&#slot));
                    vars.push(quote!(#slot));
                }
                _ => {
                    args.push(quote!(#slot));
                    vars.push(quote!(#slot));
                }
            }
        }
    }
    let input_ty = if inputs.len() == 1 {
        let t = &inputs[0];
        quote!(#t)
    } else {
        quote!((#(#inputs),*))
    };
    let (output, error, fallible) = result(&item.sig.output);
    let (mode, wait) = if item.sig.asyncness.is_some() {
        (quote!(::convee::Async), quote!(.await))
    } else {
        (quote!(::convee::Immediate), quote!())
    };
    let invoke = quote!(#original(#(#args),*) #wait);
    let invoke = if fallible {
        invoke
    } else {
        quote!(Ok(#invoke))
    };
    let mut generics = item.sig.generics.clone();
    let state = match state {
        Some(s) => s,
        None => {
            generics.params.push(parse_quote!(__State));
            parse_quote!(__State)
        }
    };
    generics
        .make_where_clause()
        .predicates
        .push(parse_quote!(#state: ::convee::State));
    let (impl_g, _, pred) = generics.split_for_impl();
    item.sig.ident = original;
    item.vis = syn::Visibility::Inherited;
    Ok(quote! {
        #item
        #[doc(hidden)]
        #[allow(non_camel_case_types)]
        #[derive(Clone,Copy)]
        #vis struct #ident;
        impl ::convee::Unit for #ident {
            type Input=#input_ty;
            type Output=#output;
            type BodyError=#error;
            type Gates=::std::convert::Infallible;
            type Error=#error;
            type Mode=#mode;
            fn id(&self)->::std::sync::Arc<str> { (#id).into() }
        }
        impl ::convee::step::Base for #ident {}
        impl #impl_g ::convee::Process<#state> for #ident #pred {
            #[allow(unused_parens)]
            fn plan(&self)->::convee::Plan<Self::Input, Self::Output, Self::Error,#state> {
                ::convee::Plan::domain(#id, |(#(#vars),*):Self::Input, __ctx| async move { #invoke })
            }
        }
        #[doc(hidden)]
        #[allow(non_camel_case_types)]
        #vis type #name = #ident;
        #(#attrs)*
        #[allow(non_upper_case_globals)]
        #vis const #name: ::convee::Step<#ident> = {
            static CALL: ::std::sync::OnceLock<::std::sync::Arc<::convee::step::Callable<#ident>>> =
                ::std::sync::OnceLock::new();
            ::convee::Step::shared(#ident, || &CALL)
        };
    })
}
