//! A theme's values as data: the body of a `#[theme]` fn
//! (docs/specs/3868-design-primitives.md §9.7), and of the consts and private
//! fns it is written with.
//!
//! ```text
//!   #[theme(name, mode, scheme)] fn ──lower_theme──▶ Lowered { json, refusals }
//! ```
//!
//! A macro sees one fn, so the tree still names what it can't look up: a
//! const, a base's fn, which fields are tokens. The reader that has every
//! crate's source (design-source) resolves those. The nodes, each with the
//! `line` it is on:
//!
//! | Node | Rust |
//! |---|---|
//! | `{"struct": {field: node, …}, "base": node}` | a struct literal, `..base` |
//! | `{"text": "#1E1E1D"}`, `{"number": 4.0}` | a literal, `.into()` or not |
//! | `{"color": node}` | `Color(…)` |
//! | `{"px": node}`, `{"pct": node}`, `{"full": true}` | `Length::Px`, `Percent`, `Full` |
//! | `{"named": node, "value": node}` | `Tokenized::token(name, value)` |
//! | `{"formula": "mix(color.border, black, 10%)"}` | `derived!` |
//! | `{"tones": [[key, node], …]}` | `ToneGroup::new().tone(key, …)` |
//! | `{"tones": [[key, node], …], "base": node}` | `light.intent.tone(key, …)` |
//! | `{"ref": "SPACING"}` | a const |
//! | `{"call": "acme_light", "args": [node, …]}` | a call |
//! | `{"get": node, "field": "color"}` | `light.color` |
//! | `{"param": "bg"}` | a private fn's own argument |
//! | `{"refused": reason}` | anything else |
//!
//! A `let` is substituted where it is used, and a token newtype around a
//! value is that value.
//!
//! What isn't data is refused with a [`Refusal`] saying which field it is
//! in: a `#[tokens(skip)]` field isn't a token and may hold any expression,
//! and only the token set says which those are. The macro asks it at compile
//! time ([`refused_check`]); the reader finds the `refused` node.

use std::collections::BTreeMap;

use proc_macro2::{Span, TokenStream};
use quote::{quote, quote_spanned};
use serde_json::{json, Map, Value as Json};
use syn::parse::Parser;
use syn::spanned::Spanned;

use crate::formula::Formula;

/// `#[theme(…)]`'s arguments.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ThemeArgs {
    pub name: String,
    pub mode: String,
    /// `light` or `dark`; `None` for a mode only chosen by name.
    pub scheme: Option<String>,
    /// `system` or one of the theme's modes.
    pub default_mode: Option<String>,
}

impl ThemeArgs {
    pub fn parse(tokens: TokenStream) -> syn::Result<ThemeArgs> {
        let mut found: BTreeMap<String, String> = BTreeMap::new();
        let parser = syn::meta::parser(|meta| {
            let Some(key) = ["name", "mode", "scheme", "default_mode"].into_iter().find(|k| meta.path.is_ident(k)) else {
                return Err(meta.error("unknown `theme` argument; expected `name`, `mode`, `scheme` or `default_mode`, each `= \"…\"`"));
            };
            let lit: syn::LitStr = meta.value()?.parse()?;
            let value = lit.value();
            if key == "scheme" && value != "light" && value != "dark" {
                return Err(syn::Error::new(lit.span(), "a mode's scheme is \"light\" or \"dark\"; leave it out for a mode only chosen by name"));
            }
            let first = value.starts_with(|c: char| c.is_ascii_lowercase());
            if !first || !value.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '_')) {
                return Err(syn::Error::new(lit.span(), format!("a theme's `{key}` is lower case letters, digits, `-` and `_`, from a letter")));
            }
            match found.insert(key.to_string(), value) {
                Some(_) => Err(meta.error(format!("`{key}` is given twice"))),
                None => Ok(()),
            }
        });
        parser.parse2(tokens)?;
        let mut required = |key: &str| {
            found.remove(key).ok_or_else(|| {
                syn::Error::new(Span::call_site(), format!("`#[theme]` needs `{key}`: `#[theme(name = \"acme\", mode = \"light\", scheme = \"light\")]`"))
            })
        };
        let (name, mode) = (required("name")?, required("mode")?);
        Ok(ThemeArgs { name, mode, scheme: found.remove("scheme"), default_mode: found.remove("default_mode") })
    }
}

/// What a theme's value can't hold.
#[derive(Clone, Debug)]
pub struct Refusal {
    /// The fields it is in, from the fn's return type down. Empty when it
    /// is the whole value.
    pub path: Vec<String>,
    pub message: String,
    pub span: Span,
}

impl Refusal {
    /// The reason, after the field it is about.
    pub fn text(&self) -> String {
        match self.path.is_empty() {
            true => self.message.clone(),
            false => format!("`{}`: {}", self.path.join("."), self.message),
        }
    }
}

/// A value as data, with what wasn't.
#[derive(Clone, Debug)]
pub struct Lowered {
    pub json: Json,
    pub refusals: Vec<Refusal>,
}

/// A fn's body: `let`s, then the value. `params` are its arguments' names.
pub fn lower_fn(block: &syn::Block, params: &[String]) -> Lowered {
    let mut cx = Cx { params, lets: Vec::new() };
    cx.block(block)
}

/// A const's value.
pub fn lower_const(value: &syn::Expr) -> Lowered {
    Cx { params: &[], lets: Vec::new() }.expr(value)
}

/// What a `#[theme]` fn registers: its arguments, what it returns and its
/// value. A fn that isn't a theme's shape is an error.
pub fn lower_theme(args: &ThemeArgs, item: &syn::ItemFn) -> syn::Result<Lowered> {
    let sig = &item.sig;
    if let Some(arg) = sig.inputs.first() {
        return Err(syn::Error::new(arg.span(), "a `#[theme]` fn takes no arguments: its value is the mode's"));
    }
    if !sig.generics.params.is_empty() || sig.asyncness.is_some() {
        return Err(syn::Error::new(sig.ident.span(), "a `#[theme]` fn is a plain `fn`: not generic, not `async`"));
    }
    let returns = match &sig.output {
        syn::ReturnType::Type(_, ty) => type_path(ty),
        syn::ReturnType::Default => None,
    };
    let Some(returns) = returns else {
        return Err(syn::Error::new(sig.span(), "a `#[theme]` fn returns its token set, a `#[derive(Tokens)]` struct"));
    };
    let mut body = lower_fn(&item.block, &[]);
    let mut json = Map::new();
    json.insert("kind".into(), "theme".into());
    json.insert("theme".into(), args.name.clone().into());
    json.insert("mode".into(), args.mode.clone().into());
    if let Some(scheme) = &args.scheme {
        json.insert("scheme".into(), scheme.clone().into());
    }
    if let Some(mode) = &args.default_mode {
        json.insert("default_mode".into(), mode.clone().into());
    }
    json.insert("returns".into(), returns.into());
    json.insert("value".into(), body.json);
    body.json = Json::Object(json);
    Ok(body)
}

/// `json` without the lines, which only a reader of the source uses: what a
/// catalog holds, so that moving a theme in its file changes nothing there.
pub fn without_lines(mut json: Json) -> Json {
    fn strip(v: &mut Json) {
        match v {
            Json::Array(a) => a.iter_mut().for_each(strip),
            Json::Object(o) => {
                // A field named `line` holds a node.
                if o.get("line").is_some_and(Json::is_u64) {
                    o.remove("line");
                }
                o.values_mut().for_each(strip);
            }
            _ => {}
        }
    }
    strip(&mut json);
    json
}

/// A path type as written, without its generic arguments; `None` for any
/// other type.
pub fn type_path(ty: &syn::Type) -> Option<String> {
    match ty {
        syn::Type::Path(p) if p.qself.is_none() => Some(path_text(&p.path)),
        syn::Type::Group(g) => type_path(&g.elem),
        syn::Type::Paren(p) => type_path(&p.elem),
        _ => None,
    }
}

/// One compile error per refusal, at its place, unless the field it is in is
/// `#[tokens(skip)]`. `returns` is the fn's return type, `Self` included: the
/// checks go into the fn's own body.
pub fn refused_check(returns: &syn::Type, refusals: &[Refusal]) -> TokenStream {
    let checks = refusals.iter().map(|r| {
        let (path, message) = (&r.path, &r.message);
        if path.is_empty() {
            return quote_spanned!(r.span=> ::core::compile_error!(#message););
        }
        let message = r.text();
        // An array's length: `cargo check` evaluates it, and it may name `Self`.
        quote_spanned! {r.span=>
            let _: [(); 0] = [(); ::runtime_vocabulary::tokens::__theme_value(
                <#returns as ::runtime_vocabulary::tokens::TokenField>::NOT_TOKENS,
                &[#(#path),*],
                #message,
            )];
        }
    });
    quote!(#(#checks)*)
}

struct Cx<'a> {
    params: &'a [String],
    lets: Vec<Let>,
}

struct Let {
    name: String,
    value: Lowered,
    used: bool,
}

fn data(json: Json, at: Span) -> Lowered {
    Lowered { json: placed(json, at), refusals: Vec::new() }
}

/// `json` with its line.
fn placed(mut json: Json, at: Span) -> Json {
    let line = at.start().line;
    if let (Json::Object(o), true) = (&mut json, line > 0) {
        o.insert("line".into(), line.into());
    }
    json
}

fn refuse(message: impl Into<String>, span: Span) -> Lowered {
    let message = message.into();
    Lowered { json: placed(json!({ "refused": message }), span), refusals: vec![Refusal { path: Vec::new(), message, span }] }
}

impl Cx<'_> {
    fn block(&mut self, block: &syn::Block) -> Lowered {
        let mut refused: Option<Lowered> = None;
        let (last, before) = match block.stmts.split_last() {
            Some((syn::Stmt::Expr(e, None), before)) => (Some(e), before),
            _ => (None, &block.stmts[..]),
        };
        for stmt in before {
            if let Err(l) = self.stmt(stmt) {
                refused.get_or_insert(l);
            }
        }
        let mut value = match (last, refused) {
            (_, Some(l)) => l,
            (Some(e), None) => self.expr(e),
            (None, None) => refuse("a theme's fn ends with its value: `let`s, then the token set", block.span()),
        };
        // Code nothing uses is still code.
        for unused in self.lets.drain(..).filter(|l| !l.used) {
            value.refusals.extend(unused.value.refusals.into_iter().map(|r| Refusal { path: Vec::new(), ..r }));
        }
        value
    }

    fn stmt(&mut self, stmt: &syn::Stmt) -> Result<(), Lowered> {
        let syn::Stmt::Local(local) = stmt else {
            return Err(refuse("a theme's fn holds `let`s and its value; this is a statement that does something", stmt.span()));
        };
        let pat = match &local.pat {
            syn::Pat::Type(t) => &*t.pat,
            p => p,
        };
        let name = match pat {
            syn::Pat::Ident(p) if p.mutability.is_none() && p.by_ref.is_none() && p.subpat.is_none() => p.ident.to_string(),
            _ => return Err(refuse("a `let` in a theme names one value: no `mut`, no pattern", local.pat.span())),
        };
        let Some(init) = local.init.as_ref().filter(|i| i.diverge.is_none()) else {
            return Err(refuse("a `let` in a theme has a value, without `else`", local.span()));
        };
        let value = self.expr(&init.expr);
        self.lets.push(Let { name, value, used: false });
        Ok(())
    }

    fn expr(&mut self, e: &syn::Expr) -> Lowered {
        let at = e.span();
        match e {
            syn::Expr::Paren(p) => self.expr(&p.expr),
            syn::Expr::Group(g) => self.expr(&g.expr),
            syn::Expr::Lit(l) => literal(&l.lit, 1.0).unwrap_or_else(|| refuse("a token holds a colour, a length or a number", at)),
            syn::Expr::Unary(syn::ExprUnary { op: syn::UnOp::Neg(_), expr, .. }) => match &**expr {
                syn::Expr::Lit(l) => literal(&l.lit, -1.0).filter(|l| l.json.get("number").is_some()),
                _ => None,
            }
            .unwrap_or_else(|| computed(at)),
            syn::Expr::Struct(s) => self.structure(s),
            syn::Expr::Path(p) if p.qself.is_none() => self.path(&p.path, at),
            syn::Expr::Field(f) => match &f.member {
                syn::Member::Named(field) => get(self.expr(&f.base), &unraw(field), at),
                syn::Member::Unnamed(_) => refuse("a tuple's field has no name in a theme", at),
            },
            syn::Expr::Call(c) => self.call(c),
            syn::Expr::MethodCall(m) => self.method(m),
            syn::Expr::Macro(m) => self.macro_call(&m.mac, at),
            syn::Expr::Binary(_) | syn::Expr::Cast(_) | syn::Expr::Unary(_) => computed(at),
            syn::Expr::If(_) | syn::Expr::Match(_) => refuse("a theme's value isn't chosen in code; give a value that depends on the mode in each mode's fn", at),
            _ => refuse("a theme's value is data, not code", at),
        }
    }

    fn structure(&mut self, s: &syn::ExprStruct) -> Lowered {
        let mut fields = Map::new();
        let mut refusals = Vec::new();
        for f in &s.fields {
            let syn::Member::Named(name) = &f.member else { continue };
            let name = unraw(name);
            let value = self.expr(&f.expr);
            refusals.extend(value.refusals.into_iter().map(|mut r| {
                r.path.insert(0, name.clone());
                r
            }));
            fields.insert(name, value.json);
        }
        let mut out = Map::new();
        out.insert("struct".into(), Json::Object(fields.clone()));
        if let Some(rest) = &s.rest {
            let base = self.expr(rest);
            // What a field above replaces isn't taken from the base.
            refusals.extend(base.refusals.into_iter().filter(|r| r.path.first().is_none_or(|f| !fields.contains_key(f))));
            out.insert("base".into(), base.json);
        }
        Lowered { json: placed(Json::Object(out), s.path.span()), refusals }
    }

    fn path(&mut self, path: &syn::Path, at: Span) -> Lowered {
        if let Some(name) = path.get_ident().map(unraw) {
            if let Some(l) = self.lets.iter_mut().rev().find(|l| l.name == name) {
                l.used = true;
                return l.value.clone();
            }
            if self.params.contains(&name) {
                return data(json!({ "param": name }), at);
            }
        }
        let (of, last) = last_two(path);
        match (of.as_deref(), last.as_str()) {
            (Some("Length"), "Full") => data(json!({ "full": true }), at),
            (Some("Length"), other) => refuse(format!("a length token is `Length::Px`, `Length::Percent` or `Length::Full`, not `Length::{other}`"), at),
            _ => data(json!({ "ref": path_text(path) }), at),
        }
    }

    fn call(&mut self, c: &syn::ExprCall) -> Lowered {
        let at = c.span();
        let path = match &*c.func {
            syn::Expr::Path(p) if p.qself.is_none() => &p.path,
            _ => return refuse("a theme calls only fns by name", at),
        };
        let mut args: Vec<Lowered> = c.args.iter().map(|a| self.expr(a)).collect();
        let wrap = |form: &str, mut args: Vec<Lowered>| match args.len() {
            1 => {
                let v = args.remove(0);
                Lowered { json: placed(json!({ form: v.json }), at), refusals: v.refusals }
            }
            _ => refuse("this takes one value", at),
        };
        let (of, last) = last_two(path);
        match (of.as_deref(), last.as_str()) {
            (_, "Color") => wrap("color", args),
            (Some("Length"), "Px") => wrap("px", args),
            (Some("Length"), "Percent" | "pct") => wrap("pct", args),
            (Some("Length"), other) => refuse(format!("a length token is `Length::Px`, `Length::Percent` or `Length::Full`, not `Length::{other}`"), at),
            (Some("Tokenized"), "token") if args.len() == 2 => {
                let (value, name) = (args.remove(1), args.remove(0));
                let refusals = name.refusals.into_iter().chain(value.refusals).collect();
                Lowered { json: placed(json!({ "named": name.json, "value": value.json }), at), refusals }
            }
            (Some("ToneGroup"), "new" | "default") if args.is_empty() => data(json!({ "tones": [] }), at),
            // `T::from(v)`, and a token newtype: the value in it.
            (Some(_), "from") if args.len() == 1 => args.remove(0),
            (_, name) if args.len() == 1 && name.starts_with(|ch: char| ch.is_ascii_uppercase()) => args.remove(0),
            _ => {
                let refusals = args.iter_mut().flat_map(|a| std::mem::take(&mut a.refusals)).map(|r| Refusal { path: Vec::new(), ..r }).collect();
                let args: Vec<Json> = args.into_iter().map(|a| a.json).collect();
                Lowered { json: placed(json!({ "call": path_text(path), "args": args }), at), refusals }
            }
        }
    }

    fn method(&mut self, m: &syn::ExprMethodCall) -> Lowered {
        let at = m.method.span();
        match (m.method.to_string().as_str(), m.args.len()) {
            ("into" | "clone", 0) => self.expr(&m.receiver),
            ("tone", 2) => {
                let mut group = self.expr(&m.receiver);
                let syn::Expr::Lit(syn::ExprLit { lit: syn::Lit::Str(key), .. }) = &m.args[0] else {
                    return refuse("a tone's key is a literal (`.tone(\"primary\", …)`): it is part of the tokens' names", m.args[0].span());
                };
                let member = self.expr(&m.args[1]);
                group.refusals.extend(member.refusals);
                let tone = json!([key.value(), member.json]);
                match group.json.get_mut("tones").and_then(Json::as_array_mut) {
                    Some(tones) => tones.push(tone),
                    // Another theme's group, with this tone added or replaced.
                    None => group.json = placed(json!({ "tones": [tone], "base": group.json }), at),
                }
                group
            }
            ("with", _) => refuse("`.with(…)` changes a theme in code; write the fields that differ and take the rest with `..`", at),
            (name, _) => refuse(format!("`.{name}(…)` is code: a theme's value is data"), at),
        }
    }

    fn macro_call(&mut self, mac: &syn::Macro, at: Span) -> Lowered {
        let name = mac.path.segments.last().map(|s| s.ident.to_string()).unwrap_or_default();
        if name != "derived" {
            return refuse(format!("a macro's value isn't known here (`{name}!`); write a private fn in this file"), at);
        }
        match Formula::from_tokens(mac.tokens.clone()) {
            Ok(f) => data(json!({ "formula": f.to_string() }), at),
            // `derived!` itself says this where it is written.
            Err(e) => Lowered { refusals: Vec::new(), ..refuse(e, at) },
        }
    }
}

/// `field` of `value`, with the refusals in it.
fn get(value: Lowered, field: &str, at: Span) -> Lowered {
    let refusals = value
        .refusals
        .into_iter()
        .filter_map(|mut r| match r.path.first() {
            None => Some(r),
            Some(f) if f == field => {
                r.path.remove(0);
                Some(r)
            }
            Some(_) => None,
        })
        .collect();
    Lowered { json: placed(json!({ "get": value.json, "field": field }), at), refusals }
}

fn literal(lit: &syn::Lit, sign: f64) -> Option<Lowered> {
    let json = match lit {
        syn::Lit::Str(s) => json!({ "text": s.value() }),
        syn::Lit::Float(f) => json!({ "number": sign * f.base10_parse::<f64>().ok()? }),
        syn::Lit::Int(i) => json!({ "number": sign * i.base10_parse::<f64>().ok()? }),
        _ => return None,
    };
    Some(data(json, lit.span()))
}

fn computed(at: Span) -> Lowered {
    refuse("a theme's value isn't computed here; write the result, or `derived!(…)` for a colour made from others", at)
}

fn unraw(i: &syn::Ident) -> String {
    let s = i.to_string();
    s.strip_prefix("r#").map(str::to_string).unwrap_or(s)
}

/// `path` as written, without generic arguments. A leading `::` is kept.
fn path_text(path: &syn::Path) -> String {
    let segments: Vec<String> = path.segments.iter().map(|s| unraw(&s.ident)).collect();
    format!("{}{}", if path.leading_colon.is_some() { "::" } else { "" }, segments.join("::"))
}

/// The last segment, and the one it is in.
fn last_two(path: &syn::Path) -> (Option<String>, String) {
    let mut names = path.segments.iter().rev().map(|s| unraw(&s.ident));
    let last = names.next().unwrap_or_default();
    (names.next(), last)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lower(body: &str) -> Lowered {
        let src = format!("#[theme] pub fn acme() -> crate::theme::Acme {{ {body} }}");
        let args = ThemeArgs::parse(quote!(name = "acme", mode = "light", scheme = "light")).unwrap();
        lower_theme(&args, &syn::parse_str(&src).unwrap()).unwrap()
    }

    fn value(body: &str) -> Json {
        let l = lower(body);
        assert!(l.refusals.is_empty(), "{body}: {:?}", l.refusals.iter().map(Refusal::text).collect::<Vec<_>>());
        without_lines(l.json)["value"].clone()
    }

    #[test]
    fn a_theme_carries_its_arguments_and_type() {
        let json = without_lines(lower("INK").json);
        assert_eq!(
            json,
            json!({"kind": "theme", "theme": "acme", "mode": "light", "scheme": "light", "returns": "crate::theme::Acme", "value": {"ref": "INK"}})
        );
    }

    /// Each form §9.7 allows, as the node the reader takes.
    #[test]
    fn every_allowed_value_lowers_to_its_node() {
        for (rust, node) in [
            (r##"Color("#111111".into())"##, json!({"color": {"text": "#111111"}})),
            (r##""#111111".into()"##, json!({"text": "#111111"})),
            ("-4.5", json!({"number": -4.5})),
            ("Length::Px(4.0)", json!({"px": {"number": 4.0}})),
            ("runtime_core::Length::Percent(50.0)", json!({"pct": {"number": 50.0}})),
            ("Length::Full", json!({"full": true})),
            (r##"Tokenized::token("ink", "#111111".into())"##, json!({"named": {"text": "ink"}, "value": {"text": "#111111"}})),
            ("Px(4.0)", json!({"number": 4.0})),
            ("theme::SPACING.clone()", json!({"ref": "theme::SPACING"})),
            ("derived!(mix(color.border, black, 10%))", json!({"formula": "mix(color.border, black, 10%)"})),
            (r##"row("#111111", 2)"##, json!({"call": "row", "args": [{"text": "#111111"}, {"number": 2.0}]})),
            ("kit::acme().color", json!({"get": {"call": "kit::acme", "args": []}, "field": "color"})),
            (
                r##"ToneGroup::new().tone("primary", PRIMARY)"##,
                json!({"tones": [["primary", {"ref": "PRIMARY"}]]}),
            ),
            (
                r##"let light = light(); light.intent.tone("brand", BRAND)"##,
                json!({"tones": [["brand", {"ref": "BRAND"}]], "base": {"get": {"call": "light", "args": []}, "field": "intent"}}),
            ),
            (
                r##"let base = light(); Acme { ink: "#111111".into(), ..base }"##,
                json!({"struct": {"ink": {"text": "#111111"}}, "base": {"call": "light", "args": []}}),
            ),
        ] {
            assert_eq!(value(rust), node, "{rust}");
        }
    }

    /// A refusal says which field it is in: only the token set knows whether
    /// that is a token.
    #[test]
    fn a_refusal_names_its_field() {
        let paths = |body: &str| lower(body).refusals.iter().map(|r| r.path.join(".")).collect::<Vec<_>>();
        assert_eq!(paths("Acme { color: Colors { ink: 1.0 + 2.0, paper: WHITE }, font: load() }"), ["color.ink"]);
        // Through a `let`, a field of one, and a base.
        assert_eq!(paths("let c = Colors { ink: 1.0 + 2.0 }; Acme { color: c }"), ["color.ink"]);
        assert_eq!(paths("let a = Acme { ink: 1.0 + 2.0, paper: 3.0 * 2.0 }; Acme { edge: a.paper }"), ["edge"]);
        assert_eq!(paths("Acme { ink: BLACK, ..Acme { ink: 1.0 + 2.0, paper: 3.0 * 2.0 } }"), ["paper"], "a field given here isn't taken");
        // Nothing holds these: the whole body is wrong.
        assert_eq!(paths("let unused = 1.0 + 2.0; ACME"), [""]);
        assert_eq!(paths("log(); ACME"), [""]);
        assert_eq!(paths("if DARK { A } else { B }"), [""]);
    }

    #[test]
    fn a_wrong_attribute_or_signature_is_refused() {
        let args = |t: TokenStream| ThemeArgs::parse(t).unwrap_err().to_string();
        assert!(args(quote!(name = "acme")).contains("needs `mode`"));
        assert!(args(quote!(name = "acme", name = "b", mode = "light")).contains("given twice"));
        assert!(args(quote!(name = "acme", mode = "light", scheme = "dim")).contains("\"light\" or \"dark\""));
        let ok = ThemeArgs::parse(quote!(name = "acme", mode = "light", default_mode = "system")).unwrap();
        assert_eq!((ok.scheme, ok.default_mode.as_deref()), (None, Some("system")));
        let fun = |src: &str| lower_theme(&ThemeArgs::default(), &syn::parse_str(src).unwrap()).unwrap_err().to_string();
        assert!(fun("fn a(x: f32) -> Acme { ACME }").contains("no arguments"));
        assert!(fun("fn a<T>() -> Acme { ACME }").contains("not generic"));
        assert!(fun("fn a() { }").contains("returns its token set"));
    }
}
