use super::*;
use syn::{Expr, Path, Stmt};

const EXPECTED_CHILD: &str = "use a named step or a named pipeline";

fn named_path(expr: &Expr) -> syn::Result<Path> {
    match expr {
        Expr::Path(p) if p.attrs.is_empty() && p.qself.is_none() => Ok(p.path.clone()),
        _ => Err(Error::new_spanned(expr, EXPECTED_CHILD)),
    }
}

// A builder expression must occupy the entire body. Both forms feed the same
// ordered paths to the type and selector generator.
fn stages(block: &syn::Block) -> syn::Result<Vec<Path>> {
    match block.stmts.as_slice() {
        [] => Err(Error::new_spanned(
            block,
            "a named pipeline cannot be empty",
        )),
        [Stmt::Expr(expr @ (Expr::Call(_) | Expr::MethodCall(_)), _)] => {
            let mut paths = Vec::new();
            chain_paths(expr, &mut paths)?;
            Ok(paths)
        }
        statements => statements
            .iter()
            .map(|stmt| match stmt {
                Stmt::Expr(expr, _) => named_path(expr),
                _ => Err(Error::new_spanned(stmt, EXPECTED_CHILD)),
            })
            .collect(),
    }
}

fn chain_paths(expr: &Expr, paths: &mut Vec<Path>) -> syn::Result<()> {
    let child = match expr {
        Expr::Call(c)
            if matches!(&*c.func,Expr::Path(p) if p.path.segments.last().is_some_and(|seg|seg.ident=="pipe"))
                && c.args.len() == 1 =>
        {
            &c.args[0]
        }
        Expr::MethodCall(m) if m.method == "then" && m.args.len() == 1 => {
            chain_paths(&m.receiver, paths)?;
            &m.args[0]
        }
        _ => {
            return Err(Error::new_spanned(
                expr,
                "list step names separated by semicolons or use pipe(first).then(next)",
            ));
        }
    };
    paths.push(named_path(child)?);
    Ok(())
}

fn chain(items: &[Tokens]) -> Tokens {
    let first = &items[0];
    items.iter().skip(1).fold(
        quote!(::convee::pipe::First<#first>),
        |acc, next| quote!(::convee::pipe::Then<#acc,#next>),
    )
}

pub(crate) fn expand(attr: Tokens, item: ItemFn) -> syn::Result<Tokens> {
    if !attr.is_empty() || !item.sig.inputs.is_empty() {
        return Err(Error::new_spanned(
            &item.sig,
            "named pipes take no arguments",
        ));
    }
    let sig = &item.sig;
    if sig.asyncness.is_some()
        || sig.constness.is_some()
        || sig.unsafety.is_some()
        || sig.abi.is_some()
        || !sig.generics.params.is_empty()
        || sig.generics.where_clause.is_some()
        || !matches!(sig.output, ReturnType::Default)
    {
        return Err(Error::new_spanned(
            sig,
            "declare a plain fn with inferred pipeline types",
        ));
    }
    let paths = stages(&item.block)?;
    let name = &item.sig.ident;
    let id = cached_id(&quote!(stringify!(#name)));
    let attrs = &item.attrs;
    let vis = &item.vis;
    let marker = format_ident!("__Pipe_{}", name);
    let select = format_ident!("__Select_{}", name);

    // Keep the entire heterogeneous list in the returned type. Repeated
    // selections retain earlier edits and compute a new error type each time.
    let vars: Vec<_> = (0..paths.len())
        .map(|i| format_ident!("__Stage{}", i))
        .collect();
    let slots: Vec<_> = (0..paths.len()).map(syn::Index::from).collect();
    let types: Vec<_> = vars.iter().map(|ty| quote!(#ty)).collect();
    let seq = chain(&types);
    let inner = quote!(::convee::pipe::Pipe<#seq>);
    let fields = quote!(#marker<#(#vars),*>);
    let generics = quote!(<#(#vars: ::convee::Unit),*>);
    let selector_generics = quote!(<__Outer,#(#vars: ::convee::Unit),*>);
    let make = slots.iter().skip(1).fold(
        quote!(::convee::pipe::First(self.0.definition().clone())),
        |acc, i| quote!(::convee::pipe::Then(#acc,self.#i.definition().clone())),
    );
    let mut selectors = vec![];
    let mut methods = vec![];
    let mut names = std::collections::HashSet::new();
    for (pos, path) in paths.iter().enumerate() {
        let label = &path.segments.last().unwrap().ident;
        let mut accessor = label.clone();
        let mut suffix = 1usize;
        while !names.insert(accessor.to_string()) {
            suffix += 1;
            accessor = format_ident!("{}_{}", label, suffix);
        }
        let target = format_ident!("__Target_{}_{}", name, pos);
        let mut selected = types.clone();
        let child = &types[pos];
        selected[pos] = quote!(::convee::plugin::Decorated<#child,__Plugin>);
        let derived = chain(&selected);
        let mut filtered = types.clone();
        filtered[pos] = quote!(::convee::plugin::Filtered<#child>);
        let removed = chain(&filtered);
        let mut edited = types.clone();
        edited[pos] = quote!(__Updated);
        let changed = chain(&edited);
        let mut values: Vec<Tokens> = slots.iter().map(|i| quote!(self.0.#i)).collect();
        let index = &slots[pos];
        values[pos] = quote!(__change(self.0.#index));
        methods.push(quote! {
            #[doc=concat!("Select child `",stringify!(#accessor),"` by its position in this pipeline.")]
            ///
            /// Returns a typed selector. Use `get` to run the child alone or
            /// `with_plugin` to derive a pipeline with one local change.
            pub fn #accessor(self)->#target<__Outer,#(#vars),*> { #target(self.0,self.1) }
        });
        selectors.push(quote!{
            #[doc(hidden)]
            #[allow(non_camel_case_types)]
            #vis struct #target #selector_generics (#fields,__Outer);
            impl #selector_generics #target<__Outer,#(#vars),*>{
                /// Derive a whole pipeline with just this child extended.
                ///
                /// The supplied plugin must match this occurrence's signature. The returned
                /// pipeline retains sibling registrations and rechecks all outer policies.
                pub fn with_plugin<__Plugin>(self,__plugin:__Plugin)
                    -> ::convee::Step<<__Outer as ::convee::pipe::Rebuild<#marker<#(#selected),*>>>::Derived>
                where __Plugin: ::convee::plugin::Attach<#child>,
                    #derived: ::convee::pipe::Chain,
                    __Outer: ::convee::pipe::Rebuild<#marker<#(#selected),*>>
                {
                    self.edit(|__child|__child.with_plugin(__plugin))
                }
                /// Remove matching registrations here, preserving the child error type.
                ///
                /// Only the selected position changes. The new pipeline keeps later
                /// registrations and every other child, including repeated uses of the same
                /// definition.
                pub fn without_plugin(self,__id:impl Into<::std::sync::Arc<str>>)
                    -> ::convee::Step<<__Outer as ::convee::pipe::Rebuild<#marker<#(#filtered),*>>>::Derived>
                where #child: ::convee::plugin::Filterable,
                    #removed: ::convee::pipe::Chain,
                    __Outer: ::convee::pipe::Rebuild<#marker<#(#filtered),*>>
                {
                    self.edit(|__child|__child.without_plugin(__id))
                }
                /// Derive the selected step and rebuild every enclosing layer.
                ///
                /// The callback receives this step and must return one with the same input
                /// and output. The compiler checks the resulting error type against the
                /// surrounding pipeline.
                pub fn edit<__Updated>(self,__change:impl FnOnce(::convee::Step<#child>)->::convee::Step<__Updated>)
                    -> ::convee::Step<<__Outer as ::convee::pipe::Rebuild<#marker<#(#edited),*>>>::Derived>
                where __Updated: ::convee::Unit<Input=#child::Input,Output=#child::Output>,
                    #changed: ::convee::pipe::Chain,
                    __Outer: ::convee::pipe::Rebuild<#marker<#(#edited),*>>
                {
                    ::convee::pipe::Rebuild::rebuild(self.1,::convee::Step::new(#marker(#(#values),*)))
                }
                /// Inspect this child without applying a change.
                ///
                /// Returns a standalone step with its current policies. Calling it runs
                /// only this child and leaves the parent definition unchanged.
                pub fn get(self)->::convee::Step<#child>{ self.0.#index }
            }
        });
    }
    Ok(quote! {
        #[doc(hidden)]
        #[derive(Clone)]
        #[allow(non_camel_case_types)]
        #vis struct #marker #generics (#(::convee::Step<#vars>),*);
        #[allow(non_camel_case_types)]
        #[doc(hidden)]
        #vis type #name=#marker<#(#paths),*>;
        impl #generics ::convee::Unit for #fields where #seq: ::convee::pipe::Chain {
            const KIND: ::convee::FrameKind = ::convee::FrameKind::Pipe;
            type Input=<#seq as ::convee::pipe::Chain>::Input;
            type Output=<#seq as ::convee::pipe::Chain>::Output;
            type BodyError=<#seq as ::convee::pipe::Chain>::Error;
            type Gates=::std::convert::Infallible;
            type Error=<#seq as ::convee::pipe::Chain>::Error;
            type Mode=<#seq as ::convee::pipe::Chain>::Mode;
            fn id(&self)->::std::sync::Arc<str> #id
            fn supervises(&self)->bool{false #(||::convee::Unit::supervises(self.#slots.definition()))*}
            fn identity(&self)->String{::std::any::type_name::<#name>().to_owned()}
        }
        impl #generics ::convee::pipe::Inspect for #fields where #seq: ::convee::pipe::Chain{
            fn direct(&self)->::std::vec::Vec<(::std::sync::Arc<str>,::std::string::String)>{
                ::std::vec![#((self.#slots.id(),::convee::Unit::identity(self.#slots.definition()))),*]
            }
        }
        impl #generics ::convee::step::Base for #fields where #seq: ::convee::pipe::Chain {}
        impl<__S: ::convee::State,#(#vars: ::convee::Unit),*> ::convee::Process<__S> for #fields
        where #seq: ::convee::pipe::Execute<__S>{
            fn plan(&self)->::convee::Plan<Self::Input,Self::Output,Self::Error,__S>{
                let __pipe=::convee::pipe::Pipe::from_chain(::convee::Unit::id(self),#make);
                <#inner as ::convee::Process<__S>>::plan(&__pipe)
            }
        }
        #(#attrs)*
        #[allow(non_upper_case_globals)]
        #vis const #name: ::convee::Step<#name> = {
            static CALL: ::std::sync::OnceLock<::std::sync::Arc<::convee::step::Callable<#name>>> =
                ::std::sync::OnceLock::new();
            ::convee::Step::shared(#marker(#(#paths),*),|| &CALL)
        };
        #[doc(hidden)]
        #[allow(non_camel_case_types)]
        #vis struct #select #selector_generics (#fields,__Outer);
        impl #selector_generics #select<__Outer,#(#vars),*> { #(#methods)* }
        impl #selector_generics ::convee::pipe::Selectable<__Outer> for #fields where #seq: ::convee::pipe::Chain{
            type Selection=#select<__Outer,#(#vars),*>;
            fn select(&self,__rebuild:__Outer)->Self::Selection{#select(self.clone(),__rebuild)}
        }
        #(#selectors)*
    })
}
