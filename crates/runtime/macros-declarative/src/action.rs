//! Event props to actions (§5.7, §9.4 "Events").
//!
//! | Rust | JSON |
//! |---|---|
//! | `on_click = on_remove` (an event prop) | `{"emit": "on_remove"}`, its arguments passed through |
//! | `move \|\| on_change(!checked)` | `{"emit": "on_change", "args": [{"not": {"prop": "checked"}}]}` |
//! | `move \|v\| on_change(v)` | `"args": [{"arg": 0}]` |
//! | `move \|\| navigate("settings")` | `{"navigate": "settings"}` |
//! | `move \|\| open_url(url)` | `{"open_url": {"prop": "url"}}` |
//! | `move \|\| action::toast_show(m)` | `{"action": "toast.show", "args": […]}`, listed in `uses` |
//! | `move \|\| save_profile()` (a hand-written fn) | `{"slot_fn": "save_profile"}` |
//! | `move \|\| {}` | `[]`, no action |
//!
//! A handler is one call. A registered action's name is its path after
//! `action::` with `::` read as `.` (`action::toast::show`), or, for a
//! one-segment name, the first `_` read as `.` (`action::toast_show`).
//! A handler that takes a borrowed payload (`|e: &KeyEvent|`), returns a
//! value or does more than one call is refused.

use serde_json::{json, Map, Value as Json};
use syn::spanned::Spanned;
use syn::{Expr, Pat, Stmt};

use crate::body::{Cx, PropRole, Scope};
use crate::value::{self, tokens, Mode};
use crate::ReasonKind;

/// Lower the value given to an event prop.
pub fn lower_event(expr: &Expr, scope: &Scope, cx: &mut Cx, at: &str) -> Option<Json> {
    match expr {
        Expr::Paren(p) => lower_event(&p.expr, scope, cx, at),
        Expr::Path(p) if p.path.get_ident().is_some() => {
            let name = p.path.get_ident().map(|i| i.to_string()).unwrap_or_default();
            match cx.props.get(&name) {
                Some(PropRole::Event { arity }) => {
                    let args: Vec<Json> = (0..*arity).map(|i| json!({ "arg": i })).collect();
                    Some(emit(&name, args))
                }
                Some(_) => {
                    cx.refuse(at, ReasonKind::CodeExpression, format!("`{name}` is not an event prop, so it can't handle an event"), p.span());
                    None
                }
                None if cx.lets.contains_key(&name) || scope.items.contains(&name) => {
                    cx.refuse(at, ReasonKind::CodeExpression, format!("`{name}` is a value, not a handler"), p.span());
                    None
                }
                None => Some(json!({ "slot_fn": name })),
            }
        }
        Expr::Closure(c) => closure(c, scope, cx, at),
        other => {
            cx.refuse(
                at,
                ReasonKind::CodeExpression,
                format!("the handler `{}`; a handler is an event prop or a one-call closure", tokens(other)),
                other.span(),
            );
            None
        }
    }
}

fn emit(event: &str, args: Vec<Json>) -> Json {
    let mut o = Map::new();
    o.insert("emit".into(), event.into());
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
                cx.refuse(at, ReasonKind::CodeExpression, "a handler that does more than one call", b.span());
                return None;
            }
        },
        other => other,
    };
    one_call(call, &inner, cx, at)
}

fn one_call(e: &Expr, scope: &Scope, cx: &mut Cx, at: &str) -> Option<Json> {
    let Expr::Call(call) = e else {
        cx.refuse(
            at,
            ReasonKind::CodeExpression,
            format!("the handler body `{}`; a handler is one call (`move || on_change(…)`)", tokens(e)),
            e.span(),
        );
        return None;
    };
    let Expr::Path(fp) = &*call.func else {
        cx.refuse(at, ReasonKind::CodeExpression, "a handler that calls a computed function", call.func.span());
        return None;
    };
    let segs: Vec<String> = fp.path.segments.iter().map(|s| s.ident.to_string()).collect();
    let args = |cx: &mut Cx| -> Option<Vec<Json>> {
        let lowered: Vec<Option<Json>> = call.args.iter().map(|a| value::lower(a, scope, cx, at, Mode::Value)).collect();
        lowered.into_iter().collect()
    };
    match segs.as_slice() {
        [name] if matches!(cx.props.get(name), Some(PropRole::Event { .. })) => {
            let name = name.clone();
            Some(emit(&name, args(cx)?))
        }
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
            Some(json!({ "open_url": value::lower(&call.args[0], scope, cx, at, Mode::Value)? }))
        }
        [first, rest @ ..] if first == "action" && !rest.is_empty() => {
            let name = if rest.len() == 1 { rest[0].replacen('_', ".", 1) } else { rest.join(".") };
            if !cx.uses.contains(&name) {
                cx.uses.push(name.clone());
            }
            let mut o = Map::new();
            o.insert("action".into(), name.into());
            let a = args(cx)?;
            if !a.is_empty() {
                o.insert("args".into(), Json::Array(a));
            }
            Some(Json::Object(o))
        }
        [name] if !cx.props.contains_key(name) && !cx.lets.contains_key(name) && !scope.args.contains_key(name) => {
            let name = name.clone();
            let mut o = Map::new();
            o.insert("slot_fn".into(), name.into());
            let a = args(cx)?;
            if !a.is_empty() {
                o.insert("args".into(), Json::Array(a));
            }
            Some(Json::Object(o))
        }
        _ => {
            cx.refuse(
                at,
                ReasonKind::CodeExpression,
                format!("the handler calls `{}`, which is not an event prop, `navigate`, `open_url`, an `action::` or a hand-written fn", tokens(&fp.path)),
                fp.span(),
            );
            None
        }
    }
}
