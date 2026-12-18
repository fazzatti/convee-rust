use super::*;
use syn::{Expr, Path, Stmt};

fn children(expr: &Expr, paths: &mut Vec<Path>) -> syn::Result<()> {
    let child = match expr {
        Expr::Call(c)
            if matches!(&*c.func,Expr::Path(p) if p.path.segments.last().is_some_and(|seg|seg.ident=="pipe"))
                && c.args.len() == 1 =>
        {
            &c.args[0]
        }
        Expr::MethodCall(m) if m.method == "then" && m.args.len() == 1 => {
            children(&m.receiver, paths)?;
            &m.args[0]
        }
        _ => return Err(Error::new_spanned(expr, "expected pipe(first).then(next)")),
    };
    let Expr::Path(p) = child else {
        return Err(Error::new_spanned(
            child,
            "use a named step or a named pipeline",
        ));
    };
    paths.push(p.path.clone());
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
    let [Stmt::Expr(expr, _)] = &item.block.stmts[..] else {
        return Err(Error::new_spanned(
            item.block,
            "expected a chain expression",
        ));
    };
    let mut paths = vec![];
    children(expr, &mut paths)?;
    let name = &item.sig.ident;
    let attrs = &item.attrs;
    let vis = &item.vis;
    let marker = format_ident!("__Pipe_{}", name);
    let select = format_ident!("__Select_{}", name);
    let ext = format_ident!("__SelectExt_{}", name);
    let types: Vec<_> = paths.iter().map(|p| quote!(#p)).collect();
    let seq = chain(&types);
    let inner = quote!(::convee::pipe::Pipe<#seq>);
    let mut selectors = vec![];
    let mut methods = vec![];
    let mut names = std::collections::HashMap::new();
    for (pos, path) in paths.iter().enumerate() {
        let label = &path.segments.last().unwrap().ident;
        let count = names.entry(label.to_string()).or_insert(0usize);
        *count += 1;
        let accessor = if *count == 1 {
            label.clone()
        } else {
            format_ident!("{}_{}", label, count)
        };
        let target = format_ident!("__Target_{}_{}", name, pos);
        let mut selected = types.clone();
        selected[pos] = quote!(::convee::plugin::Decorated<#path,__Plugin>);
        let derived = chain(&selected);
        let mut values: Vec<Tokens> = paths.iter().map(|p| quote!(#p)).collect();
        values[pos] = quote!(#path.with_plugin(plugin));
        let head = &values[0];
        let rest = &values[1..];
        methods.push(quote! {
            #[doc=concat!("Select child ",stringify!(#accessor)," for a local plugin.")]
            pub fn #accessor(self)->#target { #target }
        });
        selectors.push(quote!{
            #[doc(hidden)]
            #[allow(non_camel_case_types)]
            #vis struct #target;
            impl #target {
                /// Return the complete pipeline with one child locally extended.
                pub fn with_plugin<__Plugin>(self,plugin:__Plugin)
                    ->::convee::Step<::convee::pipe::Pipe<#derived>>
                where __Plugin: ::convee::plugin::Attach<#path, Mode=<#path as ::convee::Unit>::Mode>
                {
                    ::convee::pipe(#head)#(.then(#rest))*.named(stringify!(#name))
                }
            }
        });
    }
    Ok(quote! {
        #[doc(hidden)]
        #[derive(Clone, Copy)]
        #[allow(non_camel_case_types)]
        #vis struct #marker;
        #[allow(non_camel_case_types)]
        #[doc(hidden)]
        #vis type #name = #marker;
        impl ::convee::Unit for #marker {
            type Input=<#inner as ::convee::Unit>::Input;
            type Output=<#inner as ::convee::Unit>::Output;
            type BodyError=<#inner as ::convee::Unit>::Error;
            type Gates=::std::convert::Infallible;
            type Error=<#inner as ::convee::Unit>::Error;
            type Mode=<#inner as ::convee::Unit>::Mode;
            fn id(&self)->::std::sync::Arc<str>{stringify!(#name).into()}
        }
        impl<__S: ::convee::State> ::convee::Process<__S> for #marker
        where #inner: ::convee::Process<__S>
        {
            fn plan(&self)->::convee::Plan<Self::Input,Self::Output,Self::Error,__S>{
                let unit=(#expr).named(stringify!(#name));
                <#inner as ::convee::Process<__S>>::plan(&unit.definition)
            }
        }
        #(#attrs)*
        #[allow(non_upper_case_globals,clippy::declare_interior_mutable_const)]
        #vis const #name: ::convee::Step<#marker> = ::convee::Step::new(#marker);
        #[doc(hidden)]
        #[allow(non_camel_case_types)]
        #vis struct #select;
        impl #select { #(#methods)* }
        #[doc(hidden)]
        #[allow(non_camel_case_types)]
        #vis trait #ext { fn steps(&self)->#select; }
        impl #ext for ::convee::Step<#marker> {
            fn steps(&self)->#select {#select}
        }
        #(#selectors)*
    })
}
