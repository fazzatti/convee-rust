//! Inventory source functions before macro expansion, with a separate score for
//! each closure. Coverage and the budget are checked by verification/quality.py.
use proc_macro2::Span;
use std::{collections::BTreeSet, env, fs};
use syn::{
    BinOp, Expr, ExprClosure, ImplItemFn, ItemFn, ItemUse, Local, Macro, Pat, Token, TraitItemFn,
    UseTree,
    parse::{Parse, ParseStream, Parser},
    punctuated::Punctuated,
    spanned::Spanned,
    visit::{self, Visit},
};

#[cfg(test)]
mod unit_tests;

#[derive(Debug, PartialEq)]
struct Function {
    name: String,
    line: usize,
    column: usize,
    end: usize,
    complexity: usize,
}

#[derive(Default)]
struct Inventory {
    functions: Vec<Function>,
    active: Vec<usize>,
    imports: BTreeSet<String>,
}

impl Inventory {
    fn body(&mut self, name: &str, first: Span, span: Span, walk: impl FnOnce(&mut Self)) {
        let start = first.start();
        self.active.push(self.functions.len());
        self.functions.push(Function {
            name: name.to_owned(),
            line: start.line,
            column: start.column + 1,
            end: span.end().line,
            complexity: 1,
        });
        walk(self);
        self.active.pop();
    }

    fn decisions(&mut self, count: usize) {
        if let Some(&i) = self.active.last() {
            self.functions[i].complexity += count;
        }
    }

    // Track imports through the facade and explicitly qualified paths. Cargo
    // checks resolution. The checked layer graph lives in architecture.py.
    fn imports(&mut self, tree: &UseTree, at_root: bool) {
        match tree {
            UseTree::Group(group) => {
                for item in &group.items {
                    self.imports(item, at_root);
                }
            }
            UseTree::Path(p) if !at_root && p.ident == "crate" => self.imports(&p.tree, true),
            _ if !at_root => {}
            UseTree::Path(p) => {
                self.imports.insert(p.ident.to_string());
            }
            UseTree::Name(n) => {
                self.imports.insert(n.ident.to_string());
            }
            UseTree::Rename(n) => {
                self.imports.insert(n.ident.to_string());
            }
            UseTree::Glob(_) => panic!("review wildcard crate import"),
        }
    }
}

// matches! has a pattern and an optional guard, not a comma-separated
// expression list. Parse it so nested decisions and closures are visible.
struct Matches(Expr, Option<Expr>);

impl Parse for Matches {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let value = input.parse()?;
        input.parse::<Token![,]>()?;
        Pat::parse_multi_with_leading_vert(input)?;
        let guard = if input.parse::<Option<Token![if]>>()?.is_some() {
            Some(input.parse()?)
        } else {
            None
        };
        input.parse::<Option<Token![,]>>()?;
        Ok(Self(value, guard))
    }
}

impl<'ast> Visit<'ast> for Inventory {
    fn visit_item_fn(&mut self, node: &'ast ItemFn) {
        self.body(
            &node.sig.ident.to_string(),
            node.sig.fn_token.span,
            node.span(),
            |v| visit::visit_item_fn(v, node),
        );
    }

    fn visit_impl_item_fn(&mut self, node: &'ast ImplItemFn) {
        self.body(
            &node.sig.ident.to_string(),
            node.sig.fn_token.span,
            node.span(),
            |v| visit::visit_impl_item_fn(v, node),
        );
    }

    fn visit_trait_item_fn(&mut self, node: &'ast TraitItemFn) {
        if node.default.is_some() {
            self.body(
                &node.sig.ident.to_string(),
                node.sig.fn_token.span,
                node.span(),
                |v| visit::visit_trait_item_fn(v, node),
            );
        } else {
            visit::visit_trait_item_fn(self, node);
        }
    }

    fn visit_expr_closure(&mut self, node: &'ast ExprClosure) {
        self.body("<closure>", node.span(), node.span(), |v| {
            visit::visit_expr_closure(v, node)
        });
    }

    fn visit_expr(&mut self, expr: &'ast Expr) {
        let count = match expr {
            Expr::If(_) | Expr::ForLoop(_) | Expr::While(_) | Expr::Loop(_) | Expr::Try(_) => 1,
            Expr::Binary(op) if matches!(op.op, BinOp::And(_) | BinOp::Or(_)) => 1,
            Expr::Match(m) => {
                m.arms.len().saturating_sub(1)
                    + m.arms.iter().filter(|arm| arm.guard.is_some()).count()
            }
            _ => 0,
        };
        self.decisions(count);
        visit::visit_expr(self, expr);
    }

    fn visit_local(&mut self, local: &'ast Local) {
        if local.init.as_ref().is_some_and(|v| v.diverge.is_some()) {
            self.decisions(1);
        }
        visit::visit_local(self, local);
    }

    fn visit_macro(&mut self, node: &'ast Macro) {
        let name = node.path.segments.last().unwrap().ident.to_string();
        match name.as_str() {
            "thread_local" => {
                let items: syn::File = node.parse_body().expect("thread-local declarations");
                self.visit_file(&items);
            }
            "matches" => {
                let Matches(value, guard) = node.parse_body().expect("matches! arguments");
                self.decisions(1);
                self.visit_expr(&value);
                if let Some(guard) = guard {
                    self.decisions(1);
                    self.visit_expr(&guard);
                }
            }
            "format" | "format_args" | "write" | "vec" | "panic" | "join" | "format_ident" => {
                let expressions = Punctuated::<Expr, Token![,]>::parse_terminated;
                if let Ok(values) = expressions.parse2(node.tokens.clone()) {
                    for expr in values {
                        self.visit_expr(&expr);
                    }
                } else if name == "vec" {
                    // vec![value; n] has the same syntax as a repeat expression.
                    let body = node.tokens.clone();
                    let mut group = proc_macro2::Group::new(proc_macro2::Delimiter::Bracket, body);
                    group.set_span(node.span());
                    let expr = syn::parse2(proc_macro2::TokenTree::Group(group).into()).unwrap();
                    self.visit_expr(&expr);
                } else {
                    panic!("review {name}! arguments");
                }
            }
            // Templates, source metadata and parser helpers are token syntax.
            "macro_rules" | "arities" | "slot" | "parse_macro_input" | "parse_quote" | "quote"
            | "include_str" | "concat" | "stringify" => {}
            _ => panic!("review macro {name}! in production code"),
        }
    }

    fn visit_item_use(&mut self, node: &'ast ItemUse) {
        self.imports(&node.tree, false);
        visit::visit_item_use(self, node);
    }

    fn visit_path(&mut self, path: &'ast syn::Path) {
        let mut parts = path.segments.iter();
        if parts.next().is_some_and(|s| s.ident == "crate")
            && let Some(next) = parts.next()
        {
            self.imports.insert(next.ident.to_string());
        }
        visit::visit_path(self, path);
    }
}

fn analyze(source: &str) -> syn::Result<Inventory> {
    let mut result = Inventory::default();
    result.visit_file(&syn::parse_file(source)?);
    Ok(result)
}

fn main() {
    for path in env::args().skip(1) {
        let source = fs::read_to_string(&path).unwrap();
        let result = analyze(&source).unwrap_or_else(|e| panic!("{path}: {e}"));
        for name in result.imports {
            println!("import\t{path}\t{name}");
        }
        for f in result.functions {
            println!(
                "function\t{path}\t{}\t{}\t{}\t{}\t{}",
                f.line, f.column, f.end, f.name, f.complexity
            );
        }
    }
}
