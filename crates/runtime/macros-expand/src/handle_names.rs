//! Which names in a `#[component]` body are `Reactive` handles.
//!
//! In `ui!`, `match kind { … }` and `if let Some(x) = title { … }` follow a
//! handle and are plain Rust on anything else. The two need different code:
//! a followed arm is rebuilt later, so it goes in a `'static` `move` closure,
//! while a plain arm borrows and moves locals like any Rust arm. `ui!` can't
//! emit both and let the scrutinee's type choose, because Rust counts what
//! the unused closure names as captured: a `ui!` inside a closure would then
//! take every local its arms name by value.
//!
//! So the choice is made here, by name. `#[component]` expands before the
//! `ui!`s inside it and knows which props it wraps. [`mark_component`] walks
//! the body with Rust's scoping and puts the handles in scope at the head of
//! each `ui!` that could use them, as `@handles(kind, title)`. The `ui!`
//! takes that header off ([`take_header`]) and [`Scope::mark_nodes`] marks
//! the scrutinees to follow, which the emission reads with [`followed`].
//!
//! A name is a handle when it is
//! - a prop `#[component]` wraps, or a parameter typed `Reactive<…>`;
//! - a `let` typed `Reactive<…>`, or bound to a handle, to a combinator
//!   called on one, or to a constructor (`Reactive::Static(…)`);
//! - the `x` of an `if let Some(x)` in `ui!` that follows a handle.
//!
//! Every other binding of the name makes it plain. A wrong answer is a type
//! error at the name and never a branch that silently stops following,
//! except for a `match` whose only arm is `_`.

use proc_macro2::{Delimiter, Group, Ident, Span, TokenStream as TokenStream2, TokenTree};
use quote::{quote, ToTokens};
use runtime_macros_declarative::props::{is_event, is_reactive_type, should_wrap};
use runtime_macros_parse::ast::UiNode;
use syn::parse::Parser;
use syn::punctuated::Punctuated;
use syn::visit::Visit;
use syn::visit_mut::{self, VisitMut};
use syn::{Expr, FnArg, ItemFn, Pat, Token};

const HEADER: &str = "handles";

/// Put the handles in scope at the head of each `ui!` in `item_fn`'s body.
/// `item_fn` is the fn as authored: its parameters are not wrapped yet.
/// `wraps` is false for a component whose props are taken as declared.
pub(crate) fn mark_component(item_fn: &mut ItemFn, wraps: bool) {
    let wraps = wraps
        && item_fn.sig.generics.params.is_empty()
        && !crate::inline_props::is_legacy_props_sig(&item_fn.sig);
    let mut scope = Scope::default();
    for arg in &item_fn.sig.inputs {
        let FnArg::Typed(pt) = arg else { continue };
        let handle = is_reactive_type(&pt.ty) || (wraps && prop_is_wrapped(pt));
        scope.bind(&pt.pat, handle);
    }
    scope.visit_block_mut(&mut item_fn.block);
}

/// The decision `inline_props::try_expand` makes for the same parameter.
fn prop_is_wrapped(pt: &syn::PatType) -> bool {
    let mut attr = crate::inline_props::PropArgAttr::default();
    for a in pt.attrs.iter().filter(|a| a.path().is_ident("prop")) {
        // One that doesn't parse is reported where the props are expanded.
        if attr.absorb(a).is_err() {
            return false;
        }
    }
    !is_event(&pt.ty) && attr.required.is_none() && attr.forced_wrap.unwrap_or_else(|| should_wrap(&pt.ty))
}

/// Split a `ui!`'s tokens into the handles its header names and the body the
/// author wrote. `None` when there is no header.
pub(crate) fn take_header(input: TokenStream2) -> (Option<Scope>, TokenStream2) {
    let mut rest = input.clone().into_iter();
    let (at, word, names) = (rest.next(), rest.next(), rest.next());
    match (at, word, names) {
        (Some(TokenTree::Punct(at)), Some(TokenTree::Ident(word)), Some(TokenTree::Group(names)))
            if at.as_char() == '@' && word == HEADER =>
        {
            let names = names.stream().into_iter().filter_map(|t| match t {
                TokenTree::Ident(i) => Some((i.to_string(), true)),
                _ => None,
            });
            (Some(Scope { names: names.collect() }), rest.collect())
        }
        _ => (None, input),
    }
}

/// The scrutinee [`Scope::mark_nodes`] marked, without its mark.
pub(crate) fn followed(place: &Expr) -> Option<&Ident> {
    match place {
        Expr::Paren(p) => followed(&p.expr),
        Expr::Group(g) => followed(&g.expr),
        Expr::Path(p) if p.attrs.iter().any(is_mark) => p.path.get_ident(),
        _ => None,
    }
}

fn is_mark(a: &syn::Attribute) -> bool {
    a.path().is_ident("__followed")
}

fn mark(place: &mut Expr) {
    match place {
        Expr::Paren(p) => mark(&mut p.expr),
        Expr::Group(g) => mark(&mut g.expr),
        Expr::Path(p) => p.attrs.push(syn::parse_quote!(#[__followed])),
        _ => {}
    }
}

/// The names bound so far, innermost last, each with whether it is a handle.
#[derive(Default)]
pub(crate) struct Scope {
    names: Vec<(String, bool)>,
}

impl Scope {
    fn is_handle_name(&self, name: &Ident) -> bool {
        self.names.iter().rev().find(|(n, _)| name == n).is_some_and(|(_, handle)| *handle)
    }

    /// `name`, with nothing done to it.
    fn is_handle_place(&self, e: &Expr) -> bool {
        match e {
            Expr::Paren(p) => self.is_handle_place(&p.expr),
            Expr::Group(g) => self.is_handle_place(&g.expr),
            Expr::Path(p) => p.path.get_ident().is_some_and(|i| self.is_handle_name(i)),
            _ => false,
        }
    }

    /// An expression that gives a handle, for a `let` that names it.
    fn is_handle(&self, e: &Expr) -> bool {
        match e {
            Expr::Paren(p) => self.is_handle(&p.expr),
            Expr::Group(g) => self.is_handle(&g.expr),
            Expr::MethodCall(m) => {
                matches!(
                    m.method.to_string().as_str(),
                    "not" | "and" | "or" | "eq" | "ne" | "is_some" | "is_empty" | "select" | "map" | "clone"
                ) && self.is_handle(&m.receiver)
            }
            // `Reactive::Static(…)`, `Reactive::<T>::from(…)`.
            Expr::Call(c) => match &*c.func {
                Expr::Path(p) => p.path.segments.iter().rev().nth(1).is_some_and(|s| s.ident == "Reactive"),
                _ => false,
            },
            _ => self.is_handle_place(e),
        }
    }

    /// Bind every name in `pat`. Only a lone name can be a handle.
    fn bind(&mut self, pat: &Pat, handle: bool) {
        struct Names<'a>(&'a mut Vec<(String, bool)>);
        impl<'ast> Visit<'ast> for Names<'_> {
            fn visit_pat_ident(&mut self, p: &'ast syn::PatIdent) {
                self.0.push((p.ident.to_string(), false));
                syn::visit::visit_pat_ident(self, p);
            }
        }
        match pat {
            Pat::Ident(p) if p.by_ref.is_none() && p.subpat.is_none() => {
                self.names.push((p.ident.to_string(), handle));
            }
            Pat::Type(t) => {
                let inferred = matches!(&*t.ty, syn::Type::Infer(_)) && handle;
                self.bind(&t.pat, inferred || is_reactive_type(&t.ty));
            }
            _ => Names(&mut self.names).visit_pat(pat),
        }
    }

    /// Run `f`, then forget what it bound.
    fn scoped(&mut self, f: impl FnOnce(&mut Self)) {
        let len = self.names.len();
        f(self);
        self.names.truncate(len);
    }

    /// The header for a `ui!` here, if anything in `body` could use one: a
    /// `match` or `if let`, on a name in scope or on one a nested `ui!` may
    /// find in a `let` of its own.
    fn header(&self, body: &TokenStream2) -> Option<TokenStream2> {
        if !(mentions(body, &["match"]) || mentions(body, &["let"])) {
            return None;
        }
        let mut names: Vec<Ident> = Vec::new();
        for (name, _) in &self.names {
            // `parse_str` keeps `r#type` raw.
            let Ok(ident) = syn::parse_str::<Ident>(name) else { continue };
            if self.is_handle_name(&ident) && !names.contains(&ident) {
                names.push(ident);
            }
        }
        if names.is_empty() && !mentions(body, &["ui"]) {
            return None;
        }
        let word = Ident::new(HEADER, Span::call_site());
        Some(quote! { @ #word (#(#names),*) })
    }

    /// Mark the scrutinees in `nodes` that follow a handle.
    pub(crate) fn mark_nodes(&mut self, nodes: &mut [UiNode]) {
        for node in nodes {
            self.mark_node(node);
        }
    }

    fn mark_node(&mut self, node: &mut UiNode) {
        match node {
            UiNode::Component { props, children, chain, .. } => {
                for p in props {
                    self.visit_expr_mut(&mut p.value);
                    if let Some(target) = &mut p.arrow_target {
                        self.visit_expr_mut(target);
                    }
                }
                if let Some(children) = children {
                    self.mark_nodes(children);
                }
                self.mark_chain(chain);
            }
            UiNode::If { cond, then_body, else_body } => {
                self.scoped(|s| {
                    match cond {
                        Expr::Let(l) if s.is_handle_place(&l.expr) && crate::ui::is_some_pattern(&l.pat) => {
                            mark(&mut l.expr);
                            if let Pat::TupleStruct(some) = &*l.pat {
                                s.bind(&some.elems[0], true);
                            }
                        }
                        _ => s.visit_expr_mut(cond),
                    }
                    s.mark_nodes(then_body);
                });
                if let Some(body) = else_body {
                    self.mark_nodes(body);
                }
            }
            UiNode::For { pat, iter, key, body, chain } => {
                self.visit_expr_mut(iter);
                self.scoped(|s| {
                    s.bind(pat, false);
                    if let Some(key) = key {
                        s.visit_expr_mut(key);
                    }
                    s.mark_nodes(body);
                });
                self.mark_chain(chain);
            }
            UiNode::Match { scrutinee, arms } => {
                if self.is_handle_place(scrutinee)
                    && arms.iter().all(|a| a.guard.is_none() && crate::ui::binds_nothing(&a.pat))
                {
                    mark(scrutinee);
                } else {
                    self.visit_expr_mut(scrutinee);
                }
                for arm in arms {
                    self.scoped(|s| {
                        s.bind(&arm.pat, false);
                        if let Some(guard) = &mut arm.guard {
                            s.visit_expr_mut(guard);
                        }
                        s.mark_nodes(&mut arm.body);
                    });
                }
            }
            UiNode::Expr(e) => self.visit_expr_mut(e),
            UiNode::Fill { args, body, .. } => self.scoped(|s| {
                for pat in args {
                    s.bind(pat, false);
                }
                s.mark_nodes(body);
            }),
        }
    }

    /// `.method(args)` chains are kept as tokens.
    fn mark_chain(&mut self, chain: &mut [TokenStream2]) {
        for link in chain.iter_mut().filter(|l| mentions(l, &["ui"])) {
            *link = std::mem::take(link)
                .into_iter()
                .map(|t| match t {
                    TokenTree::Group(g) if g.delimiter() == Delimiter::Parenthesis => {
                        let mut args = Group::new(g.delimiter(), self.mark_args(g.stream()));
                        args.set_span(g.span());
                        TokenTree::Group(args)
                    }
                    t => t,
                })
                .collect();
        }
    }

    /// Tokens that may be a list of expressions or a run of statements. Any
    /// others are left alone: what they bind can't be known, so their names
    /// stay plain.
    fn mark_args(&mut self, tokens: TokenStream2) -> TokenStream2 {
        if let Ok(mut args) = Punctuated::<Expr, Token![,]>::parse_terminated.parse2(tokens.clone()) {
            args.iter_mut().for_each(|e| self.visit_expr_mut(e));
            return args.into_token_stream();
        }
        if let Ok(mut stmts) = syn::Block::parse_within.parse2(tokens.clone()) {
            self.scoped(|s| stmts.iter_mut().for_each(|stmt| s.visit_stmt_mut(stmt)));
            return quote! { #(#stmts)* };
        }
        tokens
    }
}

/// The walk over ordinary Rust: bind what each construct binds, for as long
/// as it does.
impl VisitMut for Scope {
    fn visit_macro_mut(&mut self, m: &mut syn::Macro) {
        if m.path.segments.last().is_some_and(|s| s.ident == "ui") {
            if let Some(header) = self.header(&m.tokens) {
                let body = std::mem::take(&mut m.tokens);
                m.tokens = quote! { #header #body };
            }
        } else if mentions(&m.tokens, &["ui"]) && (mentions(&m.tokens, &["match"]) || mentions(&m.tokens, &["let"])) {
            m.tokens = self.mark_args(std::mem::take(&mut m.tokens));
        }
    }

    fn visit_block_mut(&mut self, b: &mut syn::Block) {
        self.scoped(|s| visit_mut::visit_block_mut(s, b));
    }

    fn visit_local_mut(&mut self, l: &mut syn::Local) {
        let mut handle = false;
        if let Some(init) = &mut l.init {
            handle = init.diverge.is_none() && self.is_handle(&init.expr);
            self.visit_expr_mut(&mut init.expr);
            if let Some((_, diverge)) = &mut init.diverge {
                self.visit_expr_mut(diverge);
            }
        }
        self.bind(&l.pat, handle);
    }

    /// An item sees no locals. A `#[method]` fn is a closure once expanded,
    /// so it sees them all.
    fn visit_item_mut(&mut self, item: &mut syn::Item) {
        match item {
            syn::Item::Fn(f) if f.attrs.iter().any(|a| a.path().is_ident("method")) => self.scoped(|s| {
                for arg in &f.sig.inputs {
                    if let FnArg::Typed(pt) = arg {
                        s.bind(&pt.pat, is_reactive_type(&pt.ty));
                    }
                }
                s.visit_block_mut(&mut f.block);
            }),
            _ => visit_mut::visit_item_mut(&mut Scope::default(), item),
        }
    }

    fn visit_expr_closure_mut(&mut self, c: &mut syn::ExprClosure) {
        self.scoped(|s| {
            c.inputs.iter().for_each(|p| s.bind(p, false));
            s.visit_expr_mut(&mut c.body);
        });
    }

    fn visit_expr_if_mut(&mut self, e: &mut syn::ExprIf) {
        self.scoped(|s| {
            s.visit_expr_mut(&mut e.cond);
            s.visit_block_mut(&mut e.then_branch);
        });
        if let Some((_, els)) = &mut e.else_branch {
            self.visit_expr_mut(els);
        }
    }

    fn visit_expr_while_mut(&mut self, e: &mut syn::ExprWhile) {
        self.scoped(|s| {
            s.visit_expr_mut(&mut e.cond);
            s.visit_block_mut(&mut e.body);
        });
    }

    /// The condition of an `if`, `while` or guard, which scopes what it binds.
    fn visit_expr_let_mut(&mut self, l: &mut syn::ExprLet) {
        self.visit_expr_mut(&mut l.expr);
        self.bind(&l.pat, false);
    }

    fn visit_expr_for_loop_mut(&mut self, e: &mut syn::ExprForLoop) {
        self.visit_expr_mut(&mut e.expr);
        self.scoped(|s| {
            s.bind(&e.pat, false);
            s.visit_block_mut(&mut e.body);
        });
    }

    fn visit_arm_mut(&mut self, a: &mut syn::Arm) {
        self.scoped(|s| {
            s.bind(&a.pat, false);
            if let Some((_, guard)) = &mut a.guard {
                s.visit_expr_mut(guard);
            }
            s.visit_expr_mut(&mut a.body);
        });
    }
}

/// Whether any of `words` is an identifier or keyword anywhere in `tokens`.
fn mentions(tokens: &TokenStream2, words: &[&str]) -> bool {
    tokens.clone().into_iter().any(|t| match t {
        TokenTree::Ident(i) => words.iter().any(|w| i == w),
        TokenTree::Group(g) => mentions(&g.stream(), words),
        _ => false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `item`'s `ui!` headers, in source order, once `#[component]` has
    /// named the handles.
    fn headers(item: TokenStream2, wraps: bool) -> Vec<String> {
        struct Headers(Vec<String>);
        impl<'ast> Visit<'ast> for Headers {
            fn visit_macro(&mut self, m: &'ast syn::Macro) {
                let (scope, _) = take_header(m.tokens.clone());
                self.0.push(scope.map_or("none".into(), |s| {
                    s.names.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>().join(",")
                }));
            }
        }
        let mut item: ItemFn = syn::parse2(item).expect("a fn");
        mark_component(&mut item, wraps);
        let mut out = Headers(Vec::new());
        out.visit_block(&item.block);
        out.0
    }

    #[test]
    fn a_component_names_the_props_it_wraps() {
        let sig = quote! {
            fn C(
                kind: Kind,
                title: Option<String>,
                #[prop(static)] fixed: Kind,
                #[prop(required)] needed: Kind,
                list: Vec<Kind>,
                #[prop(reactive)] live: Vec<Kind>,
                typed: Reactive<Kind>,
                change: Event<bool>,
                on_press: Option<Rc<dyn Fn()>>,
            ) -> Element { ui! { match kind { _ => {} } } }
        };
        assert_eq!(headers(sig.clone(), true), ["kind,title,live,typed"]);
        assert_eq!(headers(sig, false), ["typed"], "a remote component's props are as declared");
        // An explicit props struct is a plain value.
        let explicit = quote! { fn C(props: &CProps) -> Element { ui! { match props.kind { _ => {} } } } };
        assert_eq!(headers(explicit, true), ["none"]);
    }

    #[test]
    fn a_ui_with_nothing_to_follow_is_left_as_written() {
        let item = quote! { fn C(kind: Kind) -> Element { ui! { if kind.eq(Kind::A) { text { "a" } } } } };
        assert_eq!(headers(item, true), ["none"]);
    }

    #[test]
    fn a_name_is_a_handle_until_it_is_rebound() {
        let item = quote! {
            fn C(kind: Kind, on: bool) -> Element {
                let picked = on.select(Kind::A, Kind::B);
                let typed: Reactive<Kind> = make();
                let made = Reactive::Static(Kind::A);
                let other = make();
                ui! { match kind { _ => {} } };
                { let kind = kind.get(); ui! { match kind { _ => {} } }; }
                items.iter().map(|kind| ui! { match kind { _ => {} } });
                if let Some(on) = first { ui! { match kind { _ => {} } }; }
                match first { Some(kind) => ui! { match kind { _ => {} } }, None => ui! { match kind { _ => {} } } };
                for on in items { ui! { match kind { _ => {} } }; }
                fn item(kind: Kind) { ui! { match kind { _ => {} } }; }
                ui! { match kind { _ => {} } }
            }
        };
        let all = "kind,on,picked,typed,made";
        let no_kind = "on,picked,typed,made";
        let no_on = "kind,picked,typed,made";
        assert_eq!(headers(item, true), [all, no_kind, no_kind, no_on, no_kind, all, no_on, "none", all]);
    }

    #[test]
    fn a_ui_in_another_macros_arguments_is_named_too() {
        let mut item: ItemFn = syn::parse_quote! {
            fn C(kind: Kind) -> Element { vec![ui! { match kind { _ => {} } }, plain] }
        };
        mark_component(&mut item, true);
        let out = item.to_token_stream().to_string();
        assert!(out.contains("ui ! { @ handles (kind) match kind"), "{out}");
    }

    /// What `ui!` emits for `body`'s one node with `kind` named as a handle,
    /// or not. Without the shell around an expansion: under unit-test spans
    /// that holds the IDE's copy of the input, which has its own size.
    fn expanded(body: TokenStream2, followed: bool) -> String {
        let input = if followed { quote! { @handles(kind) #body } } else { body };
        let (scope, body) = take_header(input);
        let mut ui: runtime_macros_parse::Ui = syn::parse2(body).expect("a ui! body");
        if let Some(mut scope) = scope {
            scope.mark_nodes(&mut ui.elements);
        }
        let [node] = &ui.elements[..] else { panic!("one node") };
        crate::ui::emit_node(node, crate::ui::Ctx::Single).to_string().split_whitespace().collect()
    }

    #[test]
    fn only_a_named_handle_is_followed() {
        for body in [
            quote! { match kind { Kind::A => { text { "a" } } _ => {} } },
            quote! { if let Some(x) = kind { text { x } } },
        ] {
            assert!(expanded(body.clone(), true).contains("__Follow(kind)"));
            assert!(!expanded(body, false).contains("__Follow"));
        }
        // The arm's `x` is a handle in turn; a guard or a binding arm is not
        // something to follow, and neither is a field.
        let out = expanded(quote! { if let Some(x) = kind { match x { Kind::A => {} _ => {} } } }, true);
        assert!(out.contains("__Follow(x)"), "{out}");
        for body in [
            quote! { match kind { k => { text { "a" } } } },
            quote! { match kind.inner { Kind::A => {} _ => {} } },
        ] {
            assert!(!expanded(body, true).contains("__Follow"));
        }
    }

    /// Regression (#4119): both halves of a `match` whose scrutinee might be
    /// a handle were emitted, so each nesting level doubled the arms inside
    /// it: 12 levels took 28 s to type-check.
    #[test]
    fn regression_a_nested_match_is_emitted_once_per_level() {
        for followed in [true, false] {
            let size = |depth: usize| {
                let body = (0..depth).fold(quote! { text { "leaf" } }, |body, _| {
                    quote! { match kind { Kind::A => { #body } _ => {} } }
                });
                expanded(body, followed).len()
            };
            let (near, far) = (size(4) - size(3), size(12) - size(11));
            assert_eq!(near, far, "a level costs the same however deep it is (followed: {followed})");
        }
    }
}
