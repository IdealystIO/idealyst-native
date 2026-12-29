//! `handler!(…)`: an event handler written as data.
//!
//! | Written | Runs |
//! |---|---|
//! | `remove` | passes the payload on to an event or callback |
//! | `change(checked.not())` | emits with a mapped payload |
//! | `rename(id, payload)`, `payload.0`, `payload.name` | uses the incoming payload |
//! | `save(form_id)`, `action::toast::show("Saved")` | calls a function that returns nothing |
//! | `navigate("settings")` | calls the `navigate` in scope with a route id |
//! | `open_url(url)` | opens a URL |
//! | `[save(form_id), close]` | each in order |
//!
//! The grammar is the one a declarative body uses, so what a tool can read
//! there reads the same here. It holds no logic: a handler that needs a
//! decision calls a function, or is a closure.
//!
//! **Arguments.** One is either the payload (whole, or one field of it) or a
//! value expression, never a mix. A value is turned into a `Reactive` of the
//! parameter's type while the component builds, with the coercion a
//! component prop gets, and read when the event fires. So a prop or a signal
//! is passed as it is and gives its value at that moment, and nothing
//! reactive is created inside a handler.
//!
//! **Expansion.** [`Handler::lower`] gives the bindings to make at build
//! time and the statements to run, apart, because who builds the closure
//! differs: `ui!` knows how many arguments a primitive's handler takes and
//! lets a component's prop type decide (`handler_props`), and a `handler!`
//! on its own is a plain closure ([`expand`]).

use proc_macro2::{Span, TokenStream as TokenStream2, TokenTree};
use quote::{format_ident, quote, quote_spanned, ToTokens};
use syn::parse::{Parse, ParseStream};
use syn::spanned::Spanned;
use syn::{Expr, Ident, Lit, Member, Token};

/// A parsed `handler!` argument.
pub(crate) struct Handler {
    actions: Vec<Action>,
    /// `handler!(remove)`, with no list around it: the event or callback
    /// itself.
    lone: Option<Expr>,
}

enum Action {
    /// `remove`: pass the whole payload on.
    Forward(Expr),
    /// `change(…)`, `save(…)`, `action::toast::show(…)`.
    Call { target: Expr, args: Vec<Arg> },
    Navigate { target: Expr, route: Expr },
    OpenUrl(Arg),
}

enum Arg {
    /// `payload`, or one field of it.
    Payload { span: Span, field: Option<Member> },
    Value(Expr),
}

/// A handler's two halves.
pub(crate) struct Lowered {
    /// `let`s to run while the component builds.
    pub(crate) setup: TokenStream2,
    /// Statements to run when the event fires, reading `payload`.
    pub(crate) run: TokenStream2,
    pub(crate) payload: Ident,
    pub(crate) uses_payload: bool,
}

const FORMS: &str = "a handler is an event (`remove`), a call (`change(checked.not())`, `save(id)`, \
                     `navigate(\"route\")`, `open_url(url)`) or a list of these";

impl Parse for Handler {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        if input.is_empty() {
            return Err(input.error(FORMS));
        }
        let expr: Expr = input.parse()?;
        let _: Option<Token![,]> = input.parse()?;
        if !input.is_empty() {
            return Err(input.error("several actions are a list: `handler!([save(id), close])`"));
        }
        let expr = unwrapped(expr);
        if let Expr::Array(list) = expr {
            let actions = list.elems.into_iter().map(|e| action(unwrapped(e))).collect::<syn::Result<_>>()?;
            return Ok(Handler { actions, lone: None });
        }
        let action = action(expr)?;
        let lone = match &action {
            Action::Forward(target) => Some(target.clone()),
            _ => None,
        };
        Ok(Handler { actions: vec![action], lone })
    }
}

/// `expr` without parentheses or the invisible group of a `macro_rules!`
/// fragment.
fn unwrapped(expr: Expr) -> Expr {
    match expr {
        Expr::Paren(p) => unwrapped(*p.expr),
        Expr::Group(g) => unwrapped(*g.expr),
        other => other,
    }
}

fn action(expr: Expr) -> syn::Result<Action> {
    match expr {
        Expr::Path(_) => {
            if names_payload(&expr) {
                return Err(syn::Error::new_spanned(&expr, "`payload` is what the event carries, not a handler"));
            }
            Ok(Action::Forward(expr))
        }
        Expr::Call(call) => {
            let target = unwrapped(*call.func);
            let Expr::Path(path) = &target else {
                return Err(syn::Error::new_spanned(&target, format!("only a named event or function can be called here; {FORMS}")));
            };
            let name = path.path.get_ident().map(|i| i.to_string());
            let mut args = call.args.into_iter().map(arg).collect::<syn::Result<Vec<_>>>()?;
            match name.as_deref() {
                Some("navigate") => match (args.pop(), args.is_empty()) {
                    (Some(Arg::Value(route)), true) if is_str_literal(&route) => Ok(Action::Navigate { target, route }),
                    _ => Err(syn::Error::new_spanned(
                        &target,
                        "`navigate` takes one route id written out: `navigate(\"settings\")`",
                    )),
                },
                Some("open_url") => match (args.pop(), args.is_empty()) {
                    (Some(url), true) => Ok(Action::OpenUrl(url)),
                    _ => Err(syn::Error::new_spanned(&target, "`open_url` takes one URL")),
                },
                _ => Ok(Action::Call { target, args }),
            }
        }
        Expr::MethodCall(m) if m.method == "toggle" || m.method == "set" => {
            Err(syn::Error::new_spanned(&m, format!("`.{}()` needs declarative signals (pass 2)", m.method)))
        }
        Expr::MethodCall(m) if m.method == "emit" => {
            let event = m.receiver.to_token_stream();
            Err(syn::Error::new_spanned(&m, format!("call the event itself: `{event}(…)`")))
        }
        Expr::Closure(c) => Err(syn::Error::new_spanned(
            &c,
            format!("{FORMS}, not a closure; outside a declarative component, write the closure without `handler!`"),
        )),
        Expr::Array(a) => Err(syn::Error::new_spanned(&a, "a list of actions holds no other list")),
        other => Err(syn::Error::new_spanned(&other, FORMS)),
    }
}

fn is_str_literal(expr: &Expr) -> bool {
    matches!(expr, Expr::Lit(l) if matches!(l.lit, Lit::Str(_)))
}

fn arg(expr: Expr) -> syn::Result<Arg> {
    let expr = unwrapped(expr);
    if is_payload(&expr) {
        return Ok(Arg::Payload { span: expr.span(), field: None });
    }
    if let Expr::Field(f) = &expr {
        if is_payload(&f.base) {
            return Ok(Arg::Payload { span: expr.span(), field: Some(f.member.clone()) });
        }
    }
    if names_payload(&expr) {
        return Err(syn::Error::new_spanned(
            &expr,
            "an argument is `payload`, one field of it (`payload.0`, `payload.name`), or a value expression \
             without it. To compute something from the payload, call a function with it",
        ));
    }
    if let Some(get) = find_get(&expr) {
        return Err(syn::Error::new(
            get,
            "drop `.get()`: it would read once, while the component builds. The value itself is read when \
             the event fires",
        ));
    }
    if matches!(expr, Expr::Closure(_)) {
        return Err(syn::Error::new_spanned(&expr, "an argument is a value, not a closure"));
    }
    Ok(Arg::Value(expr))
}

fn is_payload(expr: &Expr) -> bool {
    match expr {
        Expr::Path(p) => p.path.is_ident("payload"),
        Expr::Paren(p) => is_payload(&p.expr),
        Expr::Group(g) => is_payload(&g.expr),
        _ => false,
    }
}

/// Whether the variable `payload` appears anywhere in `expr`, macros'
/// arguments included. A field or method of that name is something else.
fn names_payload(expr: &Expr) -> bool {
    fn scan(tokens: TokenStream2) -> bool {
        let mut after_dot = false;
        tokens.into_iter().any(|t| {
            let hit = match &t {
                TokenTree::Ident(i) => !after_dot && i == "payload",
                TokenTree::Group(g) => scan(g.stream()),
                _ => false,
            };
            after_dot = matches!(&t, TokenTree::Punct(p) if p.as_char() == '.');
            hit
        })
    }
    scan(expr.to_token_stream())
}

/// The first `.get()` in `expr`.
fn find_get(expr: &Expr) -> Option<Span> {
    struct Finder(Option<Span>);
    impl<'ast> syn::visit::Visit<'ast> for Finder {
        fn visit_expr_method_call(&mut self, m: &'ast syn::ExprMethodCall) {
            if self.0.is_none() && m.method == "get" && m.args.is_empty() {
                self.0 = Some(m.method.span());
            }
            syn::visit::visit_expr_method_call(self, m);
        }
    }
    let mut f = Finder(None);
    syn::visit::Visit::visit_expr(&mut f, expr);
    f.0
}

impl Action {
    fn span(&self) -> Span {
        match self {
            Action::Forward(target) | Action::Call { target, .. } | Action::Navigate { target, .. } => target.span(),
            Action::OpenUrl(Arg::Payload { span, .. }) => *span,
            Action::OpenUrl(Arg::Value(value)) => value.span(),
        }
    }
}

impl Handler {
    /// The event or callback of a `handler!(remove)`, which is that value.
    pub(crate) fn lone(&self) -> Option<&Expr> {
        self.lone.as_ref()
    }

    pub(crate) fn lower(&self) -> Lowered {
        let payload = Ident::new("__idealyst_payload", Span::mixed_site());
        // Whole or by field, a payload used once is moved. Otherwise each
        // use is a clone.
        let uses = self
            .actions
            .iter()
            .map(|a| match a {
                Action::Forward(_) => 1,
                Action::Call { args, .. } => args.iter().filter(|a| matches!(a, Arg::Payload { .. })).count(),
                Action::OpenUrl(Arg::Payload { .. }) => 1,
                Action::OpenUrl(_) | Action::Navigate { .. } => 0,
            })
            .sum::<usize>();
        // A generated name placed at the code it stands for, so an error
        // about it points there and not at the whole `ui!`.
        let at = |ident: &Ident, span: Span| {
            let mut ident = ident.clone();
            ident.set_span(Span::mixed_site().located_at(span));
            ident
        };
        let read = |span: Span, field: &Option<Member>| {
            let payload = at(&payload, span);
            // One hygiene per expression: rustc blames the whole macro call
            // for one whose tokens mix two.
            let span = payload.span();
            let place = match field {
                Some(m) => quote_spanned! {span=> #payload.#m },
                None => quote_spanned! {span=> #payload },
            };
            if uses > 1 {
                quote_spanned! {span=> ::core::clone::Clone::clone(&#place) }
            } else {
                place
            }
        };

        let mut setup = TokenStream2::new();
        let mut run = TokenStream2::new();
        for (i, action) in self.actions.iter().enumerate() {
            let target_var = format_ident!("__idealyst_target{}", i, span = Span::mixed_site().located_at(action.span()));
            match action {
                Action::Forward(target) => {
                    let whole = read(target.span(), &None);
                    setup.extend(quote_spanned! {target_var.span()=> let #target_var = ::core::clone::Clone::clone(&#target); });
                    run.extend(quote_spanned! {target_var.span()=>
                        ::runtime_vocabulary::event::__Forward::__forward(&#target_var, #whole);
                    });
                }
                Action::Call { target, args } => {
                    let sig = format_ident!("__idealyst_sig{}", i, span = target_var.span());
                    let holes = args.iter().map(|_| quote!(_,));
                    setup.extend(quote_spanned! {target_var.span()=> let #target_var = ::core::clone::Clone::clone(&#target); });
                    // The target's parameter types, which each value is
                    // coerced to.
                    setup.extend(quote_spanned! {target_var.span()=>
                        #[allow(unused_variables)]
                        let #sig = ::runtime_vocabulary::event::__call_sig::<_, (#(#holes)*)>(&#target_var);
                    });
                    let mut passed = Vec::new();
                    for (j, arg) in args.iter().enumerate() {
                        passed.push(match arg {
                            Arg::Payload { span, field } => read(*span, field),
                            Arg::Value(value) => {
                                let var = format_ident!("__idealyst_arg{}_{}", i, j, span = at(&sig, value.span()).span());
                                let method = format_ident!("__arg{}", j, span = value.span());
                                let value = crate::float_lit::coerce_prop_value(value);
                                let sig = at(&sig, var.span());
                                setup.extend(quote_spanned! {var.span()=> let #var = #sig.#method(#value); });
                                quote_spanned! {var.span()=> #var.get_untracked() }
                            }
                        });
                    }
                    run.extend(quote_spanned! {target_var.span()=>
                        ::runtime_vocabulary::event::__CallTarget::__call(&#target_var, (#(#passed,)*));
                    });
                }
                Action::Navigate { target, route } => run.extend(quote! { #target(#route); }),
                Action::OpenUrl(url) => {
                    let url = match url {
                        Arg::Payload { span, field } => read(*span, field),
                        Arg::Value(value) => {
                            let var = format_ident!("__idealyst_url{}", i, span = Span::mixed_site());
                            let value = crate::float_lit::coerce_prop_value(value);
                            setup.extend(quote! {
                                let #var: ::runtime_core::Reactive<::std::string::String> = #value;
                            });
                            quote! { #var.get_untracked() }
                        }
                    };
                    run.extend(quote! {
                        ::runtime_core::open_url(::core::convert::AsRef::<str>::as_ref(&#url));
                    });
                }
            }
        }
        Lowered { setup, run, payload, uses_payload: uses > 0 }
    }
}

/// The handler a prop's value is written as, or `None` when it is not a
/// `handler!` call.
pub(crate) fn of_value(value: &Expr) -> Option<syn::Result<Handler>> {
    match value {
        Expr::Macro(m) if runtime_macros_declarative::action::is_framework_handler(&m.mac.path) => {
            Some(syn::parse2(m.mac.tokens.clone()))
        }
        Expr::Paren(p) => of_value(&p.expr),
        Expr::Group(g) => of_value(&g.expr),
        _ => None,
    }
}

/// `handler!` outside `ui!`: a closure that takes the payload whole, or
/// takes nothing when no action uses it.
pub(crate) fn expand(input: TokenStream2) -> TokenStream2 {
    let handler: Handler = match syn::parse2(input) {
        Ok(h) => h,
        Err(e) => return e.to_compile_error(),
    };
    if let Some(target) = handler.lone() {
        return quote! { #target };
    }
    let Lowered { setup, run, payload, uses_payload } = handler.lower();
    let args = if uses_payload { quote!(#payload) } else { quote!() };
    quote! {{ #setup move |#args| { #run } }}
}

#[cfg(test)]
mod tests {
    use super::*;

    fn squash(src: &str) -> String {
        let handler: Handler = syn::parse_str(src).unwrap();
        let l = handler.lower();
        let (setup, run) = (l.setup, l.run);
        quote!(#setup => #run).to_string().chars().filter(|c| !c.is_whitespace()).collect()
    }

    fn refusal(src: &str) -> String {
        syn::parse_str::<Handler>(src).err().expect(src).to_string()
    }

    /// A value is coerced and stored at build, and only read in the handler.
    #[test]
    fn a_value_argument_is_made_at_build_and_read_when_fired() {
        let out = squash("change(checked.not())");
        let (setup, run) = out.split_once("=>").unwrap();
        assert!(setup.contains(".__arg0((checked.not()).into())"), "{setup}");
        assert!(!run.contains("checked"), "{run}");
        assert!(run.contains("__idealyst_arg0_0.get_untracked()"), "{run}");
    }

    #[test]
    fn a_payload_used_once_is_moved_and_otherwise_cloned() {
        assert!(!squash("rename(id, payload)").split_once("=>").unwrap().1.contains("clone"));
        let twice = squash("moved(payload.1, payload.0)");
        assert!(twice.contains("Clone::clone(&__idealyst_payload.1)"), "{twice}");
        assert!(twice.contains("Clone::clone(&__idealyst_payload.0)"), "{twice}");
    }

    /// The state actions' spellings are reserved, never read as a function.
    #[test]
    fn state_actions_wait_for_pass_2() {
        assert!(refusal("open.toggle()").contains("needs declarative signals (pass 2)"));
        assert!(refusal("query.set(payload)").contains("needs declarative signals (pass 2)"));
        assert!(refusal("[close, open.toggle()]").contains("pass 2"));
    }

    #[test]
    fn what_is_not_data_is_refused() {
        for (src, says) in [
            ("|v| change(v)", "not a closure"),
            ("change(payload + 1)", "without it"),
            ("change(payload.a.b)", "one field of it"),
            ("change(format!(\"{}\", payload))", "without it"),
            ("change(checked.get())", "drop `.get()`"),
            ("change.emit(true)", "call the event itself"),
            ("[a, [b]]", "no other list"),
            ("navigate(route)", "written out"),
            ("navigate(\"a\", \"b\")", "written out"),
            ("a, b", "are a list"),
            ("payload", "not a handler"),
            ("if a { b } else { c }", "a handler is an event"),
            ("", "a handler is an event"),
        ] {
            let got = refusal(src);
            assert!(got.contains(says), "`{src}`: {got}");
        }
    }

    /// A field or method named `payload` is not the event's.
    #[test]
    fn a_field_named_payload_is_a_value() {
        assert!(squash("save(job.payload)").contains("__arg0((job.payload).into())"));
    }
}
