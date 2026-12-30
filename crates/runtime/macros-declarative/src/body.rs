//! The fn body: pure `let`s, then one `ui!` call, lowered to body nodes
//! (§5.5, §9.2, §9.4 "Body").
//!
//! | `ui!` | JSON |
//! |---|---|
//! | `view(…) { … }` | `{"id", "c": "view", "props", "children"}` |
//! | `Badge(…) { … }` | `{"id", "c": "Badge", "props", "slots", "children"}` |
//! | `text { label }`, `text { "Hi {name}" }` | `"content"`: the value, or a template |
//! | `text { "Tab {tab.label}" }` in a `for tab in tabs` | `{"template": ["Tab ", {"item": "tab", "field": "label"}]}` |
//! | `children`, a slot prop | `{"id", "slot": "children"}` |
//! | `if c { … } else { … }` | `{"id", "if", "then", "else"}` |
//! | `if let Some(x) = opt { … }` | `{"id", "if": {"is_set": opt}, "then"}`, `x` read as `opt` |
//! | `if remove.is_set() { … }` (an event) | `{"id", "if": {"is_set": {"prop": "on_remove"}}, "then"}` |
//! | `match size { Size::Sm => … , _ => … }` | `{"id", "match", "arms": {"sm": …, "_": …}}` (arms by choice key) |
//! | `for tab in tabs, key = tab.id { … }` | `{"id", "for", "as", "key", "body"}` |
//!
//! A component prop given a `ui! { … }` value fills that named slot:
//! `Card(header = ui! { text { "Hi" } })` → `"slots": {"header": [...]}`.
//!
//! Node ids come from one preorder walk of the body (`n0`, `n1`, …), so
//! they are stable for unchanged source (§5.1). The format's node ids are
//! per file, so ids from the walk are as good as `ui!`'s own element
//! numbers and also cover `if`, `match`, `for` and slot nodes.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use proc_macro2::Span;
use runtime_macros_parse::{MatchArm, Prop, Ui, UiNode};
use serde_json::{json, Map, Value as Json};
use syn::spanned::Spanned;
use syn::{Expr, Pat, Stmt};

use crate::value::{self, tokens, Mode, Val};
use crate::{action, not_data, sheet, ChoiceUse, FnUse, Reason, ReasonKind};

/// What a prop is to the body.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PropRole {
    Value,
    /// An `Element` placed with `{"slot": name}`.
    Slot,
    Children,
    /// An event prop, called with this many arguments.
    Event { arity: usize },
}

/// The lowering's state for one component.
pub struct Cx {
    pub component: String,
    /// By parameter name. An event's parameter is not its name in the
    /// definition ([`Cx::json_name`]).
    pub props: BTreeMap<String, PropRole>,
    /// What the definition calls each prop whose parameter has another
    /// name: `change: Event<bool>` is `on_change`.
    pub renamed: BTreeMap<String, String>,
    /// The props that are `Reactive` handles in the body (`props`' module
    /// docs), which only combinators may build an expression from.
    pub handles: BTreeSet<String>,
    /// Each pure `let`'s lowered value; `None` for one already refused.
    pub lets: HashMap<String, Option<Val>>,
    /// The type name of a `let` whose source says it (`sheet::type_of`),
    /// for `.set(v)` style bindings.
    pub let_types: HashMap<String, String>,
    pub reasons: Vec<Reason>,
    /// Registered actions the body calls (`toast.show`), in first-use order.
    pub uses: Vec<String>,
    /// Functions the body's handlers call, each once.
    pub calls: Vec<FnUse>,
    pub choice_types: Vec<ChoiceUse>,
    pub record_types: Vec<String>,
    /// Whether the component declares its `styles` parameter
    /// (`#[prop(static)] styles: BadgeSlotStyles`), which every binding of
    /// an own slot then applies (`sheet`'s module docs).
    pub styles: bool,
    /// The styles types the body's style bindings name (`BadgeStyles`).
    pub style_types: Vec<syn::Path>,
    next_id: u32,
}

impl Cx {
    pub fn new(component: &str) -> Cx {
        Cx {
            component: component.to_string(),
            props: BTreeMap::new(),
            renamed: BTreeMap::new(),
            handles: BTreeSet::new(),
            lets: HashMap::new(),
            let_types: HashMap::new(),
            reasons: Vec::new(),
            uses: Vec::new(),
            calls: Vec::new(),
            choice_types: Vec::new(),
            record_types: Vec::new(),
            styles: false,
            style_types: Vec::new(),
            next_id: 0,
        }
    }

    pub fn refuse(&mut self, at: &str, kind: ReasonKind, message: impl Into<String>, span: Span) {
        self.reasons.push(Reason::new(at, kind, message, span));
    }

    /// The name the definition gives the prop whose parameter is `param`.
    pub fn json_name<'a>(&'a self, param: &'a str) -> &'a str {
        self.renamed.get(param).map_or(param, String::as_str)
    }

    /// Record a call to the function at `path`, which the definition writes
    /// as `name`.
    pub fn calls_fn(&mut self, name: &str, path: &syn::Path) {
        if !self.calls.iter().any(|c| c.name == name) {
            self.calls.push(FnUse { name: name.to_string(), path: path.clone() });
        }
    }

    /// Whether `name` in `scope` is the `styles` parameter, and nothing the
    /// body bound over it.
    pub fn is_styles(&self, name: &str, scope: &Scope) -> bool {
        self.styles && name == crate::props::STYLES_PARAM && !self.lets.contains_key(name) && !scope.binds(name)
    }

    fn id(&mut self) -> String {
        let id = format!("n{}", self.next_id);
        self.next_id += 1;
        id
    }
}

/// Names in scope inside the `ui!` body besides props and `let`s.
#[derive(Clone, Default)]
pub struct Scope {
    /// Loop items (`for tab in …`).
    pub items: Vec<String>,
    /// `if let Some(x) = e`: `x` reads `e`, and is a handle when `e` is.
    pub aliases: HashMap<String, Val>,
    /// `if let Some(x) = slot`: `x` places the slot.
    pub slot_aliases: HashMap<String, String>,
    /// A handler closure's parameters, by position.
    pub args: HashMap<String, usize>,
}

impl Scope {
    fn binds(&self, name: &str) -> bool {
        self.items.iter().any(|i| i == name)
            || self.aliases.contains_key(name)
            || self.slot_aliases.contains_key(name)
            || self.args.contains_key(name)
    }
}

/// Lower the fn body. Refusals go into `cx`.
pub fn lower_block(block: &syn::Block, cx: &mut Cx) -> Vec<Json> {
    let mut out = None;
    let last = block.stmts.len().saturating_sub(1);
    for (i, stmt) in block.stmts.iter().enumerate() {
        let tail = i == last;
        match stmt {
            Stmt::Local(local) => let_binding(local, cx),
            Stmt::Item(syn::Item::Use(_)) => {}
            Stmt::Item(syn::Item::Fn(f)) if f.attrs.iter().any(|a| a.path().is_ident("method")) => cx.refuse(
                &f.sig.ident.to_string(),
                ReasonKind::Handle,
                "a `#[method]` hands out a component handle, which is not data",
                f.sig.ident.span(),
            ),
            Stmt::Item(item) => cx.refuse(
                &cx.component.clone(),
                ReasonKind::Shape,
                "an item declared inside the body; the body is pure `let`s and one `ui!` call",
                item.span(),
            ),
            Stmt::Macro(m) => final_or_statement(&m.mac, tail && m.semi_token.is_none(), &mut out, cx),
            Stmt::Expr(Expr::Macro(m), semi) => final_or_statement(&m.mac, tail && semi.is_none(), &mut out, cx),
            Stmt::Expr(e, semi) => statement(e, tail && semi.is_none(), cx),
        }
    }
    if out.is_none() && cx.reasons.is_empty() {
        cx.refuse(
            &cx.component.clone(),
            ReasonKind::Shape,
            "the body must end in one `ui!` call",
            block.span(),
        );
    }
    out.unwrap_or_default()
}

fn macro_name(mac: &syn::Macro) -> String {
    mac.path.segments.last().map(|s| s.ident.to_string()).unwrap_or_default()
}

fn final_or_statement(mac: &syn::Macro, tail: bool, out: &mut Option<Vec<Json>>, cx: &mut Cx) {
    let name = macro_name(mac);
    let at = cx.component.clone();
    match name.as_str() {
        "ui" if tail => match syn::parse2::<Ui>(mac.tokens.clone()) {
            Ok(ui) => *out = Some(nodes(&ui.elements, &Scope::default(), cx)),
            Err(e) => cx.refuse(&at, ReasonKind::Shape, format!("the `ui!` body doesn't parse: {e}"), e.span()),
        },
        "ui" => cx.refuse(&at, ReasonKind::Shape, "a `ui!` call that isn't the body's last expression; the body is one `ui!` call", mac.path.span()),
        "jsx" => cx.refuse(&at, ReasonKind::Shape, "a `jsx!` body; the declarative lowering reads `ui!`", mac.path.span()),
        "animated" => cx.refuse(
            &at,
            ReasonKind::Animation,
            "an `animated!` value: animations beyond style transitions and `presence` stay Rust (D-17)",
            mac.path.span(),
        ),
        n if value::SIGNAL_MACROS.contains(&n) => {
            cx.refuse(&at, ReasonKind::NeedsSignals, format!("`{n}!`: needs pass-2 declarative signals"), mac.path.span())
        }
        _ => cx.refuse(&at, ReasonKind::Shape, format!("a `{name}!` statement; the body is pure `let`s and one `ui!` call"), mac.path.span()),
    }
}

fn statement(e: &Expr, tail: bool, cx: &mut Cx) {
    let at = cx.component.clone();
    if tail && builds_primitives(e) {
        cx.refuse(
            &at,
            ReasonKind::BuilderPrimitive,
            "builds primitives with builder calls; write the body as one `ui!` call",
            e.span(),
        );
        return;
    }
    if let Expr::Call(c) = e {
        if let Expr::Path(p) = &*c.func {
            let name = p.path.segments.last().map(|s| s.ident.to_string()).unwrap_or_default();
            if matches!(name.as_str(), "effect" | "on_cleanup" | "watch" | "spawn" | "spawn_local" | "set_timeout" | "set_interval") {
                cx.refuse(&at, ReasonKind::NeedsSignals, format!("`{name}(…)` runs code over time: needs pass-2 declarative signals"), c.func.span());
                return;
            }
        }
    }
    let what = if tail { "the body must end in one `ui!` call" } else { "a statement other than `let` before the `ui!` call" };
    cx.refuse(&at, ReasonKind::Shape, format!("{what}: `{}`", short(&tokens(e))), e.span());
}

/// Whether `e` is a builder chain rooted in a primitive's builder fn
/// (`view().child(…)`, `text("x").style(s)`).
fn builds_primitives(e: &Expr) -> bool {
    match e {
        Expr::MethodCall(m) => builds_primitives(&m.receiver),
        Expr::Call(c) => match &*c.func {
            Expr::Path(p) => p.path.segments.last().is_some_and(|s| {
                let n = s.ident.to_string();
                runtime_macros_parse::primitives::canonical_primitive(&n).is_some()
                    || not_data::UNTAGGED_PRIMITIVES.contains(&n.as_str())
            }),
            _ => false,
        },
        Expr::Paren(p) => builds_primitives(&p.expr),
        _ => false,
    }
}

fn let_binding(local: &syn::Local, cx: &mut Cx) {
    let mut written: Option<String> = None;
    let (name, span) = match &local.pat {
        Pat::Ident(pi) if pi.by_ref.is_none() && pi.subpat.is_none() => {
            if pi.mutability.is_some() {
                cx.refuse(&pi.ident.to_string(), ReasonKind::ImpureLet, "`let mut`: a mutable binding is local state", pi.ident.span());
                return;
            }
            (pi.ident.to_string(), pi.ident.span())
        }
        Pat::Type(pt) => match &*pt.pat {
            Pat::Ident(pi) if pi.mutability.is_none() && pi.by_ref.is_none() && pi.subpat.is_none() => {
                if let syn::Type::Path(tp) = &*pt.ty {
                    written = tp.path.segments.last().map(|s| s.ident.to_string());
                }
                (pi.ident.to_string(), pi.ident.span())
            }
            other => {
                cx.refuse(&tokens(other), ReasonKind::ImpureLet, "a `let` pattern other than a plain name", other.span());
                return;
            }
        },
        other => {
            cx.refuse(&tokens(other), ReasonKind::ImpureLet, "a `let` pattern other than a plain name", other.span());
            return;
        }
    };
    let Some(init) = &local.init else {
        cx.refuse(&name, ReasonKind::ImpureLet, "a `let` with no value", span);
        return;
    };
    if let Some((else_token, _)) = &init.diverge {
        cx.refuse(&name, ReasonKind::ImpureLet, "a `let … else`", else_token.span());
        return;
    }
    if let Expr::Macro(m) = &*init.expr {
        if macro_name(&m.mac) == "ui" {
            cx.refuse(&name, ReasonKind::CodeExpression, "a `let` holding elements; place them in the `ui!` body", m.mac.path.span());
            cx.lets.insert(name, None);
            return;
        }
    }
    if let Some(ty) = written.or_else(|| sheet::type_of(&init.expr, cx)) {
        cx.let_types.insert(name.clone(), ty);
    }
    let v = value::lower_val(&init.expr, &Scope::default(), cx, &name, Mode::Let);
    cx.lets.insert(name, v);
}

/// Lower a list of `ui!` nodes.
pub fn nodes(list: &[UiNode], scope: &Scope, cx: &mut Cx) -> Vec<Json> {
    list.iter().filter_map(|n| node(n, scope, cx)).collect()
}

fn node(n: &UiNode, scope: &Scope, cx: &mut Cx) -> Option<Json> {
    match n {
        UiNode::Component { name, props, children, chain, .. } => {
            let tag = name.to_string();
            for c in chain {
                let text = c.to_string();
                let (kind, message) = if text.contains("bind") {
                    (ReasonKind::Handle, "`.bind(…)` hands out an element handle, which is not data".to_string())
                } else {
                    (ReasonKind::CodeExpression, format!("a builder method chained on a node (`{}`)", short(&text)))
                };
                cx.refuse(&tag, kind, message, name.span());
            }
            match runtime_macros_parse::primitives::canonical_primitive(&tag) {
                Some(prim) => primitive(prim, name, props, children.as_deref(), scope, cx),
                None => component(&tag, props, children.as_deref(), scope, cx),
            }
        }
        UiNode::If { cond, then_body, else_body } => {
            let id = cx.id();
            let mut inner = scope.clone();
            let cond = match cond {
                Expr::Let(l) => if_let(l, &mut inner, cx),
                other => value::lower(other, scope, cx, "if", Mode::Value),
            };
            let then = nodes(then_body, &inner, cx);
            let otherwise = else_body.as_deref().map(|b| nodes(b, scope, cx)).unwrap_or_default();
            let mut o = Map::new();
            o.insert("id".into(), id.into());
            o.insert("if".into(), cond?);
            o.insert("then".into(), Json::Array(then));
            if !otherwise.is_empty() {
                o.insert("else".into(), Json::Array(otherwise));
            }
            Some(Json::Object(o))
        }
        UiNode::Match { scrutinee, arms } => {
            let id = cx.id();
            let scrut = value::lower(scrutinee, scope, cx, "match", Mode::Value);
            let mut out = Map::new();
            for arm in arms {
                if let Some(key) = arm_key(arm, cx) {
                    out.insert(key, Json::Array(nodes(&arm.body, scope, cx)));
                }
            }
            Some(json!({ "id": id, "match": scrut?, "arms": out }))
        }
        UiNode::For { pat, iter, key, body, chain } => {
            let id = cx.id();
            if !chain.is_empty() {
                cx.refuse("for", ReasonKind::CodeExpression, "a builder method chained on a `for` block", iter.span());
            }
            let item = match pat {
                Pat::Ident(pi) if pi.subpat.is_none() => pi.ident.to_string(),
                Pat::Type(pt) => match &*pt.pat {
                    Pat::Ident(pi) => pi.ident.to_string(),
                    other => return refuse_pat(other, cx),
                },
                other => return refuse_pat(other, cx),
            };
            let each = value::lower(strip_iter(iter), scope, cx, "for", Mode::Value);
            let mut inner = scope.clone();
            inner.items.push(item.clone());
            let key = key.as_ref().map(|k| value::lower(k, &inner, cx, "for.key", Mode::Value));
            let body = nodes(body, &inner, cx);
            let mut o = Map::new();
            o.insert("id".into(), id.into());
            o.insert("for".into(), each?);
            o.insert("as".into(), item.into());
            if let Some(k) = key {
                o.insert("key".into(), k?);
            }
            o.insert("body".into(), Json::Array(body));
            Some(Json::Object(o))
        }
        UiNode::Expr(e) => expr_child(e, scope, cx),
        // `component` reads a block's fills; the parser allows them nowhere
        // else.
        UiNode::Fill { name, .. } => {
            cx.refuse("slot", ReasonKind::Shape, "a `slot` fill outside a component's block", name.span());
            None
        }
    }
}

/// `tabs.iter()` / `tabs.into_iter()` iterate the list `tabs`.
fn strip_iter(e: &Expr) -> &Expr {
    match e {
        Expr::MethodCall(m) if m.args.is_empty() && (m.method == "iter" || m.method == "into_iter") => &m.receiver,
        other => other,
    }
}

fn refuse_pat(p: &Pat, cx: &mut Cx) -> Option<Json> {
    cx.refuse("for", ReasonKind::CodeExpression, "a destructuring loop pattern; bind the item to one name", p.span());
    None
}

/// `if let Some(x) = e`: the condition `is_set(e)`, with `x` bound in the
/// `then` branch.
fn if_let(l: &syn::ExprLet, inner: &mut Scope, cx: &mut Cx) -> Option<Json> {
    let bound = match &*l.pat {
        Pat::TupleStruct(ts) if ts.path.is_ident("Some") && ts.elems.len() == 1 => match &ts.elems[0] {
            Pat::Ident(pi) if pi.subpat.is_none() => Some(pi.ident.to_string()),
            Pat::Wild(_) => None,
            other => {
                cx.refuse("if", ReasonKind::CodeExpression, "an `if let` pattern other than `Some(name)`", other.span());
                return None;
            }
        },
        other => {
            cx.refuse("if", ReasonKind::CodeExpression, "an `if let` pattern other than `Some(name)`", other.span());
            return None;
        }
    };
    let scrut = value::lower_val(&l.expr, inner, cx, "if", Mode::Value)?;
    let json = scrut.json.clone();
    if let Some(x) = bound {
        // A slot prop bound by name places the slot.
        let slot = match &*l.expr {
            Expr::Path(p) => p.path.get_ident().map(|i| i.to_string()).filter(|n| cx.props.get(n) == Some(&PropRole::Slot)),
            _ => None,
        };
        match slot {
            Some(s) => {
                inner.slot_aliases.insert(x, s);
            }
            None => {
                inner.aliases.insert(x, scrut);
            }
        }
    }
    Some(json!({ "is_set": json }))
}

fn arm_key(arm: &MatchArm, cx: &mut Cx) -> Option<String> {
    if let Some(g) = &arm.guard {
        cx.refuse("match", ReasonKind::CodeExpression, "a `match` guard; arms name choice keys only", g.span());
        return None;
    }
    let variant = match &arm.pat {
        Pat::Wild(_) => return Some("_".to_string()),
        Pat::Path(p) => p.path.segments.last().map(|s| (s.ident.to_string(), s.ident.span())),
        Pat::Ident(pi) if pi.subpat.is_none() && pi.ident.to_string().starts_with(|c: char| c.is_ascii_uppercase()) => {
            Some((pi.ident.to_string(), pi.ident.span()))
        }
        _ => None,
    };
    // Arms are keyed by the variant's choice key (`Size::Sm` → `sm`).
    let key = match variant {
        Some((v, span)) => match design_manifest::choice_key(&v) {
            Ok(k) => Some(k),
            Err(message) => {
                cx.refuse("match", ReasonKind::ChoiceNotEnumerable, message, span);
                return None;
            }
        },
        None => None,
    };
    if key.is_none() {
        cx.refuse(
            "match",
            ReasonKind::CodeExpression,
            format!("the arm pattern `{}`; arms name one choice key each, or `_`", tokens(&arm.pat)),
            arm.pat.span(),
        );
    }
    key
}

fn primitive(prim: &str, name: &syn::Ident, props: &[Prop], children: Option<&[UiNode]>, scope: &Scope, cx: &mut Cx) -> Option<Json> {
    let id = cx.id();
    if let Some((kind, message)) = not_data::refused(prim) {
        cx.refuse(prim, kind, message, name.span());
        return None;
    }
    let mut out = Map::new();
    for p in props {
        let pname = p.name.to_string();
        let at = format!("{prim}.{pname}");
        if let Some((kind, message)) = prop_refusal(p) {
            cx.refuse(&at, kind, message, p.name.span());
            continue;
        }
        if let Some((kind, message)) = not_data::lookup(prim, &pname) {
            cx.refuse(&at, kind, message, p.name.span());
            continue;
        }
        if pname != "style" && !pname.starts_with("on_") && mcp_catalog::is_set_once(prim, &pname) {
            if let Some(v) = value::lower_val(&p.value, scope, cx, &at, Mode::Value) {
                if v.handle {
                    cx.refuse(
                        &at,
                        ReasonKind::SetOnceReactive,
                        format!(
                            "`{prim}` reads `{pname}` once, when it mounts, so it can't follow `{}`: mark that prop `#[prop(static)]`",
                            tokens(&p.value)
                        ),
                        p.value.span(),
                    );
                    continue;
                }
                let mut v = v.json;
                value::pascal_choices(&mut v);
                out.insert(pname, v);
            }
            continue;
        }
        if let Some(mut v) = prop_value(&pname, &p.value, scope, cx, &at) {
            if pname != "style" && !pname.starts_with("on_") {
                // A primitive's enum prop takes the variant name.
                value::pascal_choices(&mut v);
            }
            out.insert(pname, v);
        }
    }
    let mut node = Map::new();
    node.insert("id".into(), id.into());
    node.insert("c".into(), prim.into());
    let mut kids = Vec::new();
    if let Some(children) = children {
        if prim == "text" {
            if let Some(content) = text_content(children, scope, cx) {
                out.insert("content".into(), content);
            }
        } else {
            kids = nodes(children, scope, cx);
        }
    }
    if !out.is_empty() {
        node.insert("props".into(), Json::Object(out));
    }
    if !kids.is_empty() {
        node.insert("children".into(), Json::Array(kids));
    }
    Some(Json::Object(node))
}

/// Refusals any node's prop can have, before its value is read.
fn prop_refusal(p: &Prop) -> Option<(ReasonKind, String)> {
    let name = p.name.to_string();
    if name == "bind" || name == "bind_to" {
        return Some((ReasonKind::Handle, format!("`{name}` hands out an element handle, which is not data")));
    }
    if p.arrow_target.is_some() {
        return Some((ReasonKind::CodeExpression, "a structured `=> output` action".into()));
    }
    None
}

fn prop_value(name: &str, value: &Expr, scope: &Scope, cx: &mut Cx, at: &str) -> Option<Json> {
    if name == "style" {
        return sheet::lower_style_binding(value, scope, cx, at);
    }
    if name.starts_with("on_") {
        return action::lower_event(value, scope, cx, at);
    }
    value::lower(value, scope, cx, at, Mode::Value)
}

/// `text { … }`'s one child: a value, or a template from an f-string.
fn text_content(children: &[UiNode], scope: &Scope, cx: &mut Cx) -> Option<Json> {
    match children {
        [] => None,
        [UiNode::Expr(Expr::Lit(syn::ExprLit { lit: syn::Lit::Str(s), .. }))] => template(&s.value(), s.span(), scope, cx),
        [UiNode::Expr(e)] => value::lower(e, scope, cx, "text", Mode::Value),
        [first, ..] => {
            let span = match first {
                UiNode::Expr(e) => e.span(),
                UiNode::Component { name, .. } => name.span(),
                _ => Span::call_site(),
            };
            cx.refuse("text", ReasonKind::CodeExpression, "a `text` with more than one child; give it one value or one f-string", span);
            None
        }
    }
}

/// Whether `ui!` draws the literal `s` as it is written: it has no hole, so
/// its braces are text, doubled ones included. A literal with a hole
/// (`{name}`, `{item.field}`), or with what can only be a mistyped one
/// (`{a.b.c}`, `{f()}`), is an f-string instead.
///
/// The rule is `ui!`'s own (`runtime-macros-expand`'s `parse_fstring`, which
/// tests that the two agree). Codegen reads it to know which text has a
/// spelling.
pub fn is_verbatim(s: &str) -> bool {
    let word = |s: &str| {
        s.starts_with(|c: char| c.is_alphabetic() || c == '_') && s.chars().all(|c| c.is_alphanumeric() || c == '_')
    };
    let mut rest = s;
    while let Some(i) = rest.find('{') {
        rest = &rest[i + 1..];
        if let Some(after) = rest.strip_prefix('{') {
            rest = after;
            continue;
        }
        let Some(end) = rest.find('}') else { return true };
        let name = rest[..end].split(':').next().unwrap_or_default();
        // The leading word, and what follows it.
        let next = name.find(|c: char| !(c.is_alphanumeric() || c == '_')).map(|i| name.split_at(i));
        let hole = match next {
            None => word(name),
            Some((head, tail)) => word(head) && tail.starts_with(['.', '[', '(']),
        };
        if hole {
            return false;
        }
        rest = &rest[end + 1..];
    }
    true
}

/// An f-string (`"Hi {name}"`, `{{`/`}}` escaped) as `{"template": […]}`; a
/// string with no hole as `{"text"}`, as it is written ([`is_verbatim`]).
fn template(s: &str, span: Span, scope: &Scope, cx: &mut Cx) -> Option<Json> {
    if is_verbatim(s) {
        return Some(json!({ "text": s }));
    }
    let mut parts: Vec<Json> = Vec::new();
    let mut text = String::new();
    let mut chars = s.chars().peekable();
    let mut ok = true;
    while let Some(c) = chars.next() {
        match c {
            '{' if chars.peek() == Some(&'{') => {
                chars.next();
                text.push('{');
            }
            '}' if chars.peek() == Some(&'}') => {
                chars.next();
                text.push('}');
            }
            '{' => {
                let mut hole = String::new();
                for h in chars.by_ref() {
                    if h == '}' {
                        break;
                    }
                    hole.push(h);
                }
                if !text.is_empty() {
                    parts.push(Json::from(std::mem::take(&mut text)));
                }
                let lowered = match hole_expr(hole.trim(), span) {
                    Some(e) => value::lower(&e, scope, cx, "text", Mode::Value),
                    None => {
                        cx.refuse(
                            "text",
                            ReasonKind::CodeExpression,
                            format!("the f-string hole `{{{hole}}}`: a hole names a prop, a loop item or an item's field (`{{tab.label}}`)"),
                            span,
                        );
                        None
                    }
                };
                match lowered {
                    Some(v) => parts.push(v),
                    None => ok = false,
                }
            }
            other => text.push(other),
        }
    }
    if !ok {
        return None;
    }
    if !text.is_empty() {
        parts.push(Json::from(text));
    }
    Some(json!({ "template": parts }))
}

/// An f-string hole as the expression it reads: `name` (a prop or a loop
/// item) or `item.field` (G-3), each segment a plain identifier. `None`
/// for anything else (a format spec, a call, an index, a raw identifier),
/// which the caller refuses. These are the holes `ui!` takes. The text
/// comes from inside a string literal, so it is checked before an `Ident`
/// is built from it: `Ident::new` panics on text that isn't an identifier.
fn hole_expr(hole: &str, span: Span) -> Option<Expr> {
    let segs: Vec<&str> = hole.split('.').collect();
    if segs.len() > 2 || !segs.iter().all(|s| !s.starts_with("r#") && syn::parse_str::<syn::Ident>(s).is_ok()) {
        return None;
    }
    let path = Expr::Path(syn::ExprPath { attrs: vec![], qself: None, path: syn::Ident::new(segs[0], span).into() });
    Some(match segs.get(1) {
        None => path,
        Some(field) => Expr::Field(syn::ExprField {
            attrs: vec![],
            base: Box::new(path),
            dot_token: syn::Token![.](span),
            member: syn::Member::Named(syn::Ident::new(field, span)),
        }),
    })
}

fn component(tag: &str, props: &[Prop], children: Option<&[UiNode]>, scope: &Scope, cx: &mut Cx) -> Option<Json> {
    let id = cx.id();
    let mut out = Map::new();
    let mut slots = Map::new();
    for p in props {
        let pname = p.name.to_string();
        let at = format!("{tag}.{pname}");
        if let Some((kind, message)) = prop_refusal(p) {
            cx.refuse(&at, kind, message, p.name.span());
            continue;
        }
        if pname == "styles" {
            cx.refuse(
                &at,
                ReasonKind::SheetNotData,
                format!(
                    "the caller's side of `styles`, which has no lowering yet: a definition writes it as `\"restyle\"` on \
                     the node, and Rust's `styles = {tag}SlotStyles::default()…` isn't read into that. Give `{tag}` a prop \
                     that selects an axis instead"
                ),
                p.name.span(),
            );
            continue;
        }
        if let Expr::Macro(m) = &p.value {
            if macro_name(&m.mac) == "ui" {
                match syn::parse2::<Ui>(m.mac.tokens.clone()) {
                    Ok(ui) => {
                        slots.insert(pname, Json::Array(nodes(&ui.elements, scope, cx)));
                    }
                    Err(e) => cx.refuse(&at, ReasonKind::Shape, format!("the slot's `ui!` doesn't parse: {e}"), e.span()),
                }
                continue;
            }
        }
        if let Some(v) = prop_value(&pname, &p.value, scope, cx, &at) {
            out.insert(pname, v);
        }
    }
    let mut kids = Vec::new();
    for child in children.unwrap_or_default() {
        match child {
            UiNode::Fill { name, args, body } if args.is_empty() => {
                slots.insert(name.to_string(), Json::Array(nodes(body, scope, cx)));
            }
            UiNode::Fill { name, .. } => cx.refuse(
                &format!("{tag}.{name}"),
                ReasonKind::Shape,
                "a `slot` fill that binds the slot's data isn't in the design format yet",
                name.span(),
            ),
            other => kids.extend(self::node(other, scope, cx)),
        }
    }
    let mut node = Map::new();
    node.insert("id".into(), id.into());
    node.insert("c".into(), tag.into());
    if !out.is_empty() {
        node.insert("props".into(), Json::Object(out));
    }
    if !slots.is_empty() {
        node.insert("slots".into(), Json::Object(slots));
    }
    if !kids.is_empty() {
        node.insert("children".into(), Json::Array(kids));
    }
    Some(Json::Object(node))
}

/// A Rust expression in child position: a slot placed by name, or code.
fn expr_child(e: &Expr, scope: &Scope, cx: &mut Cx) -> Option<Json> {
    if let Expr::Path(p) = e {
        if let Some(ident) = p.path.get_ident() {
            let name = ident.to_string();
            let slot = match cx.props.get(&name) {
                Some(PropRole::Children | PropRole::Slot) if !scope.aliases.contains_key(&name) => Some(name.clone()),
                _ => scope.slot_aliases.get(&name).cloned(),
            };
            if let Some(slot) = slot {
                let id = cx.id();
                return Some(json!({ "id": id, "slot": slot }));
            }
            cx.refuse(
                &name,
                ReasonKind::CodeExpression,
                format!("`{name}` as a child is a value, not a node; put text in a `text` node and elements in a slot prop"),
                ident.span(),
            );
            return None;
        }
    }
    if let Expr::Call(c) = e {
        if let Expr::Path(p) = &*c.func {
            if let Some(ident) = p.path.get_ident() {
                let n = ident.to_string();
                if not_data::UNTAGGED_PRIMITIVES.contains(&n.as_str()) {
                    cx.refuse(&n, ReasonKind::UnknownPrimitive, format!("`{n}` has no `ui!` tag, so a definition can't hold it"), ident.span());
                    return None;
                }
            }
        }
    }
    if builds_primitives(e) {
        cx.refuse("child", ReasonKind::BuilderPrimitive, "a primitive built with builder calls; write it as a `ui!` node", e.span());
        return None;
    }
    if let Expr::Closure(c) = e {
        cx.refuse(
            "child",
            ReasonKind::ClosureChild,
            "a closure child (a reactive rebuild); use `if`, `match` or `for` in the `ui!` body",
            c.or1_token.span(),
        );
        return None;
    }
    cx.refuse("child", ReasonKind::CodeExpression, format!("the Rust expression `{}` as a child", short(&tokens(e))), e.span());
    None
}

/// The first 60 characters of `s`, for messages.
fn short(s: &str) -> String {
    if s.chars().count() <= 60 {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(60).collect::<String>())
    }
}
