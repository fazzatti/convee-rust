use super::*;
use syn::visit_mut::{self, VisitMut};
use syn::{ImplItem, Item, Signature};

// Method type parameters are local to each hook. Give the state parameter
// one name in the generated Install impl so all capability bounds apply to
// the same context. Leave the original user methods untouched.
struct StateName(syn::Ident);

impl VisitMut for StateName {
    fn visit_type_path_mut(&mut self, ty: &mut syn::TypePath) {
        if ty.qself.is_none()
            && ty.path.leading_colon.is_none()
            && ty.path.segments[0].ident == self.0
        {
            ty.path.segments[0].ident = format_ident!("__ConveeState");
        }
        visit_mut::visit_type_path_mut(self, ty);
    }
}

fn normalize_state(sig: &mut Signature) {
    if sig.generics.params.len() == 1
        && let syn::GenericParam::Type(t) = &mut sig.generics.params[0]
    {
        let mut rename = StateName(t.ident.clone());
        t.ident = format_ident!("__ConveeState");
        rename.visit_signature_mut(sig);
    }
}

struct Hooks {
    def: Tokens,
    ty: Type,
    id: Tokens,
    methods: Vec<(String, Signature, Tokens)>,
}

fn parse(attr: Tokens, item: Item) -> syn::Result<Hooks> {
    match item {
        Item::Fn(mut f) => {
            let hook = syn::parse2::<syn::Ident>(attr)?;
            let name = f.sig.ident.clone();
            let vis = f.vis.clone();
            let marker = format_ident!("__Plugin_{}", name);
            let body = format_ident!("__plugin_body_{}", name);
            f.sig.ident = body.clone();
            f.vis = syn::Visibility::Inherited;
            let docs = f.attrs.iter().filter(|a| a.path().is_ident("doc"));
            let def = quote! {
                #f
                #[derive(Clone,Copy)]
                #[doc(hidden)]
                #[allow(non_camel_case_types)]
                #vis struct #marker;
                #[allow(non_upper_case_globals)]
                #(#docs)*
                #[doc=concat!("Reusable ",stringify!(#hook)," hook.")]
                #vis const #name:#marker=#marker;
            };
            Ok(Hooks {
                def,
                ty: parse_quote!(#marker),
                id: quote!(stringify!(#name)),
                methods: vec![(hook.to_string(), f.sig, quote!(#body))],
            })
        }
        Item::Impl(mut block) => {
            if !attr.is_empty()
                || block.trait_.is_some()
                || !block.generics.params.is_empty()
                || block.generics.where_clause.is_some()
            {
                return Err(Error::new_spanned(
                    &block.self_ty,
                    "use #[plugin] on a concrete inherent impl",
                ));
            }
            let ty = (*block.self_ty).clone();
            let mut methods = vec![];
            for item in &mut block.items {
                let ImplItem::Fn(m) = item else { continue };
                let mut phases = m.attrs.iter().enumerate().filter(|(_, a)| {
                    ["input", "output", "error", "finally"]
                        .iter()
                        .any(|s| a.path().is_ident(s))
                });
                if let Some((ix, phase)) = phases.next() {
                    phase.meta.require_path_only()?;
                    if phases.next().is_some() {
                        return Err(Error::new_spanned(
                            &m.sig,
                            "mark each method with one lifecycle phase",
                        ));
                    }
                    let receiver = m.sig.receiver().ok_or_else(|| {
                        Error::new_spanned(&m.sig, "plugin methods require &self")
                    })?;
                    if receiver.reference.is_none() || receiver.mutability.is_some() {
                        return Err(Error::new_spanned(receiver, "plugin methods require &self"));
                    }
                    let a = m.attrs.remove(ix);
                    let name = &m.sig.ident;
                    methods.push((
                        a.path().get_ident().unwrap().to_string(),
                        m.sig.clone(),
                        quote!(__config.#name),
                    ));
                }
            }
            Ok(Hooks {
                def: quote!(#block),
                id: quote!(stringify!(#ty)),
                ty,
                methods,
            })
        }
        other => Err(Error::new_spanned(other, "expected a function or impl")),
    }
}

pub(crate) fn expand(attr: Tokens, item: Item) -> syn::Result<Tokens> {
    let Hooks {
        def,
        ty,
        id,
        methods,
    } = parse(attr, item)?;
    if methods.is_empty() {
        return Err(Error::new_spanned(
            ty,
            "declare at least one lifecycle hook",
        ));
    }
    let mut constraints = vec![];
    let mut input_type = None;
    let mut output_type = None;
    let mut async_hook = false;
    let mut phases = vec![];
    let mut callbacks = vec![];
    let mut error = quote!(__D::BodyError);
    let mut gates = quote!(__D::Gates);
    let mut recovery = quote!(__plan);
    let mut seen = std::collections::HashSet::new();
    let mut state = None;
    let mut extra_params = std::collections::BTreeMap::new();
    let mut requirements = Vec::new();
    for (kind, mut sig, method) in methods {
        normalize_state(&mut sig);
        if !seen.insert(kind.clone()) {
            return Err(Error::new_spanned(sig, "duplicate hook"));
        }
        for parameter in &sig.generics.params {
            let syn::GenericParam::Type(t) = parameter else {
                return Err(Error::new_spanned(
                    parameter,
                    "expected a state type parameter",
                ));
            };
            let name = &t.ident;
            let bounds = &t.bounds;
            extra_params.insert(name.to_string(), quote!(#name));
            if !bounds.is_empty() {
                requirements.push(quote!(#name: #bounds));
            }
        }
        if let Some(clause) = &sig.generics.where_clause {
            requirements.extend(clause.predicates.iter().map(|p| quote!(#p)));
        }
        let (output, next, fallible) = result(&sig.output);
        let unit = matches!(&output,Type::Tuple(t) if t.elems.is_empty());
        let mut injected = false;
        let mut args = vec![];
        let mut values = vec![];
        for arg in &sig.inputs {
            if let FnArg::Typed(p) = arg {
                let t = payload(&p.ty);
                if let Some(ctx) = params(&t, "Context") {
                    if injected {
                        return Err(Error::new_spanned(
                            p,
                            "only one context can be injected per hook",
                        ));
                    }
                    injected = true;
                    state = Some(ctx.into_iter().next().unwrap_or_else(|| parse_quote!(())));
                    args.push(inject_context(&p.ty)?);
                } else {
                    let x = if values.is_empty() {
                        quote!(__v)
                    } else {
                        quote!(__i)
                    };
                    let borrow = borrowed(&p.ty);
                    if kind == "error"
                        && !values.is_empty()
                        && borrow.is_none_or(|r| r.mutability.is_some())
                    {
                        return Err(Error::new_spanned(
                            p,
                            "borrow the effective input as &T in an error hook",
                        ));
                    }
                    args.push(match borrow {
                        Some(r) if r.mutability.is_some() => quote!(&mut #x),
                        Some(_) => quote!(&#x),
                        None if unit && matches!(kind.as_str(), "input" | "output") => {
                            quote!(::std::clone::Clone::clone(&#x))
                        }
                        None => x,
                    });
                    values.push(t);
                }
            }
        }
        let max_values = match kind.as_str() {
            "finally" => 0,
            "error" => 2,
            _ => 1,
        };
        if values.len() > max_values {
            return Err(Error::new_spanned(
                &sig,
                "too many value parameters for this hook",
            ));
        }
        let wait = if sig.asyncness.is_some() {
            async_hook = true;
            quote!(.await)
        } else {
            quote!()
        };
        let call = quote!(#method(#(#args),*) #wait);
        match kind.as_str() {
            "input" | "output" | "finally" => {
                let add = format_ident!("add_{}", kind);
                let arg = if kind == "finally" {
                    phases.push(quote!(::convee::Phase::Finally));
                    quote!()
                } else {
                    let t = values
                        .first()
                        .ok_or_else(|| Error::new_spanned(&sig, "expected a value"))?;
                    if kind == "input" {
                        input_type = Some(t.clone());
                        phases.push(quote!(::convee::Phase::Input));
                    } else {
                        output_type = Some(t.clone());
                        phases.push(quote!(::convee::Phase::Output));
                    }
                    quote!(mut __v,)
                };
                if kind == "finally" {
                    let out = if fallible {
                        quote!(#call.map_err(|e|__ctx.failure(e)))
                    } else {
                        quote!(Ok(#call))
                    };
                    callbacks.push(quote! {
                        let __config=self.clone();
                        __plan.#add(#id.into(),move |__ctx|async move{#out});
                    });
                } else if fallible {
                    gates = quote!(::convee::Either<#next,#gates>);
                    let attach = format_ident!("try_{}", kind);
                    let out = if unit {
                        quote!(#call.map(|()|__v))
                    } else {
                        call
                    };
                    callbacks.push(quote! {
                        let __config=self.clone();
                        let mut __plan=__plan.#attach(#id.into(),move |#arg __ctx|async move{#out});
                    });
                } else {
                    let out = if unit { quote!(#call;__v) } else { call };
                    callbacks.push(quote! {
                        let __config=self.clone();
                        __plan.#add(#id.into(),move |#arg __ctx|async move { #out });
                    });
                }
            }
            "error" => {
                let t = values
                    .first()
                    .ok_or_else(|| Error::new_spanned(&sig, "expected an error"))?;
                constraints.push(quote!(BodyError=#t));
                output_type = Some(output);
                if let Some(i) = values.get(1) {
                    input_type = Some(i.clone())
                }
                error = quote!(#next);
                phases.push(quote!(::convee::Phase::Error));
                let call = if fallible { call } else { quote!(Ok(#call)) };
                recovery = quote!({
                    let __config=self.clone();
                    __plan.recover(#id.into(),Box::new(move |(__err,__i),__ctx|Box::pin(async move {
                        ::convee::plugin::replace_async(__err,|mut __v|async move{#call}).await
                    })))
                });
            }
            _ => {
                return Err(Error::new_spanned(
                    sig,
                    "expected input, output, error or finally",
                ));
            }
        }
    }
    if async_hook {
        constraints.push(quote!(Mode = ::convee::Async))
    }
    if let Some(t) = input_type {
        constraints.push(quote!(Input=#t))
    }
    if let Some(t) = output_type {
        constraints.push(quote!(Output=#t))
    }
    let (state, extra) = match state {
        Some(s) => (quote!(#s), quote!()),
        None => (quote!(__S), quote!(,__S: ::convee::State)),
    };
    let extra_params = extra_params.into_values();
    let bound = quote!(__D: ::convee::Unit<#(#constraints),*>);
    Ok(quote! {
        #def
        impl<#bound> ::convee::plugin::Attach<__D> for #ty {
            type BodyError=#error;
            type Gates=#gates;
            type Mode=__D::Mode;
            fn info(&self)->::convee::plugin::PluginInfo{
                ::convee::plugin::PluginInfo {id:#id.into(),phases:vec![#(#phases),*]}
            }
        }
        impl<#bound #extra #(,#extra_params)*> ::convee::plugin::Install<__D,#state> for #ty
        where #state: ::convee::State, #(#requirements,)*
        {
            fn install(
                &self,
                mut __plan: ::convee::Plan<__D::Input, __D::Output, __D::BodyError, #state, __D::Gates>,
            ) -> ::convee::Plan<__D::Input, __D::Output, Self::BodyError, #state, Self::Gates> {
                #(#callbacks)*
                #recovery
            }
        }
    })
}
