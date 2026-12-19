//! Attribute macros for typed Convee definitions. Use the re-exports in
//! `convee::prelude`. The package README contains a complete consumer example.
#![deny(missing_docs)]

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
/// on a `Clone + Send + Sync` configuration using an inherent impl.
///
/// Input and output hooks can borrow, edit or replace the effective value.
/// Recovery receives the body error and optionally a shared input reference.
/// A returned `Err` changes the visible error type. Finalizers return `()`
/// or `Result<(), E>` and run even when a previous finalizer failed.
/// Duplicate phases, unknown hooks and incompatible types fail compilation.
#[proc_macro_attribute]
pub fn plugin(attr: TokenStream, item: TokenStream) -> TokenStream {
    plugins::expand(attr.into(), parse_macro_input!(item as syn::Item))
        .unwrap_or_else(Error::into_compile_error)
        .into()
}

/// Declare a callable, synchronous or asynchronous step.
///
/// The macro turns the ordinary arguments into one owned input and injects
/// one optional `Context<S>` or `&Context<S>`, preserving trait bounds on S.
/// A return type of `Result<O, E>` exposes a typed domain error. Other
/// return types are successful values. Use `id = "name"` for a stable ID.
/// Multiple contexts or mutable context references fail compilation.
#[proc_macro_attribute]
pub fn step(attr: TokenStream, item: TokenStream) -> TokenStream {
    expand_step(attr.into(), parse_macro_input!(item as ItemFn))
        .unwrap_or_else(Error::into_compile_error)
        .into()
}

/// Declare a named chain with typed direct-child selectors.
///
/// List one or more named steps or pipelines in execution order inside a
/// parameterless function, as in `#[pipe] fn analyze() { normalize; count; }`.
/// The final semicolon is optional. A single `pipe(first).then(next)`
/// expression also works as the entire body.
///
/// The callable takes the first child's input and returns the last child's
/// output. Each child adds a typed error alternative. Empty bodies, mixed
/// forms, incompatible connections and invalid edits fail at compile time.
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

// An explicit 'static reference is already a valid owned payload. Other
// references borrow a value that the plan owns for the entire callback.
fn borrowed(ty: &Type) -> Option<&syn::TypeReference> {
    match ty {
        Type::Reference(r) if r.lifetime.as_ref().is_none_or(|l| l.ident != "static") => Some(r),
        _ => None,
    }
}

fn payload(ty: &Type) -> Type {
    let Some(r) = borrowed(ty) else {
        return ty.clone();
    };
    match &*r.elem {
        Type::Path(p) if p.path.is_ident("str") => parse_quote!(::std::string::String),
        Type::Slice(s) => {
            let t = &s.elem;
            parse_quote!(::std::vec::Vec<#t>)
        }
        _ => *r.elem.clone(),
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

struct StepInputs {
    input_ty: Tokens,
    vars: Vec<Tokens>,
    args: Vec<Tokens>,
    state: Option<Type>,
}

fn step_inputs(sig: &syn::Signature) -> syn::Result<StepInputs> {
    let mut inputs = vec![];
    let mut vars = vec![];
    let mut args = vec![];
    let mut state = None;
    for arg in &sig.inputs {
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
            match borrowed(ty) {
                Some(r) if r.mutability.is_some() => {
                    args.push(quote!(&mut #slot));
                    vars.push(quote!(mut #slot));
                }
                Some(_) => {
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
    Ok(StepInputs {
        input_ty,
        vars,
        args,
        state,
    })
}

// Each expansion owns a single lazy name. Only a compile-time identifier is
// shared across calls. Plans, callback state and contexts remain per invocation.
fn cached_id(name: &Tokens) -> Tokens {
    quote!({
        static __CONVEE_ID: ::std::sync::OnceLock<::std::sync::Arc<str>> =
            ::std::sync::OnceLock::new();
        __CONVEE_ID.get_or_init(|| (#name).into()).clone()
    })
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
        id = quote!(const { #v });
    }
    let StepInputs {
        input_ty,
        vars,
        args,
        state,
    } = step_inputs(&item.sig)?;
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
    let id = cached_id(&id);
    let plan = if state.is_some() {
        quote!(::convee::Plan::domain(::convee::Unit::id(self), |(#(#vars),*):Self::Input, __ctx| async move { #invoke }))
    } else {
        quote!(::convee::Plan::function(::convee::Unit::id(self), |(#(#vars),*):Self::Input| async move { #invoke }))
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
            fn id(&self)->::std::sync::Arc<str> #id
        }
        impl ::convee::step::Base for #ident {}
        impl #impl_g ::convee::Process<#state> for #ident #pred {
            #[allow(unused_parens)]
            fn plan(&self)->::convee::Plan<Self::Input, Self::Output, Self::Error,#state> {
                #plan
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
