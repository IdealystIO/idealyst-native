//! Rust expressions to format-3 expressions (§5.6, §9.4 "Values").
//!
//! | Rust | JSON |
//! |---|---|
//! | `"x"`, `12`, `0.5`, `true` | `{"text"}`, `{"number"}`, `{"bool"}` |
//! | `Size::Md` | `{"choice": "md"}`: the variant's choice key ([`design_manifest::choice_key`]); `{"choice": "Md"}` on a primitive's own enum prop |
//! | `tone::Danger` | `{"tone": "danger"}` |
//! | `icons_lucide::ARROW_RIGHT` | `{"icon": "lucide::arrow-right"}` |
//! | `SafeAreaSides::BOTTOM`, `a \| b` of them ([`FLAG_TYPES`]) | `{"list": [{"choice": "BOTTOM"}]}` |
//! | a prop | `{"prop": …}` |
//! | a loop item, or its field; the same with `.clone()` | `{"item": …, "field": …}` |
//! | a pure `let` | its value, substituted |
//! | on a handle: `.not()`, `.and(b)`, `.or(b)`, `.eq(b)`, `.ne(b)` | `not`, `and`, `or`, `eq`, `ne` |
//! | on a handle: `c.select(a, b)` | `{"select": [c, a, b]}` |
//! | on plain values: `!`, `&&`, `\|\|`, `==`, `!=` | the same `not`, `and`, `or`, `eq`, `ne` |
//! | on a plain value: `if c { a } else { b }` | the same `select` |
//! | `.is_some()`, `.is_empty()` | `is_set`, `is_empty` |
//! | `remove.is_set()` on an event prop | `{"is_set": {"prop": "on_remove"}}` |
//! | a closure's argument, or a record argument's field | `{"arg": 0}`, `{"arg": 0, "field": "id"}` |
//! | `Some(x)`, `x.into()` | `x` (a conversion, not a computation) |
//!
//! # Handles and plain values
//!
//! A prop is a `Reactive` handle (`props`' module docs say which aren't),
//! and so is what a combinator returns, a `let` of one and the `x` of `if
//! let Some(x) = handle`. A loop item, a literal, a handler's argument and
//! a `#[prop(static)]` prop are plain. Rust's operators and `if` can't
//! follow a handle (they give a `bool` or one of two values, once), so on
//! a handle only the combinators lower, one per expression form (D-39);
//! on plain values it is the other way round, and both write the same
//! JSON. The wrong spelling is refused with the right one written out:
//! `reactive_read` when a handle is involved, the ordinary code refusal
//! when none is.
//!
//! Anything else is refused. In a `let` the refusal is `impure_let` (a
//! function or method call, arithmetic, comparison: §9.2); elsewhere it is
//! `code_expression`, or `reactive_read` for a method or operator on a
//! handle. A call that makes a signal is `needs_signals` in both.
//!
//! A whole number is written without a fraction (`14.0` → `14`), as the
//! format's examples write it, so a round trip through codegen compares
//! equal.

use serde_json::{json, Value as Json};
use syn::spanned::Spanned;
use syn::{BinOp, Expr, Lit, UnOp};

use crate::body::{Cx, PropRole, Scope};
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

    /// The kind for a method or arithmetic on a handle that no combinator
    /// replaces. In a `let` it stays `impure_let`: the whole binding is
    /// code the subset has no form for (§9.2).
    fn handle_kind(self) -> ReasonKind {
        match self {
            Mode::Let => ReasonKind::ImpureLet,
            Mode::Value => ReasonKind::ReactiveRead,
        }
    }
}

/// Calls (by their last path segment) that make reactive state: pass 2.
pub const SIGNAL_MAKERS: &[&str] =
    &["signal", "use_signal", "create_signal", "memo", "use_memo", "rw_signal", "resource", "reducer", "store"];

/// Macros that make reactive state or effects: pass 2.
pub const SIGNAL_MACROS: &[&str] = &["signal", "memo", "rx", "effect", "watch", "resource"];

/// The combinators on `Reactive`, for messages (D-39's table).
const COMBINATORS: &str =
    "`.not()`, `.and(b)`, `.or(b)`, `.eq(b)`, `.ne(b)`, `.is_some()`, `.is_empty()` and `.select(a, b)`";

/// A lowered expression, and whether its Rust value is a `Reactive` handle.
#[derive(Clone, Debug)]
pub struct Val {
    pub json: Json,
    pub handle: bool,
}

impl Val {
    fn plain(json: Json) -> Val {
        Val { json, handle: false }
    }
}

/// [`lower_val`], for a use that takes a handle and a plain value alike.
pub fn lower(expr: &Expr, scope: &Scope, cx: &mut Cx, at: &str, mode: Mode) -> Option<Json> {
    lower_val(expr, scope, cx, at, mode).map(|v| v.json)
}

/// The flag types whose constants are values, with their flags. The
/// framework manifest decides them (`flag_constants_match_the_manifest`);
/// reading it here would link the runtime into the macro.
pub const FLAG_TYPES: &[(&str, &[&str])] = &[
    ("SafeAreaSides", &["TOP", "RIGHT", "BOTTOM", "LEFT"]),
    (
        "AccessibilityTraits",
        &[
            "SELECTED", "DISABLED", "EXPANDED", "COLLAPSED", "CHECKED", "MIXED", "BUSY", "REQUIRED", "READONLY",
            "INVALID", "UPDATES_FREQUENTLY", "PRESSED", "UNPRESSED", "CURRENT",
        ],
    ),
];

/// The constants that name several safe-area sides. `NONE` isn't one: the
/// empty set has no spelling codegen can write back.
const SIDE_GROUPS: &[(&str, &[&str])] =
    &[("ALL", &["TOP", "RIGHT", "BOTTOM", "LEFT"]), ("HORIZONTAL", &["RIGHT", "LEFT"]), ("VERTICAL", &["TOP", "BOTTOM"])];

/// The type and flags of an expression made only of flag constants of one
/// type (`SafeAreaSides::TOP | SafeAreaSides::BOTTOM`, which is how codegen
/// writes a set of two).
fn flag_constants(expr: &Expr) -> Option<(&'static str, Vec<&'static str>)> {
    match expr {
        Expr::Paren(p) => flag_constants(&p.expr),
        Expr::Group(g) => flag_constants(&g.expr),
        Expr::Binary(b) if matches!(b.op, BinOp::BitOr(_)) => {
            let (ty, mut flags) = flag_constants(&b.left)?;
            let (other, more) = flag_constants(&b.right)?;
            (ty == other).then(|| {
                more.into_iter().for_each(|f| {
                    if !flags.contains(&f) {
                        flags.push(f);
                    }
                });
                (ty, flags)
            })
        }
        Expr::Path(p) if p.qself.is_none() && p.path.segments.len() >= 2 => {
            let segs = &p.path.segments;
            let last = segs[segs.len() - 1].ident.to_string();
            let (ty, all) = FLAG_TYPES.iter().find(|(ty, _)| segs[segs.len() - 2].ident == ty)?;
            if let Some(flag) = all.iter().find(|f| **f == last) {
                return Some((ty, vec![flag]));
            }
            let (_, group) = SIDE_GROUPS.iter().find(|(name, _)| *ty == "SafeAreaSides" && *name == last)?;
            Some((ty, group.to_vec()))
        }
        _ => None,
    }
}

/// Lower `expr`, reporting a refusal into `cx` and returning `None` when it
/// has no form.
pub fn lower_val(expr: &Expr, scope: &Scope, cx: &mut Cx, at: &str, mode: Mode) -> Option<Val> {
    // One refusal for the whole expression, with all of it respelled:
    // `!compact && checked` is `compact.not().and(checked)`, not two halves.
    if let Some(s) = respell(expr, scope, cx).filter(|s| s.changed) {
        refuse_spelling(expr, &s, cx, at, mode);
        return None;
    }
    if let Some((_, flags)) = flag_constants(expr) {
        let items: Vec<Json> = flags.iter().map(|f| json!({ "choice": f })).collect();
        return Some(Val::plain(json!({ "list": items })));
    }
    match expr {
        Expr::Lit(l) => match lit(&l.lit) {
            Some(v) => Some(Val::plain(v)),
            None => {
                cx.refuse(at, mode.code_kind(), format!("the literal `{}` has no model form", tokens(expr)), expr.span());
                None
            }
        },
        Expr::Paren(p) => lower_val(&p.expr, scope, cx, at, mode),
        Expr::Group(g) => lower_val(&g.expr, scope, cx, at, mode),
        Expr::Block(b) if b.block.stmts.len() == 1 => match &b.block.stmts[0] {
            syn::Stmt::Expr(e, None) => lower_val(e, scope, cx, at, mode),
            _ => refuse_code(expr, cx, at, mode),
        },
        Expr::Path(p) if p.qself.is_none() => path(&p.path, scope, cx, at, mode),
        Expr::Field(f) => field(f, scope, cx, at, mode),
        Expr::Unary(u) => match u.op {
            UnOp::Not(_) => Some(Val::plain(json!({ "not": lower(&u.expr, scope, cx, at, mode)? }))),
            UnOp::Neg(_) => match &*u.expr {
                Expr::Lit(l) => match lit(&l.lit) {
                    Some(Json::Object(o)) if o.contains_key("number") => {
                        let n = o["number"].as_f64()?;
                        Some(Val::plain(json!({ "number": number(-n) })))
                    }
                    _ => refuse_code(expr, cx, at, mode),
                },
                _ => refuse_code(expr, cx, at, mode),
            },
            _ => refuse_code(expr, cx, at, mode),
        },
        Expr::Binary(b) => {
            let Some(op) = operator(&b.op) else {
                let kind = if is_handle(&b.left, scope, cx) || is_handle(&b.right, scope, cx) {
                    mode.handle_kind()
                } else {
                    mode.code_kind()
                };
                cx.refuse(
                    at,
                    kind,
                    format!("`{}` computes: arithmetic and comparison wait for pass 2's expression language", tokens(expr)),
                    expr.span(),
                );
                return None;
            };
            let l = lower(&b.left, scope, cx, at, mode);
            let r = lower(&b.right, scope, cx, at, mode);
            Some(Val::plain(form(op, vec![l?, r?])))
        }
        Expr::MethodCall(m) => method(m, scope, cx, at, mode),
        Expr::Call(c) => {
            let name = match &*c.func {
                Expr::Path(p) => p.path.segments.last().map(|s| s.ident.to_string()).unwrap_or_default(),
                _ => String::new(),
            };
            if name == "Some" && c.args.len() == 1 {
                return lower_val(&c.args[0], scope, cx, at, mode);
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
            let otherwise = lower_val(else_branch, scope, cx, at, mode);
            let (cond, then, otherwise) = (cond?, then?, otherwise?);
            Some(Val {
                handle: then.handle || otherwise.handle,
                json: form("select", vec![cond, then.json, otherwise.json]),
            })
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

/// `{op: [args…]}`.
fn form(op: &str, args: Vec<Json>) -> Json {
    let mut out = serde_json::Map::new();
    out.insert(op.to_string(), Json::Array(args));
    Json::Object(out)
}

/// The format's name for a Rust operator with a form.
fn operator(op: &BinOp) -> Option<&'static str> {
    Some(match op {
        BinOp::And(_) => "and",
        BinOp::Or(_) => "or",
        BinOp::Eq(_) => "eq",
        BinOp::Ne(_) => "ne",
        _ => return None,
    })
}

/// How many operands the combinator `method` takes, when it is one.
fn combinator(method: &str) -> Option<usize> {
    Some(match method {
        "not" | "is_some" | "is_empty" => 0,
        "and" | "or" | "eq" | "ne" => 1,
        "select" => 2,
        _ => return None,
    })
}

/// A method call: a combinator on a handle, `.is_some()` or `.is_empty()`
/// on a plain value, or `.into()`. [`respell`] has already refused a
/// combinator on a plain value and an operator on a handle.
fn method(m: &syn::ExprMethodCall, scope: &Scope, cx: &mut Cx, at: &str, mode: Mode) -> Option<Val> {
    let name = m.method.to_string();
    if m.turbofish.is_none() {
        if name == "into" && m.args.is_empty() {
            return lower_val(&m.receiver, scope, cx, at, mode);
        }
        if name == "clone" && m.args.is_empty() && is_item_read(&m.receiver, scope) {
            return lower_val(&m.receiver, scope, cx, at, mode);
        }
        if name == "is_set" && m.args.is_empty() && is_event(&m.receiver, scope, cx) {
            let event = lower(&m.receiver, scope, cx, at, mode)?;
            return Some(Val::plain(json!({ "is_set": event })));
        }
        if combinator(&name) == Some(m.args.len()) {
            let recv = lower_val(&m.receiver, scope, cx, at, mode);
            let args: Vec<Option<Json>> = m.args.iter().map(|a| lower(a, scope, cx, at, mode)).collect();
            let recv = recv?;
            let json = match name.as_str() {
                "not" => json!({ "not": recv.json }),
                "is_some" => json!({ "is_set": recv.json }),
                "is_empty" => json!({ "is_empty": recv.json }),
                op => {
                    let mut operands = vec![recv.json];
                    operands.extend(args.into_iter().collect::<Option<Vec<Json>>>()?);
                    form(op, operands)
                }
            };
            return Some(Val { json, handle: recv.handle });
        }
    }
    if is_handle(&m.receiver, scope, cx) {
        cx.refuse(
            at,
            mode.handle_kind(),
            format!(
                "calls `.{name}()` on the reactive value `{}`; what a declarative body may call on one is the combinators: {COMBINATORS}",
                tokens(&m.receiver)
            ),
            m.method.span(),
        );
    } else {
        cx.refuse(
            at,
            mode.code_kind(),
            format!("calls the method `.{name}()`, which is code; only `.is_some()`, `.is_empty()` and `.into()` lower on a plain value, and `.clone()` on a loop item"),
            m.method.span(),
        );
    }
    None
}

/// An expression in the spelling that lowers.
struct Spelled {
    text: String,
    handle: bool,
    /// Whether `text` differs in kind from what was written: a read
    /// dropped, an operator turned into a combinator, or the reverse.
    changed: bool,
    /// Whether a method can be called on `text` as it stands.
    atom: bool,
}

impl Spelled {
    fn receiver(&self) -> String {
        if self.atom {
            self.text.clone()
        } else {
            format!("({})", self.text)
        }
    }
}

/// How `expr` is spelled in the subset, for the operators, combinators and
/// reads whose spelling depends on what is a handle. `None` when `expr` has
/// no spelling, which its own refusal explains.
fn respell(expr: &Expr, scope: &Scope, cx: &Cx) -> Option<Spelled> {
    let sp = |text: String, handle: bool, changed: bool, atom: bool| Some(Spelled { text, handle, changed, atom });
    match expr {
        Expr::Paren(p) => respell(&p.expr, scope, cx),
        Expr::Group(g) => respell(&g.expr, scope, cx),
        Expr::Block(b) => block_expr(&b.block).and_then(|e| respell(e, scope, cx)),
        Expr::Path(p) => sp(tokens(expr), p.path.get_ident().is_some_and(|i| name_is_handle(&i.to_string(), scope, cx)), false, true),
        Expr::Unary(u) if matches!(u.op, UnOp::Not(_)) => {
            let e = respell(&u.expr, scope, cx)?;
            if e.handle {
                sp(format!("{}.not()", e.receiver()), true, true, true)
            } else {
                sp(format!("!{}", e.receiver()), false, e.changed, false)
            }
        }
        Expr::Binary(b) => {
            let op = operator(&b.op)?;
            let (l, r) = (respell(&b.left, scope, cx)?, respell(&b.right, scope, cx)?);
            if l.handle {
                sp(format!("{}.{op}({})", l.receiver(), r.text), true, true, true)
            } else if r.handle {
                // The receiver must be the handle; these four commute.
                sp(format!("{}.{op}({})", r.receiver(), l.text), true, true, true)
            } else {
                sp(format!("{} {} {}", l.receiver(), tokens(&b.op), r.receiver()), false, l.changed || r.changed, false)
            }
        }
        Expr::MethodCall(m) if m.turbofish.is_none() => {
            let recv = respell(&m.receiver, scope, cx)?;
            let args = m.args.iter().map(|a| respell(a, scope, cx)).collect::<Option<Vec<_>>>()?;
            let name = m.method.to_string();
            let changed = recv.changed || args.iter().any(|a| a.changed);
            match (name.as_str(), args.as_slice()) {
                // A read, or a copy of what is already `Copy`.
                ("get" | "get_untracked" | "peek" | "clone", []) if recv.handle => {
                    sp(recv.text, true, true, recv.atom)
                }
                ("clone", []) if is_item_read(&m.receiver, scope) => sp(format!("{}.clone()", recv.text), false, false, true),
                ("is_none", []) if recv.handle => sp(format!("{}.is_some().not()", recv.receiver()), true, true, true),
                ("is_none", []) => sp(format!("!{}.is_some()", recv.receiver()), false, true, false),
                ("into", []) => sp(format!("{}.into()", recv.receiver()), recv.handle, changed, true),
                ("is_set", []) if is_event(&m.receiver, scope, cx) => sp(tokens(expr), false, false, true),
                ("is_some" | "is_empty", []) => sp(format!("{}.{name}()", recv.receiver()), recv.handle, changed, true),
                (_, _) if combinator(&name) == Some(args.len()) && recv.handle => {
                    let list: Vec<&str> = args.iter().map(|a| a.text.as_str()).collect();
                    sp(format!("{}.{name}({})", recv.receiver(), list.join(", ")), true, changed, true)
                }
                // A combinator on a plain value: the operators.
                ("not", []) => sp(format!("!{}", recv.receiver()), false, true, false),
                ("select", [a, b]) => {
                    sp(format!("if {} {{ {} }} else {{ {} }}", recv.text, a.text, b.text), a.handle || b.handle, true, false)
                }
                (op @ ("and" | "or" | "eq" | "ne"), [a]) => {
                    if a.handle {
                        return sp(format!("{}.{op}({})", a.receiver(), recv.text), true, true, true);
                    }
                    let rust = match op {
                        "and" => "&&",
                        "or" => "||",
                        "eq" => "==",
                        _ => "!=",
                    };
                    sp(format!("{} {rust} {}", recv.receiver(), a.receiver()), false, true, false)
                }
                _ => None,
            }
        }
        Expr::If(i) if !matches!(&*i.cond, Expr::Let(_)) => {
            let cond = respell(&i.cond, scope, cx)?;
            let then = block_expr(&i.then_branch).and_then(|e| respell(e, scope, cx))?;
            let otherwise = respell(&i.else_branch.as_ref()?.1, scope, cx)?;
            if cond.handle {
                return sp(format!("{}.select({}, {})", cond.receiver(), then.text, otherwise.text), true, true, true);
            }
            sp(
                format!("if {} {{ {} }} else {{ {} }}", cond.text, then.text, otherwise.text),
                then.handle || otherwise.handle,
                cond.changed || then.changed || otherwise.changed,
                false,
            )
        }
        // A literal, a loop item's field, a call: plain, and lowered (or
        // refused) as written.
        _ => sp(tokens(expr), false, false, matches!(expr, Expr::Lit(_) | Expr::Field(_) | Expr::Call(_))),
    }
}

fn refuse_spelling(expr: &Expr, s: &Spelled, cx: &mut Cx, at: &str, mode: Mode) {
    let written = tokens(expr);
    let (kind, message) = if !s.handle {
        (mode.code_kind(), format!("`{written}` on plain values is plain Rust: write `{}`", s.text))
    } else if s.text.contains('(') {
        (
            ReasonKind::ReactiveRead,
            format!("`{written}` reads a reactive value once; the combinator that follows it is `{}`", s.text),
        )
    } else {
        (
            ReasonKind::ReactiveRead,
            format!(
                "`{written}` reads a reactive value once; pass `{}` itself, and build conditions from it with the combinators: {COMBINATORS}",
                s.text
            ),
        )
    };
    cx.refuse(at, kind, message, expr.span());
}

/// Whether the name is bound to a `Reactive` handle.
fn name_is_handle(name: &str, scope: &Scope, cx: &Cx) -> bool {
    if scope.args.contains_key(name) || scope.slot_aliases.contains_key(name) {
        return false;
    }
    if let Some(v) = scope.aliases.get(name) {
        return v.handle;
    }
    if scope.items.iter().any(|i| i == name) {
        return false;
    }
    match cx.lets.get(name) {
        Some(v) => v.as_ref().is_some_and(|v| v.handle),
        None => cx.handles.contains(name),
    }
}

/// Whether `expr` reads a loop item or one of its fields. Such a read may
/// be written `.clone()`, which is the same read: a row holds its item by
/// value, so a second use of a `String` needs a copy to compile.
fn is_item_read(expr: &Expr, scope: &Scope) -> bool {
    let named = |e: &Expr| matches!(e, Expr::Path(p) if p.path.get_ident().is_some_and(|i| scope.items.iter().any(|n| i == n)));
    match expr {
        Expr::Paren(p) => is_item_read(&p.expr, scope),
        Expr::Field(f) => named(&f.base),
        _ => named(expr),
    }
}

/// Whether `expr` names an event prop.
fn is_event(expr: &Expr, scope: &Scope, cx: &Cx) -> bool {
    match expr {
        Expr::Paren(p) => is_event(&p.expr, scope, cx),
        Expr::Path(p) => p.path.get_ident().map(|i| i.to_string()).is_some_and(|n| {
            matches!(cx.props.get(&n), Some(PropRole::Event { .. }))
                && !scope.args.contains_key(&n)
                && !scope.items.contains(&n)
                && !scope.aliases.contains_key(&n)
        }),
        _ => false,
    }
}

/// Whether `expr` is a handle, as far as the subset's spellings tell.
fn is_handle(expr: &Expr, scope: &Scope, cx: &Cx) -> bool {
    respell(expr, scope, cx).is_some_and(|s| s.handle)
}

/// The one expression a block is, if it is one.
fn block_expr(b: &syn::Block) -> Option<&Expr> {
    match b.stmts.as_slice() {
        [syn::Stmt::Expr(e, None)] => Some(e),
        _ => None,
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

/// Why `styles` can't be read as a value.
const STYLES_USE: &str = "`styles` is not a value of the definition; the only thing a declarative body does with it is \
                          `.overridden(styles.<slot>.as_ref())` on each binding of its own slots";

fn path(p: &syn::Path, scope: &Scope, cx: &mut Cx, at: &str, mode: Mode) -> Option<Val> {
    if let Some(ident) = p.get_ident() {
        let name = ident.to_string();
        if let Some(i) = scope.args.get(&name) {
            return Some(Val::plain(json!({ "arg": i })));
        }
        if let Some(v) = scope.aliases.get(&name) {
            return Some(v.clone());
        }
        if let Some(slot) = scope.slot_aliases.get(&name) {
            return Some(Val::plain(json!({ "prop": slot })));
        }
        if scope.items.iter().any(|i| *i == name) {
            return Some(Val::plain(json!({ "item": name })));
        }
        if let Some(v) = cx.lets.get(&name) {
            // A refused `let` was reported where it was bound.
            return v.clone();
        }
        if cx.props.contains_key(&name) {
            return Some(Val { handle: cx.handles.contains(&name), json: json!({ "prop": cx.json_name(&name) }) });
        }
        if cx.is_styles(&name, scope) {
            cx.refuse(at, ReasonKind::SheetNotData, STYLES_USE, ident.span());
            return None;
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
        Some(Ok(v)) => Some(Val::plain(v)),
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

fn field(f: &syn::ExprField, scope: &Scope, cx: &mut Cx, at: &str, mode: Mode) -> Option<Val> {
    let syn::Member::Named(member) = &f.member else {
        return refuse_code(&Expr::Field(f.clone()), cx, at, mode);
    };
    if let Expr::Path(p) = &*f.base {
        if let Some(ident) = p.path.get_ident() {
            let name = ident.to_string();
            if scope.items.iter().any(|i| *i == name) {
                return Some(Val::plain(json!({ "item": name, "field": member.to_string() })));
            }
            if let Some(i) = scope.args.get(&name) {
                return Some(Val::plain(json!({ "arg": i, "field": member.to_string() })));
            }
            if cx.is_styles(&name, scope) {
                cx.refuse(at, ReasonKind::SheetNotData, STYLES_USE, f.span());
                return None;
            }
        }
    }
    cx.refuse(
        at,
        mode.code_kind(),
        format!("`{}`: only a loop item's field can be read, or in a handler its payload's", tokens(f)),
        f.span(),
    );
    None
}

fn block_value(b: &syn::Block, scope: &Scope, cx: &mut Cx, at: &str, mode: Mode) -> Option<Val> {
    match block_expr(b) {
        Some(e) => lower_val(e, scope, cx, at, mode),
        None => {
            cx.refuse(at, mode.code_kind(), "an `if` branch that is not one value", b.span());
            None
        }
    }
}

fn refuse_code(expr: &Expr, cx: &mut Cx, at: &str, mode: Mode) -> Option<Val> {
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
