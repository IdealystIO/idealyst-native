//! Rust expressions to format-3 expressions (§5.6, §9.4 "Values").
//!
//! | Rust | JSON |
//! |---|---|
//! | `"x"`, `12`, `0.5`, `true` | `{"text"}`, `{"number"}`, `{"bool"}` |
//! | `Size::Md` | `{"choice": "md"}`: the variant's choice key ([`design_manifest::choice_key`]); `{"choice": "Md"}` on a primitive's own enum prop |
//! | `tone::Danger` | `{"tone": "danger"}` |
//! | `icons_lucide::ARROW_RIGHT` | `{"icon": "lucide::arrow-right"}` |
//! | a prop | `{"prop": …}` |
//! | a loop item, or its field | `{"item": …, "field": …}` |
//! | a pure `let` | its value, substituted |
//! | `!`, `&&`, `\|\|`, `==`, `!=` | `not`, `and`, `or`, `eq`, `ne` |
//! | `.is_some()`, `.is_none()`, `.is_empty()` | `is_set`, `not is_set`, `is_empty` |
//! | `if c { a } else { b }` | `{"select": [c, a, b]}` |
//! | `Some(x)`, `x.into()` | `x` (a conversion, not a computation) |
//!
//! Anything else is refused. In a `let` the refusal is `impure_let` (a
//! function or method call, arithmetic, comparison: §9.2); elsewhere it is
//! `code_expression`. A call that makes a signal is `needs_signals` in
//! both.
//!
//! A whole number is written without a fraction (`14.0` → `14`), as the
//! format's examples write it, so a round trip through codegen compares
//! equal.

use serde_json::{json, Value as Json};
use syn::spanned::Spanned;
use syn::{BinOp, Expr, Lit, UnOp};

use crate::body::{Cx, Scope};
use crate::ReasonKind;

/// Where an expression is being lowered, which decides the refusal kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// The value of a `let`.
    Let,
    /// A prop value, condition, key or event argument.
    Value,
}

impl Mode {
    fn code_kind(self) -> ReasonKind {
        match self {
            Mode::Let => ReasonKind::ImpureLet,
            Mode::Value => ReasonKind::CodeExpression,
        }
    }
}

/// Calls (by their last path segment) that make reactive state: pass 2.
pub const SIGNAL_MAKERS: &[&str] =
    &["signal", "use_signal", "create_signal", "memo", "use_memo", "rw_signal", "resource", "reducer", "store"];

/// Macros that make reactive state or effects: pass 2.
pub const SIGNAL_MACROS: &[&str] = &["signal", "memo", "rx", "effect", "watch", "resource"];

/// Lower `expr`, reporting a refusal into `cx` and returning `None` when it
/// has no form.
pub fn lower(expr: &Expr, scope: &Scope, cx: &mut Cx, at: &str, mode: Mode) -> Option<Json> {
    match expr {
        Expr::Lit(l) => lit(&l.lit).or_else(|| {
            cx.refuse(at, mode.code_kind(), format!("the literal `{}` has no model form", tokens(expr)), expr.span());
            None
        }),
        Expr::Paren(p) => lower(&p.expr, scope, cx, at, mode),
        Expr::Group(g) => lower(&g.expr, scope, cx, at, mode),
        Expr::Block(b) if b.block.stmts.len() == 1 => match &b.block.stmts[0] {
            syn::Stmt::Expr(e, None) => lower(e, scope, cx, at, mode),
            _ => refuse_code(expr, cx, at, mode),
        },
        Expr::Path(p) if p.qself.is_none() => path(&p.path, scope, cx, at, mode),
        Expr::Field(f) => field(f, scope, cx, at, mode),
        Expr::Unary(u) => match u.op {
            UnOp::Not(_) => Some(json!({ "not": lower(&u.expr, scope, cx, at, mode)? })),
            UnOp::Neg(_) => match &*u.expr {
                Expr::Lit(l) => match lit(&l.lit) {
                    Some(Json::Object(o)) if o.contains_key("number") => {
                        let n = o["number"].as_f64()?;
                        Some(json!({ "number": number(-n) }))
                    }
                    _ => refuse_code(expr, cx, at, mode),
                },
                _ => refuse_code(expr, cx, at, mode),
            },
            _ => refuse_code(expr, cx, at, mode),
        },
        Expr::Binary(b) => {
            let op = match b.op {
                BinOp::And(_) => "and",
                BinOp::Or(_) => "or",
                BinOp::Eq(_) => "eq",
                BinOp::Ne(_) => "ne",
                _ => {
                    cx.refuse(
                        at,
                        mode.code_kind(),
                        format!(
                            "`{}` computes: arithmetic and comparison wait for pass 2's expression language",
                            tokens(expr)
                        ),
                        expr.span(),
                    );
                    return None;
                }
            };
            let l = lower(&b.left, scope, cx, at, mode);
            let r = lower(&b.right, scope, cx, at, mode);
            let mut out = serde_json::Map::new();
            out.insert(op.to_string(), json!([l?, r?]));
            Some(Json::Object(out))
        }
        Expr::MethodCall(m) => {
            let method = m.method.to_string();
            if m.args.is_empty() && m.turbofish.is_none() {
                match method.as_str() {
                    "is_some" => return Some(json!({ "is_set": lower(&m.receiver, scope, cx, at, mode)? })),
                    "is_none" => {
                        return Some(json!({ "not": { "is_set": lower(&m.receiver, scope, cx, at, mode)? } }))
                    }
                    "is_empty" => return Some(json!({ "is_empty": lower(&m.receiver, scope, cx, at, mode)? })),
                    "into" => return lower(&m.receiver, scope, cx, at, mode),
                    _ => {}
                }
            }
            cx.refuse(
                at,
                mode.code_kind(),
                format!("calls the method `.{method}()`, which is code; only `.is_some()`, `.is_none()`, `.is_empty()` and `.into()` lower"),
                m.method.span(),
            );
            None
        }
        Expr::Call(c) => {
            let name = match &*c.func {
                Expr::Path(p) => p.path.segments.last().map(|s| s.ident.to_string()).unwrap_or_default(),
                _ => String::new(),
            };
            if name == "Some" && c.args.len() == 1 {
                return lower(&c.args[0], scope, cx, at, mode);
            }
            if SIGNAL_MAKERS.contains(&name.as_str()) {
                cx.refuse(at, ReasonKind::NeedsSignals, "local state: needs pass-2 declarative signals", c.func.span());
                return None;
            }
            cx.refuse(
                at,
                mode.code_kind(),
                format!("calls the function `{}`, which is code", tokens(&c.func)),
                c.func.span(),
            );
            None
        }
        Expr::If(i) => {
            if matches!(&*i.cond, Expr::Let(_)) {
                return refuse_code(expr, cx, at, mode);
            }
            let Some((_, else_branch)) = &i.else_branch else {
                cx.refuse(at, mode.code_kind(), "an `if` value without an `else`", expr.span());
                return None;
            };
            let cond = lower(&i.cond, scope, cx, at, mode);
            let then = block_value(&i.then_branch, scope, cx, at, mode);
            let otherwise = lower(else_branch, scope, cx, at, mode);
            Some(json!({ "select": [cond?, then?, otherwise?] }))
        }
        Expr::Macro(m) => {
            let name = m.mac.path.segments.last().map(|s| s.ident.to_string()).unwrap_or_default();
            if name == "animated" {
                cx.refuse(
                    at,
                    ReasonKind::Animation,
                    "an `animated!` value: animations beyond style transitions and `presence` stay Rust (D-17)",
                    m.mac.path.span(),
                );
            } else if SIGNAL_MACROS.contains(&name.as_str()) {
                cx.refuse(at, ReasonKind::NeedsSignals, format!("`{name}!`: needs pass-2 declarative signals"), m.mac.path.span());
            } else {
                cx.refuse(at, mode.code_kind(), format!("the macro `{name}!` is code"), m.mac.path.span());
            }
            None
        }
        Expr::Closure(c) => {
            let kind = if returns_elements(&c.body) { ReasonKind::ClosureChild } else { mode.code_kind() };
            let message = if kind == ReasonKind::ClosureChild {
                "a closure that returns elements; write the elements in the `ui!` body"
            } else {
                "a closure computing a value; pass the value, or a prop"
            };
            cx.refuse(at, kind, message, c.or1_token.span());
            None
        }
        _ => refuse_code(expr, cx, at, mode),
    }
}

/// A literal default or argument: the forms [`lower`] gives a literal,
/// plus `String::new()`, `"x".to_string()`, `String::from("x")`,
/// `vec![]` and `Vec::new()`. `None` when `expr` isn't a literal;
/// `Some(Err(message))` for an enum variant with no choice key.
pub fn literal(expr: &Expr) -> Option<Result<Json, String>> {
    match path_literal_of(expr) {
        Some(r) => Some(r),
        None => plain_literal(expr).map(Ok),
    }
}

/// `expr` (through parens, `Some(…)` and conversions) when it's a path
/// literal.
fn path_literal_of(expr: &Expr) -> Option<Result<Json, String>> {
    match expr {
        Expr::Paren(p) => path_literal_of(&p.expr),
        Expr::Group(g) => path_literal_of(&g.expr),
        Expr::Path(p) if p.qself.is_none() && p.path.segments.len() >= 2 => path_literal(&p.path),
        Expr::MethodCall(m) if m.args.is_empty() && m.method == "into" => path_literal_of(&m.receiver),
        Expr::Call(c) if c.args.len() == 1 && tokens(&c.func) == "Some" => path_literal_of(&c.args[0]),
        _ => None,
    }
}

fn plain_literal(expr: &Expr) -> Option<Json> {
    match expr {
        Expr::Lit(l) => lit(&l.lit),
        Expr::Paren(p) => plain_literal(&p.expr),
        Expr::Group(g) => plain_literal(&g.expr),
        Expr::Unary(u) if matches!(u.op, UnOp::Neg(_)) => {
            let n = plain_literal(&u.expr)?.get("number")?.as_f64()?;
            Some(json!({ "number": number(-n) }))
        }
        Expr::MethodCall(m) if m.args.is_empty() && matches!(m.method.to_string().as_str(), "into" | "to_string" | "to_owned") => {
            plain_literal(&m.receiver)
        }
        Expr::Call(c) if c.args.is_empty() => match tokens(&c.func).as_str() {
            "String::new" => Some(json!({ "text": "" })),
            "Vec::new" => Some(json!({ "list": [] })),
            _ => None,
        },
        Expr::Call(c) if c.args.len() == 1 => match tokens(&c.func).as_str() {
            "String::from" | "Some" => plain_literal(&c.args[0]),
            _ => None,
        },
        Expr::Macro(m) if m.mac.path.is_ident("vec") && m.mac.tokens.is_empty() => Some(json!({ "list": [] })),
        _ => None,
    }
}

fn lit(l: &Lit) -> Option<Json> {
    match l {
        Lit::Str(s) => Some(json!({ "text": s.value() })),
        Lit::Char(c) => Some(json!({ "text": c.value().to_string() })),
        Lit::Bool(b) => Some(json!({ "bool": b.value })),
        Lit::Int(i) => i.base10_parse::<i64>().ok().map(|n| json!({ "number": n })),
        Lit::Float(f) => f.base10_parse::<f64>().ok().map(|n| json!({ "number": number(n) })),
        _ => None,
    }
}

/// `n` as JSON: whole numbers without a fraction.
pub fn number(n: f64) -> Json {
    if n.fract() == 0.0 && n.abs() < 1e15 {
        Json::from(n as i64)
    } else {
        serde_json::Number::from_f64(n).map(Json::Number).unwrap_or(Json::Null)
    }
}

fn path(p: &syn::Path, scope: &Scope, cx: &mut Cx, at: &str, mode: Mode) -> Option<Json> {
    if let Some(ident) = p.get_ident() {
        let name = ident.to_string();
        if let Some(i) = scope.args.get(&name) {
            return Some(json!({ "arg": i }));
        }
        if let Some(v) = scope.aliases.get(&name) {
            return Some(v.clone());
        }
        if let Some(slot) = scope.slot_aliases.get(&name) {
            return Some(json!({ "prop": slot }));
        }
        if scope.items.iter().any(|i| *i == name) {
            return Some(json!({ "item": name }));
        }
        if let Some(v) = cx.lets.get(&name) {
            // A refused `let` was reported where it was bound.
            return v.clone();
        }
        if cx.props.contains_key(&name) {
            return Some(json!({ "prop": name }));
        }
        if name == "None" {
            cx.refuse(at, mode.code_kind(), "`None`: leave an optional prop unset instead", ident.span());
            return None;
        }
        cx.refuse(
            at,
            mode.code_kind(),
            format!("`{name}` is not a prop, a `let` or a loop item of this component"),
            ident.span(),
        );
        return None;
    }
    match path_literal(p) {
        Some(Ok(v)) => Some(v),
        Some(Err(message)) => {
            cx.refuse(at, ReasonKind::ChoiceNotEnumerable, message, p.span());
            None
        }
        None => {
            cx.refuse(
                at,
                mode.code_kind(),
                format!("`{}` names a Rust item (a constant or static), which is code", tokens(p)),
                p.span(),
            );
            None
        }
    }
}

/// A path that is a literal: an icon constant, a tone marker or an enum
/// variant. A variant is a choice by its key (`Size::Md` → `"md"`,
/// [`design_manifest::choice_key`]); `Err` when the variant has none. A
/// primitive's own enum props take the variant name instead
/// ([`pascal_choices`]).
fn path_literal(p: &syn::Path) -> Option<Result<Json, String>> {
    let segs: Vec<String> = p.segments.iter().map(|s| s.ident.to_string()).collect();
    let last = segs.last()?;
    if let Some(set) = segs.first().and_then(|f| f.strip_prefix("icons_")) {
        if segs.len() == 2 {
            return Some(Ok(json!({ "icon": format!("{set}::{}", last.to_lowercase().replace('_', "-")) })));
        }
    }
    if segs.len() >= 2 && segs[segs.len() - 2] == "tone" {
        return Some(Ok(json!({ "tone": design_manifest::snake_case(last) })));
    }
    let pascal = last.chars().next().is_some_and(|c| c.is_ascii_uppercase()) && last.chars().any(|c| c.is_ascii_lowercase());
    if segs.len() >= 2 && pascal {
        return Some(design_manifest::choice_key(last).map(|key| json!({ "choice": key })));
    }
    None
}

/// Rewrite the choice literals `v` gives as its value to the variant
/// names a primitive's enum prop takes (`{"choice": "tab"}` →
/// `{"choice": "Tab"}`; the manifest lists primitive enums by variant
/// name). Only the value itself and a `select`'s branches are rewritten:
/// a choice compared inside an `eq` is a prop's key and stays one.
pub fn pascal_choices(v: &mut Json) {
    let Json::Object(o) = v else { return };
    if let Some(Json::String(k)) = o.get("choice") {
        if o.len() == 1 {
            let name = design_manifest::pascal_case(k);
            o.insert("choice".into(), Json::String(name));
            return;
        }
    }
    if let Some(Json::Array(branches)) = o.get_mut("select") {
        branches.iter_mut().skip(1).for_each(pascal_choices);
    }
}

fn field(f: &syn::ExprField, scope: &Scope, cx: &mut Cx, at: &str, mode: Mode) -> Option<Json> {
    let syn::Member::Named(member) = &f.member else {
        return refuse_code(&Expr::Field(f.clone()), cx, at, mode);
    };
    if let Expr::Path(p) = &*f.base {
        if let Some(ident) = p.path.get_ident() {
            let name = ident.to_string();
            if scope.items.iter().any(|i| *i == name) {
                return Some(json!({ "item": name, "field": member.to_string() }));
            }
        }
    }
    cx.refuse(
        at,
        mode.code_kind(),
        format!("`{}`: only a loop item's field can be read", tokens(f)),
        f.span(),
    );
    None
}

fn block_value(b: &syn::Block, scope: &Scope, cx: &mut Cx, at: &str, mode: Mode) -> Option<Json> {
    match b.stmts.as_slice() {
        [syn::Stmt::Expr(e, None)] => lower(e, scope, cx, at, mode),
        _ => {
            cx.refuse(at, mode.code_kind(), "an `if` branch that is not one value", b.span());
            None
        }
    }
}

fn refuse_code(expr: &Expr, cx: &mut Cx, at: &str, mode: Mode) -> Option<Json> {
    cx.refuse(at, mode.code_kind(), format!("`{}` is code the format has no form for", tokens(expr)), expr.span());
    None
}

/// Whether a closure body builds elements (`ui!`, a primitive builder).
pub fn returns_elements(body: &Expr) -> bool {
    match body {
        Expr::Macro(m) => m.mac.path.segments.last().is_some_and(|s| s.ident == "ui" || s.ident == "jsx"),
        Expr::Block(b) => b.block.stmts.last().is_some_and(|s| match s {
            syn::Stmt::Expr(e, None) => returns_elements(e),
            syn::Stmt::Macro(m) => m.mac.path.segments.last().is_some_and(|s| s.ident == "ui" || s.ident == "jsx"),
            _ => false,
        }),
        _ => false,
    }
}

/// Tokens as text, for messages.
///
/// Rendered by [`render`], never `TokenStream::to_string`: the two token
/// stream implementations space their output differently (rustc's prints
/// `stub_view()`, proc_macro2's fallback, which the catalog scanner runs
/// on, prints `stub_view ()`), and these strings land in catalog entries
/// that the scan must reproduce byte for byte, and in matches below.
pub fn tokens(t: &impl quote::ToTokens) -> String {
    render(t.to_token_stream())
}

/// What the last token written was, for [`render`]'s spacing.
#[derive(Clone, Copy, PartialEq)]
enum Last {
    Start,
    Word,
    Close,
    /// `.`, `::`, prefix `&`/`!`/`#`/`-`: nothing after it.
    Tight,
    /// A macro's `!`: `ui! { … }` but `vec![…]`.
    Bang,
    /// A binary operator or `,`/`;`: a space after it.
    Spaced,
    /// The first char of a multi-char operator (`=` of `==`).
    Joint,
}

/// `ts` as text with one fixed spacing: words apart, `a.b` and `a::b`
/// tight, `f(x)` and `xs[0]` without a space, `, `, operators spaced,
/// `{ … }` padded. Only its determinism matters for correctness.
fn render(ts: proc_macro2::TokenStream) -> String {
    use proc_macro2::{Delimiter, Spacing, TokenTree};
    let mut out = String::new();
    let mut last = Last::Start;
    for tt in ts {
        match tt {
            TokenTree::Group(g) => {
                let inner = render(g.stream());
                let (open, close) = match g.delimiter() {
                    Delimiter::Parenthesis => ("(", ")"),
                    Delimiter::Bracket => ("[", "]"),
                    Delimiter::Brace => ("{", "}"),
                    Delimiter::None => ("", ""),
                };
                let call = matches!(g.delimiter(), Delimiter::Parenthesis | Delimiter::Bracket)
                    && matches!(last, Last::Word | Last::Close);
                let pad = matches!(last, Last::Word | Last::Close | Last::Spaced)
                    || (last == Last::Bang && g.delimiter() == Delimiter::Brace);
                if !call && pad {
                    out.push(' ');
                }
                out.push_str(open);
                if g.delimiter() == Delimiter::Brace && !inner.is_empty() {
                    out.push_str(&format!(" {inner} "));
                } else {
                    out.push_str(&inner);
                }
                out.push_str(close);
                last = Last::Close;
            }
            TokenTree::Ident(_) | TokenTree::Literal(_) => {
                if matches!(last, Last::Word | Last::Close | Last::Spaced) {
                    out.push(' ');
                }
                out.push_str(&tt.to_string());
                last = Last::Word;
            }
            TokenTree::Punct(p) => {
                let c = p.as_char();
                let after_operand = matches!(last, Last::Word | Last::Close);
                if c == ',' || c == ';' {
                    out.push(c);
                    last = Last::Spaced;
                } else if c == '!' && last == Last::Word {
                    out.push(c);
                    last = Last::Bang;
                } else if c == '.' || (c == ':' && (p.spacing() == Spacing::Joint || out.ends_with(':'))) {
                    // `a.b`, `a::b`.
                    out.push(c);
                    last = Last::Tight;
                } else if c == ':' {
                    // A type ascription: `e: &T`.
                    out.push(c);
                    last = Last::Spaced;
                } else if last == Last::Joint {
                    out.push(c);
                    last = if p.spacing() == Spacing::Joint { Last::Joint } else { Last::Spaced };
                } else if !after_operand && matches!(c, '&' | '!' | '-' | '*' | '#') {
                    // A prefix operator: `&x`, `!x`, `-1`, `*x`, `#[…]`.
                    if last == Last::Spaced {
                        out.push(' ');
                    }
                    out.push(c);
                    last = Last::Tight;
                } else {
                    if last != Last::Start && last != Last::Tight {
                        out.push(' ');
                    }
                    out.push(c);
                    last = if p.spacing() == Spacing::Joint { Last::Joint } else { Last::Spaced };
                }
            }
        }
    }
    out
}
