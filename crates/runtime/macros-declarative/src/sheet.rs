//! Styles: a node's use of a sheet, and (with WP-J) the sheets themselves.
//!
//! # A node's style binding (here)
//!
//! `style = BadgeStyles::root().tone(tone)` lowers to
//! `{"sheet": "BadgeStyles.root", "axes": {"tone": {"prop": "tone"}}}`
//! (§5.4, §9.4): the slot call names the sheet as `<Type>.<slot>`, and each
//! one-argument call chained after it sets the axis of that name to the
//! argument's value. Any other style expression is `sheet_not_data`.
//!
//! # The sheets (WP-J's seam)
//!
//! Lowering the `component_styles!`/`stylesheet!` declarations themselves
//! into `"sheets"` (rule values, layers, arm breakpoints, tone templates)
//! is WP-J's (docs/specs/3868-design-primitives.md §12.2), which needs
//! WP-Y's tone accessors. Until then [`lower_sheets`] answers
//! [`SheetLowering::NotYet`], definitions carry no `"sheets"`, and a
//! binding keeps the `<Type>.<slot>` name. WP-J fills `lower_sheets` and
//! renames a binding to the definition's own sheet (`"root"`) once the
//! definition carries it.

use proc_macro2::TokenStream;
use serde_json::{Map, Value as Json};
use syn::spanned::Spanned;
use syn::Expr;

use crate::body::{Cx, Scope};
use crate::value::{self, tokens, Mode};
use crate::ReasonKind;

/// Lower a node's `style = …` value.
pub fn lower_style_binding(expr: &Expr, scope: &Scope, cx: &mut Cx, at: &str) -> Option<Json> {
    let mut axes: Vec<(String, &Expr)> = Vec::new();
    let mut e = expr;
    loop {
        match e {
            Expr::MethodCall(m) if m.args.len() == 1 && m.turbofish.is_none() => {
                axes.push((m.method.to_string(), &m.args[0]));
                e = &m.receiver;
            }
            Expr::Paren(p) => e = &p.expr,
            _ => break,
        }
    }
    let sheet = match e {
        Expr::Call(c) if c.args.is_empty() => match &*c.func {
            Expr::Path(p) if p.path.segments.len() >= 2 => {
                let segs: Vec<String> = p.path.segments.iter().map(|s| s.ident.to_string()).collect();
                format!("{}.{}", segs[segs.len() - 2], segs[segs.len() - 1])
            }
            _ => return refuse(expr, cx, at),
        },
        _ => return refuse(expr, cx, at),
    };
    let mut out = Map::new();
    out.insert("sheet".into(), sheet.into());
    let mut bound = Map::new();
    let mut ok = true;
    // The chain was read outermost first; bind in source order.
    for (axis, arg) in axes.into_iter().rev() {
        match value::lower(arg, scope, cx, at, Mode::Value) {
            Some(v) => {
                bound.insert(axis, v);
            }
            None => ok = false,
        }
    }
    if !ok {
        return None;
    }
    if !bound.is_empty() {
        out.insert("axes".into(), Json::Object(bound));
    }
    Some(Json::Object(out))
}

fn refuse(expr: &Expr, cx: &mut Cx, at: &str) -> Option<Json> {
    cx.refuse(
        at,
        ReasonKind::SheetNotData,
        format!(
            "the style `{}` is not a sheet slot with axis bindings (`Styles::slot().axis(value)`)",
            tokens(expr)
        ),
        expr.span(),
    );
    None
}

/// What [`lower_sheets`] made of a `component_styles!`/`stylesheet!` body.
#[derive(Debug)]
pub enum SheetLowering {
    /// The sheets by slot name, in the format's sheet shape (§5.4).
    Sheets(Map<String, Json>),
    /// Rules that aren't data, each with its reason.
    Refused(Vec<crate::Reason>),
    /// The sheet lowering hasn't landed (WP-J).
    NotYet,
}

/// Lower a `component_styles!` (or `stylesheet!`) body. WP-J's seam: see
/// the module docs.
pub fn lower_sheets(_tokens: TokenStream) -> SheetLowering {
    SheetLowering::NotYet
}
