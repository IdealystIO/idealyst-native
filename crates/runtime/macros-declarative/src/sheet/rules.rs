//! Rule values: a Rust expression in a sheet block to its model value
//! (§3.5's value forms), read against the property's shape.
//!
//! | Rust | JSON |
//! |---|---|
//! | `t.color.text_muted()`, `t.accent().soft_bg()` | `{"token": "color-text-muted"}`: the accessor path in kebab case |
//! | `t.intent("brand").solid_bg()` | `{"token": "intent-brand-solid-bg"}` (a literal tone key, WP-Y) |
//! | `Tokenized::token("name", fallback)` | `{"token": "name"}` |
//! | `8.0` / `8` on a length | `{"px": 8}` (`From<f32>`/`From<i32>` are `Length::Px`) |
//! | `Length::Px(8.0)`, `Length::pct(50.0)`, `Length::vh(100.0)`, `Length::Auto` | `{"px": 8}`, `{"percent": 50}`, `{"vh": 100}`, `{"auto": true}` |
//! | `Color("#fff".into())`, `"#fff".into()` | `{"color": "#fff"}` |
//! | `0.5` on a number | `{"number": 0.5}` |
//! | `FlexDirection::Row` | `{"choice": "Row"}` (style enums keep the variant name, as the manifest lists them) |
//! | `Shadow { x: 0.0, … color: t.color.shadow() }`, `vec![Transform::TranslateY(Length::pct(-50.0))]` | the struct, list or variant as JSON (§3.5), each field read against its own shape |
//!
//! Anything else (a function call, a constant, arithmetic, an `if`) is
//! code, refused as `sheet_not_data`. So is a tone key that isn't a
//! literal: a sheet block has no tone in scope, and the template form
//! (`intent-{tone}-solid-bg`) waits for a framework form that binds one.
//!
//! The lowering also runs as a cheap yes/no check in every build
//! (`Lx::emit` false), where it builds no JSON: every place that would
//! build a value calls [`Lx::out`], which skips the closure.

use design_manifest::{snake_case, Payload, Shape, TypeSchema};
use proc_macro2::Span;
use serde_json::{json, Map, Value as Json};
use syn::spanned::Spanned;
use syn::{Expr, Ident, Lit, UnOp};

use super::grammar::Block;
use super::shapes::Shapes;
use crate::value::{number, tokens};
use crate::{Reason, ReasonKind};

/// The shorthands `stylesheet!` accepts, and the fields each sets, in the
/// macro's order (`expand_field`). Stored expanded (§3.5).
pub const SHORTHANDS: &[(&str, &[&str])] = &[
    ("padding", &["padding_top", "padding_right", "padding_bottom", "padding_left"]),
    ("padding_horizontal", &["padding_left", "padding_right"]),
    ("padding_vertical", &["padding_top", "padding_bottom"]),
    ("margin", &["margin_top", "margin_right", "margin_bottom", "margin_left"]),
    ("margin_horizontal", &["margin_left", "margin_right"]),
    ("margin_vertical", &["margin_top", "margin_bottom"]),
    (
        "border_radius",
        &["border_top_left_radius", "border_top_right_radius", "border_bottom_left_radius", "border_bottom_right_radius"],
    ),
    ("border_width", &["border_top_width", "border_right_width", "border_bottom_width", "border_left_width"]),
    ("border_color", &["border_top_color", "border_right_color", "border_bottom_color", "border_left_color"]),
    ("hit_slop", &["hit_slop_top", "hit_slop_right", "hit_slop_bottom", "hit_slop_left"]),
    ("hit_slop_horizontal", &["hit_slop_left", "hit_slop_right"]),
    ("hit_slop_vertical", &["hit_slop_top", "hit_slop_bottom"]),
];

/// The fields `name` sets: itself, or a shorthand's fields.
pub fn expand(name: &str) -> Vec<String> {
    match SHORTHANDS.iter().find(|(s, _)| *s == name) {
        Some((_, fields)) => fields.iter().map(|f| f.to_string()).collect(),
        None => vec![name.to_string()],
    }
}

/// A token's runtime name from its accessor path: `["color", "text_muted"]`
/// → `color-text-muted`, as `#[derive(Tokens)]` names it. A tone group's
/// key is one segment (`["intent", "brand", "solid_bg"]` →
/// `intent-brand-solid-bg`); the format's template key `{tone}` goes
/// through the same join. A raw identifier loses its `r#`, as the derive
/// drops it (`["r#type", "body_size"]` → `type-body-size`), so a group
/// named after a keyword (`pub r#type: …`, the spelling design codegen
/// writes) reads back as its model name.
pub fn token_name(path: &[&str]) -> String {
    path.iter().map(|s| s.trim_start_matches("r#").replace('_', "-")).collect::<Vec<_>>().join("-")
}

/// The lowering's state for one sheet declaration.
pub struct Lx<'a> {
    pub shapes: &'a Shapes,
    /// Build JSON (catalog builds) or only decide yes or no.
    pub emit: bool,
    pub reasons: Vec<Reason>,
}

impl Lx<'_> {
    /// `f()`, or `null` when not emitting.
    pub fn out(&self, f: impl FnOnce() -> Json) -> Json {
        if self.emit {
            f()
        } else {
            Json::Null
        }
    }

    pub fn refuse(&mut self, at: &str, message: impl Into<String>, span: Span) {
        self.reasons.push(Reason::new(at, ReasonKind::SheetNotData, message, span));
    }

    /// One rules block, shorthands expanded. `at` is the block's place
    /// (`BadgeStyles.root.base`).
    pub fn rules(&mut self, block: &Block, at: &str) -> Map<String, Json> {
        let mut out = Map::new();
        for (field, expr) in &block.fields {
            let name = field.to_string();
            let here = format!("{at}.{name}");
            let fields = expand(&name);
            let Some(shape) = self.shapes.properties.get(&fields[0]).cloned() else {
                self.refuse(&here, format!("`{name}` is not a style property the manifest lists"), field.span());
                continue;
            };
            if let Some(v) = self.value(expr, &shape, true, &block.binding, &here) {
                for f in fields {
                    out.insert(f, v.clone());
                }
            }
        }
        out
    }

    /// `expr` as a value of `shape`. `top` is true for a property's whole
    /// value (scalars are wrapped there: `{"number": n}`).
    pub fn value(&mut self, expr: &Expr, shape: &Shape, top: bool, b: &Ident, at: &str) -> Option<Json> {
        let expr = strip(expr);
        match shape {
            Shape::Tokenized { of } => match self.token(expr, b, at) {
                Token::Name(name) => Some(self.out(|| json!({ "token": name }))),
                Token::Refused => None,
                Token::No => self.value(expr, of, top, b, at),
            },
            Shape::Option { of } => match expr {
                Expr::Path(p) if p.path.is_ident("None") => Some(Json::Null),
                _ => match some_arg(expr) {
                    Some(inner) => self.value(inner, of, top, b, at),
                    None => self.value(expr, of, top, b, at),
                },
            },
            Shape::Color => match color(expr) {
                Some(c) => Some(self.out(|| json!({ "color": c }))),
                None => self.code(expr, at),
            },
            Shape::Number { integer } => match num(expr) {
                Some(n) if *integer && n.fract() != 0.0 => {
                    self.refuse(at, format!("`{}` is not a whole number", tokens(expr)), expr.span());
                    None
                }
                Some(n) => Some(self.out(|| if top { json!({ "number": number(n) }) } else { number(n) })),
                None => self.code(expr, at),
            },
            Shape::Bool => match expr {
                Expr::Lit(l) if matches!(l.lit, Lit::Bool(_)) => {
                    let Lit::Bool(v) = &l.lit else { unreachable!() };
                    let v = v.value;
                    Some(self.out(|| if top { json!({ "bool": v }) } else { json!(v) }))
                }
                _ => self.code(expr, at),
            },
            Shape::Text => match expr {
                Expr::Lit(l) if matches!(l.lit, Lit::Str(_)) => {
                    let Lit::Str(s) = &l.lit else { unreachable!() };
                    let s = s.value();
                    Some(self.out(|| if top { json!({ "text": s }) } else { json!(s) }))
                }
                _ => self.code(expr, at),
            },
            Shape::List { of } => {
                let Some(items) = list_items(expr) else { return self.code(expr, at) };
                let mut out = Vec::new();
                for (i, item) in items.iter().enumerate() {
                    out.push(self.value(item, of, false, b, &format!("{at}[{i}]"))?);
                }
                Some(self.out(|| Json::Array(out)))
            }
            Shape::Tuple { items } => match expr {
                Expr::Tuple(t) if t.elems.len() == items.len() => {
                    let mut out = Vec::new();
                    for (i, (e, s)) in t.elems.iter().zip(items).enumerate() {
                        out.push(self.value(e, s, false, b, &format!("{at}[{i}]"))?);
                    }
                    Some(self.out(|| Json::Array(out)))
                }
                _ => self.code(expr, at),
            },
            Shape::Named { name } => match self.shapes.types.get(name) {
                Some(schema) => self.named(expr, name, schema, b, at),
                None => self.code(expr, at),
            },
            Shape::Unit | Shape::Map { .. } => self.code(expr, at),
        }
    }

    fn named(&mut self, expr: &Expr, name: &str, schema: &TypeSchema, b: &Ident, at: &str) -> Option<Json> {
        match schema {
            TypeSchema::Enum { variants } if variants.iter().all(|v| v.payload == Payload::Unit) => {
                match type_variant(expr, name) {
                    Some(v) if variants.iter().any(|x| x.name == v) => Some(self.out(|| json!({ "choice": v }))),
                    _ => self.code(expr, at),
                }
            }
            TypeSchema::Enum { variants } => {
                // `Length` takes a bare number: `From<f32>`/`From<i32>` are `Px`.
                if name == "Length" {
                    if let Some(n) = num(expr) {
                        return Some(self.out(|| json!({ "px": number(n) })));
                    }
                }
                let (variant, args, fields) = match expr {
                    Expr::Path(_) => (type_variant(expr, name), None, None),
                    Expr::Call(c) => (type_variant(&c.func, name), Some(&c.args), None),
                    Expr::Struct(s) if s.rest.is_none() && s.path.segments.len() >= 2 => {
                        let segs: Vec<String> = s.path.segments.iter().map(|x| x.ident.to_string()).collect();
                        let v = (segs[segs.len() - 2] == name).then(|| segs[segs.len() - 1].clone());
                        (v, None, Some(s))
                    }
                    _ => (None, None, None),
                };
                let Some(written) = variant else { return self.code(expr, at) };
                // A variant by name, or a constructor fn named like it
                // (`Length::vh`), or `Length::pct`.
                let found = variants.iter().find(|v| {
                    v.name == written || snake_case(&v.name) == written || (name == "Length" && written == "pct" && v.name == "Percent")
                });
                let Some(v) = found else { return self.code(expr, at) };
                let key = snake_case(&v.name);
                let payload = match (&v.payload, args, fields) {
                    (Payload::Unit, None, None) => Json::Bool(true),
                    (Payload::Newtype { of }, Some(a), None) if a.len() == 1 => self.value(&a[0], of, false, b, &format!("{at}.{key}"))?,
                    (Payload::Tuple { items }, Some(a), None) if a.len() == items.len() => {
                        let mut out = Vec::new();
                        for (i, (e, s)) in a.iter().zip(items).enumerate() {
                            out.push(self.value(e, s, false, b, &format!("{at}.{key}[{i}]"))?);
                        }
                        Json::Array(out)
                    }
                    (Payload::Struct { fields: decl }, None, Some(s)) => self.fields(s, decl, b, &format!("{at}.{key}"))?,
                    _ => return self.code(expr, at),
                };
                Some(self.out(|| {
                    let mut o = Map::new();
                    o.insert(key, payload);
                    Json::Object(o)
                }))
            }
            TypeSchema::Struct { fields } => match expr {
                Expr::Struct(s) if s.rest.is_none() && s.path.segments.last().is_some_and(|l| l.ident == name) => {
                    self.fields(s, fields, b, at)
                }
                _ => self.code(expr, at),
            },
            TypeSchema::TupleStruct { items } => match expr {
                Expr::Call(c) if is_type(&c.func, name) && c.args.len() == items.len() => {
                    let mut out = Vec::new();
                    for (i, (e, s)) in c.args.iter().zip(items).enumerate() {
                        out.push(self.value(e, s, false, b, &format!("{at}[{i}]"))?);
                    }
                    Some(self.out(|| Json::Array(out)))
                }
                _ => self.code(expr, at),
            },
            TypeSchema::Newtype { of } => match expr {
                Expr::Call(c) if is_type(&c.func, name) && c.args.len() == 1 => self.value(&c.args[0], of, false, b, at),
                _ => self.code(expr, at),
            },
            TypeSchema::Flags { .. } => self.code(expr, at),
        }
    }

    /// A struct literal's fields; `None` fields are left out, as the model
    /// allows for an `Option`.
    fn fields(&mut self, s: &syn::ExprStruct, decl: &[design_manifest::Field], b: &Ident, at: &str) -> Option<Json> {
        let mut out = Map::new();
        let mut ok = true;
        for fv in &s.fields {
            let syn::Member::Named(member) = &fv.member else { return self.code(&Expr::Struct(s.clone()), at) };
            let fname = member.to_string();
            let Some(f) = decl.iter().find(|f| f.name == fname) else {
                return self.code(&Expr::Struct(s.clone()), at);
            };
            match self.value(&fv.expr, &f.shape, false, b, &format!("{at}.{fname}")) {
                Some(Json::Null) => {}
                Some(v) => {
                    out.insert(fname, v);
                }
                None => ok = false,
            }
        }
        ok.then(|| self.out(|| Json::Object(out)))
    }

    fn code(&mut self, expr: &Expr, at: &str) -> Option<Json> {
        self.refuse(
            at,
            format!(
                "`{}` is code, not a value the format holds: a sheet's rules are literals and token reads (`t.group.token()`)",
                tokens(expr)
            ),
            expr.span(),
        );
        None
    }

    /// Whether `expr` reads a token, and its name.
    fn token(&mut self, expr: &Expr, b: &Ident, at: &str) -> Token {
        if let Expr::Call(c) = expr {
            if is_path(&c.func, &["Tokenized", "token"]) && c.args.len() == 2 {
                if let Expr::Lit(syn::ExprLit { lit: Lit::Str(s), .. }) = strip(&c.args[0]) {
                    return Token::Name(s.value());
                }
            }
            return Token::No;
        }
        let Expr::MethodCall(_) = expr else { return Token::No };
        let mut path: Vec<String> = Vec::new();
        let mut e = expr;
        loop {
            match e {
                Expr::MethodCall(m) if m.args.is_empty() && m.turbofish.is_none() => {
                    path.push(m.method.to_string());
                    e = &m.receiver;
                }
                Expr::MethodCall(m) if m.args.len() == 1 && m.turbofish.is_none() => {
                    // A tone group: `t.intent("brand")`.
                    match strip(&m.args[0]) {
                        Expr::Lit(syn::ExprLit { lit: Lit::Str(s), .. }) => {
                            path.push(s.value());
                            path.push(m.method.to_string());
                            e = &m.receiver;
                        }
                        other => {
                            self.refuse(
                                at,
                                format!(
                                    "the tone `{}` is not a literal key: a sheet names a tone as a literal \
                                     (`{}(\"brand\")`); a sheet arm bound to a tone prop needs a framework form \
                                     that doesn't exist yet",
                                    tokens(other),
                                    m.method
                                ),
                                other.span(),
                            );
                            return Token::Refused;
                        }
                    }
                }
                Expr::Field(f) => match &f.member {
                    syn::Member::Named(n) => {
                        path.push(n.to_string());
                        e = &f.base;
                    }
                    syn::Member::Unnamed(_) => return Token::No,
                },
                Expr::Paren(p) => e = &p.expr,
                Expr::Path(p) if p.path.is_ident(b) => break,
                _ => return Token::No,
            }
        }
        path.reverse();
        let refs: Vec<&str> = path.iter().map(String::as_str).collect();
        Token::Name(token_name(&refs))
    }
}

enum Token {
    /// Not a token read: lower it as a literal.
    No,
    Name(String),
    /// A token read that can't lower (reported).
    Refused,
}

/// Parens, invisible groups and `.into()` (a conversion, not a computation).
fn strip(e: &Expr) -> &Expr {
    match e {
        Expr::Paren(p) => strip(&p.expr),
        Expr::Group(g) => strip(&g.expr),
        Expr::MethodCall(m) if m.method == "into" && m.args.is_empty() => strip(&m.receiver),
        _ => e,
    }
}

fn some_arg(e: &Expr) -> Option<&Expr> {
    match e {
        Expr::Call(c) if c.args.len() == 1 && matches!(&*c.func, Expr::Path(p) if p.path.is_ident("Some")) => Some(&c.args[0]),
        _ => None,
    }
}

/// A number literal, possibly negated.
fn num(e: &Expr) -> Option<f64> {
    match strip(e) {
        Expr::Lit(l) => match &l.lit {
            Lit::Int(i) => i.base10_parse::<i64>().ok().map(|n| n as f64),
            Lit::Float(f) => f.base10_parse::<f64>().ok(),
            _ => None,
        },
        Expr::Unary(u) if matches!(u.op, UnOp::Neg(_)) => num(&u.expr).map(|n| -n),
        _ => None,
    }
}

/// A colour literal: `"#fff"`, `Color("#fff".into())`, `Color::from("#fff")`,
/// `String::from("#fff")`, `"#fff".to_string()`.
fn color(e: &Expr) -> Option<String> {
    match strip(e) {
        Expr::Lit(syn::ExprLit { lit: Lit::Str(s), .. }) => Some(s.value()),
        Expr::Call(c) if c.args.len() == 1 => {
            let ok = match &*c.func {
                Expr::Path(p) => {
                    let segs: Vec<String> = p.path.segments.iter().map(|s| s.ident.to_string()).collect();
                    segs.last().is_some_and(|l| l == "Color")
                        || segs.ends_with(&["Color".into(), "from".into()])
                        || segs.ends_with(&["String".into(), "from".into()])
                }
                _ => false,
            };
            if ok {
                color(&c.args[0])
            } else {
                None
            }
        }
        Expr::MethodCall(m) if m.args.is_empty() && (m.method == "to_string" || m.method == "to_owned") => color(&m.receiver),
        _ => None,
    }
}

/// `vec![a, b]` or `[a, b]`.
fn list_items(e: &Expr) -> Option<Vec<Expr>> {
    match e {
        Expr::Array(a) => Some(a.elems.iter().cloned().collect()),
        Expr::Macro(m) if m.mac.path.is_ident("vec") => m
            .mac
            .parse_body_with(syn::punctuated::Punctuated::<Expr, syn::Token![,]>::parse_terminated)
            .ok()
            .map(|p| p.into_iter().collect()),
        _ => None,
    }
}

/// `…::Type::Variant` (a path, or a call's function) → `Variant`.
fn type_variant(e: &Expr, ty: &str) -> Option<String> {
    let Expr::Path(p) = e else { return None };
    let segs: Vec<String> = p.path.segments.iter().map(|s| s.ident.to_string()).collect();
    (segs.len() >= 2 && segs[segs.len() - 2] == ty).then(|| segs[segs.len() - 1].clone())
}

fn is_type(e: &Expr, ty: &str) -> bool {
    matches!(e, Expr::Path(p) if p.path.segments.last().is_some_and(|s| s.ident == ty))
}

fn is_path(e: &Expr, tail: &[&str]) -> bool {
    let Expr::Path(p) = e else { return false };
    let segs: Vec<String> = p.path.segments.iter().map(|s| s.ident.to_string()).collect();
    segs.len() >= tail.len() && segs[segs.len() - tail.len()..].iter().zip(tail).all(|(a, b)| a == b)
}
