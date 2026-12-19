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

type Method = (String, Signature, Tokens);

fn hook_method(m: &mut syn::ImplItemFn) -> syn::Result<Option<Method>> {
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
        let receiver = m
            .sig
            .receiver()
            .ok_or_else(|| Error::new_spanned(&m.sig, "plugin methods require &self"))?;
        if receiver.reference.is_none() || receiver.mutability.is_some() {
            return Err(Error::new_spanned(receiver, "plugin methods require &self"));
        }
        let a = m.attrs.remove(ix);
        let name = &m.sig.ident;
        return Ok(Some((
            a.path().get_ident().unwrap().to_string(),
            m.sig.clone(),
            quote!(__config.#name),
        )));
    }
    Ok(None)
}

struct Hooks {
    def: Tokens,
    ty: Type,
    id: Tokens,
    methods: Vec<Method>,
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
                if let Some(method) = hook_method(m)? {
                    methods.push(method);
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

// Type parameters may have different local names for the same application state.
// Accumulate their constraints before emitting one Install implementation.
#[derive(Default)]
struct Requirements {
    params: std::collections::BTreeMap<String, Tokens>,
    bounds: Vec<Tokens>,
    state: Option<Type>,
}

impl Requirements {
    fn collect(&mut self, sig: &Signature) -> syn::Result<()> {
        for parameter in &sig.generics.params {
            let syn::GenericParam::Type(t) = parameter else {
                return Err(Error::new_spanned(
                    parameter,
                    "expected a state type parameter",
                ));
            };
            let name = &t.ident;
            let bounds = &t.bounds;
            self.params.insert(name.to_string(), quote!(#name));
            if !bounds.is_empty() {
                self.bounds.push(quote!(#name: #bounds));
            }
        }
        if let Some(clause) = &sig.generics.where_clause {
            self.bounds
                .extend(clause.predicates.iter().map(|p| quote!(#p)));
        }
        Ok(())
    }
}

fn value_argument(
    kind: &str,
    parameter: &syn::PatType,
    first: bool,
    unit: bool,
) -> syn::Result<Tokens> {
    let borrow = borrowed(&parameter.ty);
    if matches!(kind, "input" | "output") {
        return Ok(match borrow {
            Some(r) if r.mutability.is_some() => quote!(__v.edit()),
            Some(_) => quote!(__v.view()),
            None if unit => quote!(::std::clone::Clone::clone(__v.view())),
            None => quote!(__v.take()),
        });
    }
    if kind == "error" && !first && borrow.is_none_or(|r| r.mutability.is_some()) {
        return Err(Error::new_spanned(
            parameter,
            "borrow the effective input as &T in an error hook",
        ));
    }
    let x = if first { quote!(__v) } else { quote!(__i) };
    Ok(match borrow {
        Some(r) if r.mutability.is_some() => quote!(&mut #x),
        Some(_) => quote!(&#x),
        None => x,
    })
}

struct Invocation {
    values: Vec<Type>,
    call: Tokens,
    output: Type,
    next: Type,
    fallible: bool,
    unit: bool,
    borrows: bool,
    injected: bool,
    asynchronous: bool,
}

fn invocation(
    kind: &str,
    sig: &Signature,
    method: Tokens,
    requirements: &mut Requirements,
) -> syn::Result<Invocation> {
    let (output, next, fallible) = result(&sig.output);
    let unit = matches!(&output,Type::Tuple(t) if t.elems.is_empty());
    let mut injected = false;
    let mut borrows = false;
    let mut args = vec![];
    let mut values = vec![];
    for arg in &sig.inputs {
        let FnArg::Typed(p) = arg else { continue };
        let t = payload(&p.ty);
        if let Some(ctx) = params(&t, "Context") {
            if injected {
                return Err(Error::new_spanned(
                    p,
                    "only one context can be injected per hook",
                ));
            }
            injected = true;
            requirements.state = Some(ctx.into_iter().next().unwrap_or_else(|| parse_quote!(())));
            args.push(inject_context(&p.ty)?);
        } else {
            borrows = borrowed(&p.ty).is_some();
            args.push(value_argument(kind, p, values.is_empty(), unit)?);
            values.push(t);
        }
    }
    let max_values = match kind {
        "finally" => 0,
        "error" => 2,
        _ => 1,
    };
    if values.len() > max_values {
        return Err(Error::new_spanned(
            sig,
            "too many value parameters for this hook",
        ));
    }
    let wait = sig.asyncness.map(|_| quote!(.await));
    Ok(Invocation {
        values,
        call: quote!(#method(#(#args),*) #wait),
        output,
        next,
        fallible,
        unit,
        borrows,
        injected,
        asynchronous: sig.asyncness.is_some(),
    })
}

fn gate(kind: &str, hook: Invocation, gates: &mut Tokens) -> Tokens {
    let Invocation {
        call,
        next,
        fallible,
        unit,
        borrows,
        injected,
        asynchronous,
        ..
    } = hook;
    // By-value observers take one private copy and forward the existing version.
    // Only a by-value replacement actually consumes the current payload.
    let borrow_payload = borrows || unit;
    let out = match (unit, fallible) {
        (true, true) => quote!(#call.map(|()| __v)),
        (true, false) => quote!(#call; __v),
        (false, true) => quote!(#call.map(::convee::step::Payload::Owned)),
        (false, false) => quote!(::convee::step::Payload::Owned(#call)),
    };
    let (suffix, callback) = if !injected && !asynchronous {
        ("inline", quote!(move |mut __v| { #out }))
    } else {
        (
            "payload",
            quote!(#injected, move |mut __v, __ctx| async move { #out }),
        )
    };
    let args = quote!(__convee_id.clone(), #borrow_payload, #callback);
    let install = if fallible {
        *gates = quote!(::convee::Either<#next,#gates>);
        let attach = format_ident!("try_{}_{}", kind, suffix);
        quote!(let mut __plan = __plan.#attach(#args);)
    } else {
        let add = format_ident!("add_{}_{}", kind, suffix);
        quote!(__plan.#add(#args);)
    };
    quote! {
        let __config = self.clone();
        #install
    }
}

fn finalizer(hook: Invocation) -> Tokens {
    let call = hook.call;
    let out = if hook.fallible {
        quote!(#call.map_err(|e|__ctx.failure(e)))
    } else {
        quote!(Ok(#call))
    };
    let live = hook.injected;
    quote! {
        let __config=self.clone();
        __plan.add_cleanup(__convee_id.clone(),#live,move |__ctx|async move{#out});
    }
}

fn recover(call: Tokens, fallible: bool, needs_input: bool) -> Tokens {
    let call = if fallible { call } else { quote!(Ok(#call)) };
    if !needs_input {
        return quote!({
            let __config=self.clone();
            __plan.recover_error(__convee_id.clone(),move |__err| {
                ::convee::plugin::replace_async(__err,move |mut __v|async move{#call})
            })
        });
    }
    quote!({
        let __config=self.clone();
        __plan.recover(__convee_id.clone(),Box::new(move |(__err,__i),__ctx|Box::pin(async move {
            ::convee::plugin::replace_async(__err,|mut __v|async move{#call}).await
        })))
    })
}

// Resolve only the bounds requested by this plugin. Missing phases leave
// the corresponding associated types unconstrained.
#[derive(Default)]
struct SignatureBounds {
    input: Option<Type>,
    output: Option<Type>,
    error: Option<Type>,
    asynchronous: bool,
}

impl SignatureBounds {
    fn emit(self) -> Tokens {
        let mut constraints = vec![];
        if let Some(t) = self.error {
            constraints.push(quote!(BodyError=#t));
        }
        if self.asynchronous {
            constraints.push(quote!(Mode = ::convee::Async));
        }
        if let Some(t) = self.input {
            constraints.push(quote!(Input=#t));
        }
        if let Some(t) = self.output {
            constraints.push(quote!(Output=#t));
        }
        quote!(__D: ::convee::Unit<#(#constraints),*>)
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
    let mut signature = SignatureBounds::default();
    let mut phases = vec![];
    let mut callbacks = vec![];
    let mut error = quote!(__D::BodyError);
    let mut gates = quote!(__D::Gates);
    let mut recovery = quote!(__plan);
    let mut seen = std::collections::HashSet::new();
    let mut requirements = Requirements::default();
    for (kind, mut sig, method) in methods {
        normalize_state(&mut sig);
        if !seen.insert(kind.clone()) {
            return Err(Error::new_spanned(sig, "duplicate hook"));
        }
        requirements.collect(&sig)?;
        let hook = invocation(&kind, &sig, method, &mut requirements)?;
        signature.asynchronous |= sig.asyncness.is_some();
        match kind.as_str() {
            "input" | "output" => {
                let t = hook
                    .values
                    .first()
                    .ok_or_else(|| Error::new_spanned(&sig, "expected a value"))?;
                if kind == "input" {
                    signature.input = Some(t.clone());
                    phases.push(quote!(::convee::Phase::Input));
                } else {
                    signature.output = Some(t.clone());
                    phases.push(quote!(::convee::Phase::Output));
                }
                callbacks.push(gate(&kind, hook, &mut gates));
            }
            "finally" => {
                phases.push(quote!(::convee::Phase::Finally));
                callbacks.push(finalizer(hook));
            }
            "error" => {
                let t = hook
                    .values
                    .first()
                    .ok_or_else(|| Error::new_spanned(&sig, "expected an error"))?;
                signature.error = Some(t.clone());
                signature.output = Some(hook.output);
                if let Some(i) = hook.values.get(1) {
                    signature.input = Some(i.clone())
                }
                let next = hook.next;
                error = quote!(#next);
                phases.push(quote!(::convee::Phase::Error));
                let needs_input = hook.injected || hook.values.len() > 1;
                recovery = recover(hook.call, hook.fallible, needs_input);
            }
            _ => {
                return Err(Error::new_spanned(
                    sig,
                    "expected input, output, error or finally",
                ));
            }
        }
    }
    let (state, extra) = match requirements.state {
        Some(s) => (quote!(#s), quote!()),
        None => (quote!(__S), quote!(,__S: ::convee::State)),
    };
    let extra_params = requirements.params.into_values();
    let requirements = requirements.bounds;
    let bound = signature.emit();
    let installed_id = cached_id(&id);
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
                let __convee_id = #installed_id;
                #(#callbacks)*
                #recovery
            }
        }
    })
}
