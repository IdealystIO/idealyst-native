//! Event props to actions (§5.7, §5.13, §9.4 "Events").
//!
//! With `change: Event<bool>`, `rename: Event<(String, String)>` and
//! `remove: Event<()>`, bound as `on_change`, `on_rename` and `on_remove`:
//!
//! | Rust | JSON |
//! |---|---|
//! | `on_click = remove` | `{"emit": "on_remove"}`, the payload passed through |
//! | `on_click = change(checked.not())` | `{"emit": "on_change", "args": [{"not": {"prop": "checked"}}]}` |
//! | `on_change = rename(id, payload)` | `"args": [{"prop": "id"}, {"arg": 0}]` |
//! | `payload.1` (a tuple's field), `payload.id` (a record's) | `{"arg": 1}`, `{"arg": 0, "field": "id"}` |
//! | `navigate("settings")` | `{"navigate": "settings"}` |
//! | `open_url(url)` | `{"open_url": {"prop": "url"}}` |
//! | `action::toast::show(m)` | `{"action": "toast.show", "args": […]}`, listed in `uses` |
//! | `save_profile(id)`, `actions::save_profile(id)` | `{"call": "save_profile", "args": […]}`, the path as spelled |
//! | `[save_profile(id), remove]` | a list, run in order |
//! | `move \|v\| on_change(v)` | the same as `on_change(payload)` |
//! | `move \|\| {}`, `[]` | `[]`, no action |
//!
//! These are `handler!`'s forms, which `#[component(declarative)]` wraps
//! around each event value ([`wrap_handlers`]), plus the closure that makes
//! one call, which older components write. A callback prop
//! (`on_change: Rc<dyn Fn(bool)>`) is named and called as an event is.
//!
//! A registered action's name is its path after `action::` with `::` read as
//! `.` (`action::toast::show`), or, for a one-segment name, the first `_`
//! read as `.` (`action::toast_show`).
//!
//! A called function is recorded for the `#[declarative_fn]` check
//! ([`crate::FnUse`]). Setting state (`open.toggle()`, `query.set(payload)`)
//! waits for pass 2 and is refused as `needs_signals` (D-56). A handler that
//! takes a borrowed payload (`|e: &KeyEvent|`), returns a value or holds any
//! other code is refused.

use proc_macro2::{Delimiter, Group, Ident, TokenStream, TokenTree};
use serde_json::{json, Map, Value as Json};
use syn::spanned::Spanned;
use syn::{Expr, Pat, Stmt};

use crate::body::{Cx, PropRole, Scope};
use crate::value::{self, tokens, Mode};
use crate::ReasonKind;

const FORMS: &str = "a handler is an event (`remove`), a call (`change(checked.not())`, `save(id)`, \
                     `navigate(\"route\")`, `open_url(url)`) or a list of these";

/// Added where a value sits in an `on_*` prop: a data prop named that way
/// is read as an event, which the message alone wouldn't say.
const DATA_HINT: &str = "an `on_` prop is read as an event's handler, so a data prop can't be named that way: rename it";

/// Lower the value given to an event prop.
pub fn lower_event(expr: &Expr, scope: &Scope, cx: &mut Cx, at: &str) -> Option<Json> {
    match expr {
        Expr::Paren(p) => lower_event(&p.expr, scope, cx, at),
        Expr::Group(g) => lower_event(&g.expr, scope, cx, at),
        Expr::Closure(c) => closure(c, scope, cx, at),
        Expr::Array(list) => {
            let actions: Vec<Option<Json>> = list.elems.iter().map(|e| action(e, scope, cx, at)).collect();
            Some(Json::Array(actions.into_iter().collect::<Option<_>>()?))
        }
        // `handler!(…)` written out is what the macro would add.
        Expr::Macro(m) if is_framework_handler(&m.mac.path) => {
            match m.mac.parse_body::<Expr>() {
                Ok(e) if !matches!(e, Expr::Closure(_) | Expr::Macro(_)) => lower_event(&e, scope, cx, at),
                _ => {
                    cx.refuse(at, ReasonKind::CodeExpression, FORMS, m.span());
                    None
                }
            }
        }
        other => action(other, scope, cx, at),
    }
}

/// Whether a macro path written inside `ui!` / `jsx!` names the framework's
/// `handler!`: the bare name, or a path the framework exports it by. An app's
/// own macro of the same name under its own path (`my::handler!`) is an
/// ordinary expression, so matching on the last segment alone would take it
/// over.
pub fn is_framework_handler(path: &syn::Path) -> bool {
    const PATHS: [&[&str]; 5] = [
        &["handler"],
        &["runtime_macros", "handler"],
        &["runtime_core", "handler"],
        &["idealyst", "handler"],
        &["idealyst", "runtime_core", "handler"],
    ];
    PATHS.iter().any(|p| path.segments.len() == p.len() && path.segments.iter().zip(*p).all(|(s, name)| s.ident == name))
}

/// One action, as `handler!` spells it.
fn action(expr: &Expr, scope: &Scope, cx: &mut Cx, at: &str) -> Option<Json> {
    match expr {
        Expr::Paren(p) => action(&p.expr, scope, cx, at),
        Expr::Group(g) => action(&g.expr, scope, cx, at),
        Expr::Path(p) => {
            let Some(name) = p.path.get_ident().map(|i| i.to_string()) else {
                return uncalled(&tokens(&p.path), expr, cx, at);
            };
            if let Some((event, _)) = event_named(&name, scope, cx) {
                return Some(emit(&event, Vec::new()));
            }
            if name == "payload" {
                cx.refuse(at, ReasonKind::CodeExpression, "`payload` is what the event carries, not a handler", p.span());
                None
            } else if names_value(&name, scope, cx) {
                cx.refuse(at, ReasonKind::CodeExpression, format!("`{name}` is a value, not a handler; {DATA_HINT}"), p.span());
                None
            } else {
                uncalled(&name, expr, cx, at)
            }
        }
        Expr::Call(_) | Expr::MethodCall(_) => one_call(expr, scope, cx, at, true),
        Expr::Array(_) => {
            cx.refuse(at, ReasonKind::CodeExpression, "a list of actions holds no other list", expr.span());
            None
        }
        Expr::Closure(_) => {
            cx.refuse(at, ReasonKind::CodeExpression, format!("a closure in a list of actions; {FORMS}"), expr.span());
            None
        }
        other => {
            cx.refuse(at, ReasonKind::CodeExpression, format!("the handler `{}`; {FORMS}. {DATA_HINT}", tokens(other)), other.span());
            None
        }
    }
}

/// A function named without a call. Only an event is passed on by name: what
/// a function should be given has to be written.
fn uncalled(name: &str, expr: &Expr, cx: &mut Cx, at: &str) -> Option<Json> {
    cx.refuse(
        at,
        ReasonKind::CodeExpression,
        format!("`{name}` is not an event prop; write a function's call: `{name}()`, `{name}(payload)`"),
        expr.span(),
    );
    None
}

/// The event prop the name `name` means here, as the definition names it,
/// with how many arguments it takes. `if let Some(remove) = on_remove`
/// names one through its alias.
fn event_named(name: &str, scope: &Scope, cx: &Cx) -> Option<(String, usize)> {
    if scope.args.contains_key(name) || scope.items.iter().any(|i| i == name) {
        return None;
    }
    let prop = match scope.aliases.get(name) {
        Some(alias) => {
            let json = alias.json.get("prop")?.as_str()?;
            cx.props.keys().find(|k| cx.json_name(k) == json)?.clone()
        }
        None => name.to_string(),
    };
    match cx.props.get(&prop) {
        Some(PropRole::Event { arity }) => Some((cx.json_name(&prop).to_string(), *arity)),
        _ => None,
    }
}

/// Whether `name` is a prop, a `let`, a loop item or a closure's argument.
fn names_value(name: &str, scope: &Scope, cx: &Cx) -> bool {
    cx.props.contains_key(name)
        || cx.lets.contains_key(name)
        || scope.items.iter().any(|i| i == name)
        || scope.aliases.contains_key(name)
        || scope.slot_aliases.contains_key(name)
        || scope.args.contains_key(name)
}

fn emit(event: &str, args: Vec<Json>) -> Json {
    with_args("emit", event, args)
}

fn with_args(form: &str, target: &str, args: Vec<Json>) -> Json {
    let mut o = Map::new();
    o.insert(form.into(), target.into());
    if !args.is_empty() {
        o.insert("args".into(), Json::Array(args));
    }
    Json::Object(o)
}

fn closure(c: &syn::ExprClosure, scope: &Scope, cx: &mut Cx, at: &str) -> Option<Json> {
    if let syn::ReturnType::Type(_, ty) = &c.output {
        cx.refuse(at, ReasonKind::EventReturnsValue, "a handler that returns a value, which an action can't answer", ty.span());
        return None;
    }
    if value::returns_elements(&c.body) {
        cx.refuse(at, ReasonKind::ClosureChild, "a closure that returns elements; write them in the `ui!` body", c.or1_token.span());
        return None;
    }
    let mut inner = scope.clone();
    for (i, input) in c.inputs.iter().enumerate() {
        let (pat, ty) = match input {
            Pat::Type(pt) => (&*pt.pat, Some(&*pt.ty)),
            other => (other, None),
        };
        if let Some(syn::Type::Reference(r)) = ty {
            cx.refuse(at, ReasonKind::BorrowedEvent, "takes a borrowed event payload, which is not data", r.span());
            return None;
        }
        match pat {
            Pat::Ident(pi) if pi.subpat.is_none() => {
                inner.args.insert(pi.ident.to_string(), i);
            }
            Pat::Wild(_) => {}
            other => {
                cx.refuse(at, ReasonKind::BorrowedEvent, "destructures its event payload, which is not data", other.span());
                return None;
            }
        }
    }
    let call = match &*c.body {
        Expr::Block(b) => match b.block.stmts.as_slice() {
            [] => return Some(Json::Array(vec![])),
            [Stmt::Expr(e, _)] => e,
            _ => {
                cx.refuse(
                    at,
                    ReasonKind::CodeExpression,
                    "a closure that makes more than one call; write the calls as a list: `[save(id), close]`",
                    b.span(),
                );
                return None;
            }
        },
        other => other,
    };
    one_call(call, &inner, cx, at, false)
}

/// The one call an action or a closure's body is. `data` is whether it is
/// written as `handler!` takes it, where `payload` is what the event
/// carries; in a closure its arguments are.
fn one_call(e: &Expr, scope: &Scope, cx: &mut Cx, at: &str, data: bool) -> Option<Json> {
    if let Expr::MethodCall(m) = e {
        let method = m.method.to_string();
        let message = match method.as_str() {
            "toggle" | "set" => {
                cx.refuse(
                    at,
                    ReasonKind::NeedsSignals,
                    format!("`.{method}()` sets state, which needs declarative signals (pass 2)"),
                    e.span(),
                );
                return None;
            }
            "emit" => format!("call the event itself: `{}(…)`", tokens(&m.receiver)),
            _ => format!("the handler calls the method `.{method}()`, which is code; {FORMS}"),
        };
        cx.refuse(at, ReasonKind::CodeExpression, message, e.span());
        return None;
    }
    let Expr::Call(call) = e else {
        cx.refuse(at, ReasonKind::CodeExpression, format!("the handler body `{}`; {FORMS}", tokens(e)), e.span());
        return None;
    };
    let Expr::Path(fp) = &*call.func else {
        cx.refuse(at, ReasonKind::CodeExpression, "a handler that calls a computed function", call.func.span());
        return None;
    };
    if fp.qself.is_some() || fp.path.segments.iter().any(|s| !s.arguments.is_empty()) {
        cx.refuse(at, ReasonKind::CodeExpression, format!("`{}` names Rust types; a definition calls a function by its path", tokens(fp)), fp.span());
        return None;
    }
    let segs: Vec<String> = fp.path.segments.iter().map(|s| s.ident.to_string()).collect();
    let args = |cx: &mut Cx| -> Option<Vec<Json>> {
        let lowered: Vec<Option<Json>> = call.args.iter().map(|a| argument(a, scope, cx, at, data)).collect();
        lowered.into_iter().collect()
    };
    let event = match segs.as_slice() {
        [name] => event_named(name, scope, cx),
        _ => None,
    };
    if let Some((event, arity)) = event {
        // A tuple payload given whole is the payload passed through.
        if data && arity > 1 && call.args.len() == 1 && is_payload(&call.args[0]) {
            return Some(emit(&event, Vec::new()));
        }
        if call.args.len() != arity {
            let takes = match arity {
                0 => "nothing".to_string(),
                1 => "one value".to_string(),
                n => format!("{n} values"),
            };
            cx.refuse(
                at,
                ReasonKind::CodeExpression,
                format!("`{}` carries {takes}, and is called with {}", segs[0], call.args.len()),
                e.span(),
            );
            return None;
        }
        return Some(emit(&event, args(cx)?));
    }
    match segs.as_slice() {
        [name] if name == "navigate" => match call.args.first() {
            Some(Expr::Lit(syn::ExprLit { lit: syn::Lit::Str(s), .. })) if call.args.len() == 1 => {
                Some(json!({ "navigate": s.value() }))
            }
            _ => {
                cx.refuse(at, ReasonKind::CodeExpression, "`navigate` takes one route id literal (or \"back\")", call.span());
                None
            }
        },
        [name] if name == "open_url" && call.args.len() == 1 => {
            Some(json!({ "open_url": argument(&call.args[0], scope, cx, at, data)? }))
        }
        [first, rest @ ..] if first == "action" && !rest.is_empty() => {
            let name = if rest.len() == 1 { rest[0].replacen('_', ".", 1) } else { rest.join(".") };
            if !cx.uses.contains(&name) {
                cx.uses.push(name.clone());
            }
            cx.calls_fn(&name, &fp.path);
            Some(with_args("action", &name, args(cx)?))
        }
        [name] if name == "payload" || names_value(name, scope, cx) => {
            cx.refuse(at, ReasonKind::CodeExpression, format!("the handler calls `{name}`, which is a value; {FORMS}"), fp.span());
            None
        }
        path => {
            let path = path.join("::");
            cx.calls_fn(&path, &fp.path);
            Some(with_args("call", &path, args(cx)?))
        }
    }
}

/// An argument of a handler's call: the payload, one field of it, or a value
/// expression without it.
fn argument(e: &Expr, scope: &Scope, cx: &mut Cx, at: &str, data: bool) -> Option<Json> {
    if data {
        if is_payload(e) {
            return Some(json!({ "arg": 0 }));
        }
        match e {
            Expr::Paren(p) => return argument(&p.expr, scope, cx, at, data),
            Expr::Group(g) => return argument(&g.expr, scope, cx, at, data),
            Expr::Field(f) if is_payload(&f.base) => {
                return Some(match &f.member {
                    syn::Member::Unnamed(i) => json!({ "arg": i.index }),
                    syn::Member::Named(field) => json!({ "arg": 0, "field": field.to_string() }),
                });
            }
            _ => {}
        }
        if names_payload(e) {
            cx.refuse(
                at,
                ReasonKind::CodeExpression,
                "an argument is `payload`, one field of it (`payload.0`, `payload.name`), or a value expression \
                 without it. To compute something from the payload, call a function with it",
                e.span(),
            );
            return None;
        }
    }
    value::lower(e, scope, cx, at, Mode::Value)
}

fn is_payload(e: &Expr) -> bool {
    match e {
        Expr::Path(p) => p.path.is_ident("payload"),
        Expr::Paren(p) => is_payload(&p.expr),
        Expr::Group(g) => is_payload(&g.expr),
        _ => false,
    }
}

/// Whether the variable `payload` appears in `e`. A field or a method of
/// that name is something else.
fn names_payload(e: &Expr) -> bool {
    fn scan(ts: TokenStream) -> bool {
        let mut after_dot = false;
        ts.into_iter().any(|t| {
            let hit = match &t {
                TokenTree::Ident(i) => !after_dot && i == "payload",
                TokenTree::Group(g) => scan(g.stream()),
                _ => false,
            };
            after_dot = matches!(&t, TokenTree::Punct(p) if p.as_char() == '.');
            hit
        })
    }
    scan(quote::ToTokens::to_token_stream(e))
}

/// Put `handler!(…)` around each event value in the `ui!` calls of a body
/// that lowers: `on_click = change(checked.not())` is a call as Rust reads
/// it, and a handler only once wrapped (D-46). A closure is Rust already and
/// stays, as does a `handler!` the author wrote.
///
/// The rewrite is on tokens, so spans and everything around the values are
/// the author's. It finds the values by shape, `on_…= value` in a node's
/// parentheses, which in a body that lowers is always an event's.
pub fn wrap_handlers(block: &mut syn::Block) {
    struct Wrap;
    impl syn::visit_mut::VisitMut for Wrap {
        fn visit_macro_mut(&mut self, m: &mut syn::Macro) {
            if m.path.segments.last().is_some_and(|s| s.ident == "ui") {
                m.tokens = wrap_groups(std::mem::take(&mut m.tokens));
            }
        }
    }
    syn::visit_mut::VisitMut::visit_block_mut(&mut Wrap, block);
}

/// `ts` with every parenthesised prop list in it wrapped.
fn wrap_groups(ts: TokenStream) -> TokenStream {
    ts.into_iter()
        .map(|tt| match tt {
            TokenTree::Group(g) => {
                let inner = wrap_groups(g.stream());
                let inner = if g.delimiter() == Delimiter::Parenthesis { wrap_props(inner) } else { inner };
                let mut out = Group::new(g.delimiter(), inner);
                out.set_span(g.span());
                TokenTree::Group(out)
            }
            other => other,
        })
        .collect()
}

/// One prop list, split at its commas.
fn wrap_props(ts: TokenStream) -> TokenStream {
    let is = |t: Option<&TokenTree>, c: char| matches!(t, Some(TokenTree::Punct(p)) if p.as_char() == c);
    let tts: Vec<TokenTree> = ts.into_iter().collect();
    let mut out: Vec<TokenTree> = Vec::with_capacity(tts.len());
    for part in tts.split_inclusive(|t| is(Some(t), ',')) {
        let (part, comma) = match part.split_last() {
            Some((last, rest)) if is(Some(last), ',') => (rest, Some(last.clone())),
            _ => (part, None),
        };
        let event = matches!(part.first(), Some(TokenTree::Ident(i)) if i.to_string().starts_with("on_"));
        let assigned = is(part.get(1), '=') && !is(part.get(2), '=') && part.len() > 2;
        if event && assigned {
            let value: TokenStream = part[2..].iter().cloned().collect();
            out.extend(part[..2].iter().cloned());
            out.extend(wrapped(value));
        } else {
            out.extend(part.iter().cloned());
        }
        out.extend(comma);
    }
    out.into_iter().collect()
}

fn wrapped(value: TokenStream) -> TokenStream {
    fn stays(e: &Expr) -> bool {
        match e {
            Expr::Closure(_) | Expr::Macro(_) => true,
            Expr::Paren(p) => stays(&p.expr),
            Expr::Group(g) => stays(&g.expr),
            _ => false,
        }
    }
    match syn::parse2::<Expr>(value.clone()) {
        Ok(e) if !stays(&e) => {
            let handler = Ident::new("handler", e.span());
            quote::quote_spanned! { e.span() => #handler!(#value) }
        }
        _ => value,
    }
}
