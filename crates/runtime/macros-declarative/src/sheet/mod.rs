//! Styles: a node's use of a sheet, and the sheets themselves
//! (docs/specs/3868-design-primitives.md §3.5, §5.4, §9.4 "Styles").
//!
//! # A node's style binding
//!
//! `style = BadgeStyles::root().set(tone)` lowers to
//! `{"sheet": "BadgeStyles.root", "axes": {"tone": {"prop": "tone"}}}`:
//! the slot call names the sheet as `<Type>.<slot>`, and each call chained
//! after it binds one axis. `.set(v)` binds the axis whose generated type
//! `v` has (`tone: BadgeTone` → `tone`), `.raw("tone", "danger")` binds the
//! named axis to that key, and `.tone(v)` (the per-axis setter
//! `component_styles!` generates) binds the axis it names; all three give
//! the same JSON. A `.set` whose value's type
//! the source doesn't say, and any other style expression, is
//! `sheet_not_data`. The
//! styles type is recorded so `#[component(declarative)]` can require its
//! sheets to be data (below).
//!
//! # The sheets
//!
//! [`lower_sheets`] reads a `component_styles!` or `stylesheet!` input and
//! gives each slot's sheet in the model's shape (`design_model::v3::Sheet`):
//!
//! | Rust | JSON |
//! |---|---|
//! | `base(t) { … }` | `"base"` |
//! | `breakpoint md(t) { … }` | `"breakpoints": {"md": …}` |
//! | `container (min_width: 400px)(t) { … }` | `"containers": {"400": …}` |
//! | `variant size { #[default] md(t) { … } }`, a component `axis` | `"axes": {"size": {"default": "md", "arms": {"md": …}}}` |
//! | `breakpoint lg { … }` inside an arm (#3861) | `"breakpoints"` inside that arm |
//! | `state hovered(t) { … }` | `"states"` |
//! | `compound (a: x, b: y)(t) { … }` | `"compounds": [{"when": {"a": "x", "b": "y"}, "rules": …}]` |
//! | `transitions { background: 150ms EaseOut }` | `"transitions": {"background": {"duration_ms": 150, "easing": {"ease_out": true}}}` |
//!
//! Rule values are read by [`rules`] (tokens, literals, struct values).
//! Shorthands (`padding`, `border_radius`, …) are stored expanded, in
//! rules and in transitions. An axis's default is the arm marked
//! `#[default]` in any slot, or the component's `axis` declaration; a slot
//! that doesn't spell the default arm gets it as an empty arm, which is
//! what the framework draws for it.
//!
//! Refused as `sheet_not_data`: a rule value that is code, a tone key that
//! isn't a literal, an `extend(fn)` hook (arms computed in Rust, §3.6), an
//! `override` line (a per-instance setter; callers restyle with `restyle`),
//! an axis with no default, and anything the grammar reader can't read.
//!
//! # Two uses
//!
//! - Under `catalog`, `component_styles!` and `stylesheet!` register a
//!   `DeclarativeSheetEntry` with [`LoweredSheets::to_json`] when every
//!   slot lowers (§9.1).
//! - In every build, `component_styles!` runs [`check`] (the same walk,
//!   building no JSON) and implements
//!   `runtime_vocabulary::declarative::DeclarativeSheets` for its styles
//!   type when it passes. `#[component(declarative)]` requires that trait
//!   of every styles type it binds, so a declarative component on a sheet
//!   that isn't data fails to compile with `sheet_not_data` (D-2).
//!
//! # Joining a component and its sheets
//!
//! The component and its `component_styles!` are separate macro calls, so
//! they lower apart. [`attach`] joins them: a component's own sheets are
//! the `component_styles!` named like it (`Badge` → `BadgeStyles`), and
//! attaching moves its bindings from `"BadgeStyles.root"` to `"root"` and
//! adds `"sheets"`. The catalog does it when serving a definition, and
//! codegen's round trip does it on the lowering's output.

use proc_macro2::TokenStream;
use serde_json::{json, Map, Value as Json};
use syn::spanned::Spanned;
use syn::Expr;

use crate::body::{Cx, Scope};
use crate::value::{self, tokens, Mode};
use crate::{Reason, ReasonKind};

mod grammar;
mod rules;
mod shapes;
#[cfg(test)]
mod tests;

pub use grammar::Source;
pub use mcp_catalog::attach_sheets as attach;
pub use rules::token_name;

/// Lower a node's `style = …` value.
pub fn lower_style_binding(expr: &Expr, scope: &Scope, cx: &mut Cx, at: &str) -> Option<Json> {
    // The chain, outermost call first.
    let mut calls: Vec<&syn::ExprMethodCall> = Vec::new();
    let mut e = expr;
    loop {
        match e {
            Expr::MethodCall(m) if m.turbofish.is_none() => {
                calls.push(m);
                e = &m.receiver;
            }
            Expr::Paren(p) => e = &p.expr,
            _ => break,
        }
    }
    let (sheet, styles) = match e {
        Expr::Call(c) if c.args.is_empty() => match &*c.func {
            Expr::Path(p) if p.qself.is_none() && p.path.segments.len() >= 2 => {
                let segs: Vec<String> = p.path.segments.iter().map(|s| s.ident.to_string()).collect();
                // The styles type, for `#[component(declarative)]`'s check
                // that its sheets are data (`DeclarativeSheets`).
                let mut ty = p.path.clone();
                ty.segments.pop();
                ty.segments.pop_punct();
                if !cx.style_types.iter().any(|t| tokens(t) == tokens(&ty)) {
                    cx.style_types.push(ty);
                }
                let styles = segs[segs.len() - 2].clone();
                (format!("{}.{}", styles, segs[segs.len() - 1]), styles)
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
    for m in calls.into_iter().rev() {
        let Some((axis, v)) = axis_call(m, &styles, scope, cx, at) else {
            ok = false;
            continue;
        };
        bound.insert(axis, v);
    }
    if !ok {
        return None;
    }
    if !bound.is_empty() {
        out.insert("axes".into(), Json::Object(bound));
    }
    Some(Json::Object(out))
}

/// One call of a binding's chain: the axis it sets and the value.
///
/// - `.set(v)` (`SlotStyle::set`): the axis is the one whose generated type
///   `v` has. `component_styles!` names an axis's type `<Name><Axis>`
///   (`BadgeTone` for `Badge`'s `tone`), so the type is read from `v` (a
///   literal path, a prop declared with the type, or a `let` or select of
///   those; see [`type_of`]) and the axis is the rest of its name.
/// - `.raw("axis", "value")`: that axis, the value as a choice key.
/// - `.axis(v)`: a per-axis setter, the axis by the method's name. Both
///   spellings lower to the same JSON.
fn axis_call(m: &syn::ExprMethodCall, styles: &str, scope: &Scope, cx: &mut Cx, at: &str) -> Option<(String, Json)> {
    let method = m.method.to_string();
    let args: Vec<&Expr> = m.args.iter().collect();
    match (method.as_str(), args.as_slice()) {
        ("set", [v]) => {
            let axis = type_of(v, cx).and_then(|ty| axis_of_type(styles, &ty));
            let Some(axis) = axis else {
                cx.refuse(
                    at,
                    ReasonKind::SheetNotData,
                    format!(
                        "can't tell which axis `.set({})` sets: give it a `{styles}` axis value (`{}Size::Md`), \
                         a prop declared with that type, or a `let` of one",
                        tokens(*v),
                        styles.strip_suffix("Styles").unwrap_or(styles),
                    ),
                    m.span(),
                );
                return None;
            };
            let v = value::lower(v, scope, cx, at, Mode::Value)?;
            Some((axis, v))
        }
        ("raw", [axis, value]) => match (str_lit(axis), str_lit(value)) {
            (Some(axis), Some(value)) => Some((axis, json!({ "choice": value }))),
            _ => {
                cx.refuse(
                    at,
                    ReasonKind::SheetNotData,
                    format!("can't tell which axis `{}` sets: `.raw` takes two string literals", tokens(m)),
                    m.span(),
                );
                None
            }
        },
        (_, [v]) if has_axis_setter(&method) => {
            let v = value::lower(v, scope, cx, at, Mode::Value)?;
            Some((method, v))
        }
        _ => {
            cx.refuse(
                at,
                ReasonKind::SheetNotData,
                format!(
                    "`.{method}(…)` on a sheet slot is not an axis binding (`.set(value)`, `.raw(\"axis\", \"value\")`)"
                ),
                m.span(),
            );
            None
        }
    }
}

/// `SlotStyle`'s own methods, plus the prelude's that take one receiver
/// and could be called on it. A generated per-axis setter is a trait
/// method, so one of these names would never reach it.
const SLOT_STYLE_METHODS: &[&str] = &[
    "new", "set", "raw", "raw_with", "values", "overridden", "inline", "inline_with", "sheet", "is_reactive",
    "into_style_application", "into", "try_into",
];

/// Whether `component_styles!` generates a setter named after the axis
/// `axis` (`.tone(v)`). The macro, this lowering and codegen all ask here.
/// An axis without one is bound with `.set(v)` or `.raw(axis, key)`.
pub fn has_axis_setter(axis: &str) -> bool {
    !SLOT_STYLE_METHODS.contains(&axis)
}

fn str_lit(e: &Expr) -> Option<String> {
    match e {
        Expr::Lit(syn::ExprLit { lit: syn::Lit::Str(s), .. }) => Some(s.value()),
        _ => None,
    }
}

/// The axis `component_styles!` generated the type `ty` for, on the styles
/// type `styles`: `BadgeTone` on `BadgeStyles` is `tone`.
fn axis_of_type(styles: &str, ty: &str) -> Option<String> {
    let name = styles.strip_suffix("Styles")?;
    let rest = ty.strip_prefix(name)?;
    rest.starts_with(|c: char| c.is_ascii_uppercase()).then(|| design_manifest::snake_case(rest))
}

/// The type name (its last path segment) of a body value, where the source
/// says it: a variant path (`BadgeTone::Danger` → `BadgeTone`), a prop
/// declared with a choice type, a `let` of one of these (or with a type
/// written on it), and a `.select(a, b)`, `if` or `match` whose branches all
/// agree. `None` when the source doesn't say.
pub(crate) fn type_of(e: &Expr, cx: &Cx) -> Option<String> {
    match e {
        Expr::Paren(p) => type_of(&p.expr, cx),
        Expr::Group(g) => type_of(&g.expr, cx),
        Expr::Block(b) => block_type(&b.block, cx),
        Expr::Path(p) if p.qself.is_none() => {
            let segs = &p.path.segments;
            if segs.len() >= 2 {
                return Some(segs[segs.len() - 2].ident.to_string());
            }
            let name = p.path.get_ident()?.to_string();
            if let Some(ty) = cx.let_types.get(&name) {
                return Some(ty.clone());
            }
            if cx.lets.contains_key(&name) {
                return None;
            }
            cx.choice_types.iter().find(|c| c.at == name).map(|c| c.name.clone())
        }
        Expr::MethodCall(m) if m.method == "select" && m.args.len() == 2 => {
            let then = type_of(&m.args[0], cx)?;
            (type_of(&m.args[1], cx)? == then).then_some(then)
        }
        Expr::MethodCall(m) if m.method == "into" && m.args.is_empty() => type_of(&m.receiver, cx),
        Expr::If(i) => {
            let then = block_type(&i.then_branch, cx)?;
            let (_, els) = i.else_branch.as_ref()?;
            (type_of(els, cx)? == then).then_some(then)
        }
        Expr::Match(m) => {
            let mut ty: Option<String> = None;
            for arm in &m.arms {
                let t = type_of(&arm.body, cx)?;
                if ty.as_ref().is_some_and(|ty| *ty != t) {
                    return None;
                }
                ty = Some(t);
            }
            ty
        }
        _ => None,
    }
}

fn block_type(b: &syn::Block, cx: &Cx) -> Option<String> {
    match b.stmts.as_slice() {
        [syn::Stmt::Expr(e, None)] => type_of(e, cx),
        _ => None,
    }
}

fn refuse(expr: &Expr, cx: &mut Cx, at: &str) -> Option<Json> {
    cx.refuse(
        at,
        ReasonKind::SheetNotData,
        format!(
            "the style `{}` is not a sheet slot with axis bindings (`Styles::slot().set(value)`)",
            tokens(expr)
        ),
        expr.span(),
    );
    None
}

/// What [`lower_sheets`] made of a declaration.
#[derive(Debug)]
pub enum SheetLowering {
    /// Every slot lowered.
    Sheets(LoweredSheets),
    /// Rules that aren't data, each with its reason.
    Refused(Vec<Reason>),
}

/// A declaration's sheets.
#[derive(Clone, Debug)]
pub struct LoweredSheets {
    pub source: Source,
    /// The declared name (`Badge`).
    pub name: String,
    /// The type a binding names: `BadgeStyles` for `component_styles!`,
    /// the sheet itself (`Card`) for `stylesheet!`.
    pub styles: String,
    /// The `<…>` token vocabulary's type name (`AppTokens`), which the
    /// catalog uses to give token names their theme's prefix.
    pub vocabulary: String,
    /// Slot name → sheet. A `stylesheet!` has one, keyed by its name in
    /// snake case (`card`).
    pub sheets: Map<String, Json>,
}

impl LoweredSheets {
    /// The `DeclarativeSheetEntry` JSON:
    /// `{"name", "styles", "vocabulary", "sheets"}`.
    pub fn to_json(&self) -> Json {
        json!({ "name": self.name, "styles": self.styles, "vocabulary": self.vocabulary, "sheets": self.sheets })
    }
}

/// Lower a `component_styles!` or `stylesheet!` input (the tokens inside
/// the macro's braces, as written).
pub fn lower_sheets(input: TokenStream) -> SheetLowering {
    match run(input, true) {
        Ok(Some(l)) => SheetLowering::Sheets(l),
        Ok(None) => unreachable!("emitting always builds the sheets"),
        Err(reasons) => SheetLowering::Refused(reasons),
    }
}

/// Whether every slot of a declaration lowers, building no JSON: the
/// check `component_styles!` runs in every build.
pub fn check(input: TokenStream) -> Result<(), Vec<Reason>> {
    run(input, false).map(|_| ())
}

fn run(input: TokenStream, emit: bool) -> Result<Option<LoweredSheets>, Vec<Reason>> {
    let decl = match grammar::parse(input) {
        Ok(d) => d,
        Err(e) => {
            return Err(vec![Reason::new(
                "sheet",
                ReasonKind::SheetNotData,
                format!("the sheet can't be read as data: {e}"),
                e.span(),
            )])
        }
    };
    let mut lx = rules::Lx { shapes: shapes::Shapes::get(), emit, reasons: Vec::new() };
    let name = decl.name.to_string();
    let styles = match decl.source {
        Source::ComponentStyles => format!("{name}Styles"),
        Source::Stylesheet => name.clone(),
    };
    let defaults = axis_defaults(&decl);
    let mut sheets = Map::new();
    for slot in &decl.slots {
        let key = match decl.source {
            Source::ComponentStyles => slot.name.to_string(),
            Source::Stylesheet => design_manifest::snake_case(&name),
        };
        let at = format!("{styles}.{key}");
        let sheet = sheet(slot, &defaults, &at, &mut lx);
        sheets.insert(key, sheet);
    }
    if !lx.reasons.is_empty() {
        return Err(lx.reasons);
    }
    if !emit {
        return Ok(None);
    }
    Ok(Some(LoweredSheets {
        source: decl.source,
        name,
        styles,
        vocabulary: vocabulary_name(&decl.vocabulary),
        sheets,
    }))
}

/// The vocabulary type's name as the catalog lists it (`IdeaThemeRef`):
/// the last path segment, as `stylesheet!` registers it.
fn vocabulary_name(ty: &syn::Type) -> String {
    match ty {
        syn::Type::Path(p) => p.path.segments.last().map(|s| s.ident.to_string()).unwrap_or_default(),
        other => tokens(other),
    }
}

/// Each axis's default across the declaration: a component `axis`'s
/// `#[default]`, else an arm marked `#[default]` in any slot (the macro
/// allows one default per axis across slots).
fn axis_defaults(decl: &grammar::Decl) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for a in &decl.axes {
        if let Some(d) = &a.default {
            out.push((a.name.to_string(), d.to_string()));
        }
    }
    for slot in &decl.slots {
        for v in &slot.body.variants {
            let axis = v.axis.to_string();
            if out.iter().any(|(a, _)| *a == axis) {
                continue;
            }
            if let Some(arm) = v.arms.iter().find(|a| a.default) {
                out.push((axis, arm.name.to_string()));
            }
        }
    }
    out
}

fn sheet(slot: &grammar::Slot, defaults: &[(String, String)], at: &str, lx: &mut rules::Lx) -> Json {
    let body = &slot.body;
    if let Some(span) = slot.extend {
        lx.refuse(
            at,
            "an `extend(…)` hook computes arms in Rust; the format's sheets hold their arms as data \
             (tones: token reads over a tone group)",
            span,
        );
    }
    for o in &body.overrides {
        lx.refuse(
            &format!("{at}.{o}"),
            format!("`override {o}` is a per-instance setter the format has no form for; a caller restyles an instance with `restyle`"),
            o.span(),
        );
    }
    let mut out = Map::new();
    let base = lx.rules(&body.base, &format!("{at}.base"));
    if !base.is_empty() {
        out.insert("base".into(), Json::Object(base));
    }

    let mut bps = Map::new();
    for (name, block) in &body.breakpoints {
        let here = format!("{at}.breakpoints.{name}");
        if breakpoint_known(name, &here, lx) {
            bps.insert(name.to_string(), Json::Object(lx.rules(block, &here)));
        }
    }
    if !bps.is_empty() {
        out.insert("breakpoints".into(), Json::Object(bps));
    }

    let mut containers = Map::new();
    for (lit, block) in &body.containers {
        let here = format!("{at}.containers");
        let px = match lit {
            syn::Lit::Int(i) => i.base10_parse::<u32>().ok(),
            syn::Lit::Float(f) => f.base10_parse::<f64>().ok().filter(|n| n.fract() == 0.0 && *n >= 0.0).map(|n| n as u32),
            _ => None,
        };
        match px {
            Some(px) => {
                let rules = lx.rules(block, &format!("{here}.{px}"));
                containers.insert(px.to_string(), Json::Object(rules));
            }
            None => lx.refuse(&here, format!("the container width `{}` is not a whole number of px", tokens(lit)), lit.span()),
        }
    }
    if !containers.is_empty() {
        out.insert("containers".into(), Json::Object(containers));
    }

    let mut axes = Map::new();
    for v in &body.variants {
        let axis = v.axis.to_string();
        let here = format!("{at}.axes.{axis}");
        let Some(default) = defaults.iter().find(|(a, _)| *a == axis).map(|(_, d)| d.clone()) else {
            lx.refuse(
                &here,
                format!("the axis `{axis}` has no default; the format's axes name one (mark an arm or the axis value `#[default]`)"),
                v.axis.span(),
            );
            continue;
        };
        let mut arms = Map::new();
        for arm in &v.arms {
            let arm_at = format!("{here}.{}", arm.name);
            let mut rules = lx.rules(&arm.rules, &arm_at);
            if !arm.breakpoints.is_empty() && !lx.shapes.arm_breakpoints {
                lx.refuse(
                    &arm_at,
                    "breakpoints inside a variant arm need the framework's arm breakpoints (#3861), which this framework lacks",
                    arm.name.span(),
                );
            }
            let mut inner = Map::new();
            for (bp, block) in &arm.breakpoints {
                let bp_at = format!("{arm_at}.breakpoints.{bp}");
                if breakpoint_known(bp, &bp_at, lx) {
                    inner.insert(bp.to_string(), Json::Object(lx.rules(block, &bp_at)));
                }
            }
            if !inner.is_empty() {
                rules.insert("breakpoints".into(), Json::Object(inner));
            }
            arms.insert(arm.name.to_string(), Json::Object(rules));
        }
        arms.entry(default.clone()).or_insert_with(|| Json::Object(Map::new()));
        axes.insert(axis, json!({ "default": default, "arms": arms }));
    }
    if !axes.is_empty() {
        out.insert("axes".into(), Json::Object(axes));
    }

    let mut states = Map::new();
    for (name, block) in &body.states {
        let here = format!("{at}.states.{name}");
        if lx.shapes.states.iter().any(|s| name == s) {
            states.insert(name.to_string(), Json::Object(lx.rules(block, &here)));
        } else {
            lx.refuse(&here, format!("`{name}` is not a style state ({})", lx.shapes.states.join(", ")), name.span());
        }
    }
    if !states.is_empty() {
        out.insert("states".into(), Json::Object(states));
    }

    let mut compounds = Vec::new();
    for (i, (when, block)) in body.compounds.iter().enumerate() {
        let rules = lx.rules(block, &format!("{at}.compounds[{i}]"));
        let when: Map<String, Json> = when.iter().map(|(a, v)| (a.to_string(), Json::from(v.to_string()))).collect();
        compounds.push(json!({ "when": when, "rules": rules }));
    }
    if !compounds.is_empty() {
        out.insert("compounds".into(), Json::Array(compounds));
    }

    let mut transitions = Map::new();
    for t in &body.transitions {
        let here = format!("{at}.transitions.{}", t.property);
        if let Some(value) = transition(t, &here, lx) {
            for field in rules::expand(&t.property.to_string()) {
                if lx.shapes.properties.contains_key(&format!("{field}_transition")) {
                    transitions.insert(field, value.clone());
                } else {
                    lx.refuse(&here, format!("`{field}` has no transition"), t.property.span());
                }
            }
        }
    }
    if !transitions.is_empty() {
        out.insert("transitions".into(), Json::Object(transitions));
    }
    lx.out(|| Json::Object(out))
}

fn breakpoint_known(name: &syn::Ident, at: &str, lx: &mut rules::Lx) -> bool {
    if lx.shapes.breakpoints.iter().any(|b| name == b) {
        return true;
    }
    lx.refuse(at, format!("`{name}` is not a breakpoint ({})", lx.shapes.breakpoints.join(", ")), name.span());
    false
}

/// `150ms EaseOut` → `{"duration_ms": 150, "easing": {"ease_out": true}}`;
/// `cubic_bezier(a, b, c, d)` → `{"cubic_bezier": [a, b, c, d]}` (Easing
/// has payload variants, so each variant is keyed in snake case, §3.5).
fn transition(t: &grammar::Transition, at: &str, lx: &mut rules::Lx) -> Option<Json> {
    let ms = match (t.duration.suffix(), t.duration.base10_parse::<u32>()) {
        ("ms", Ok(ms)) => ms,
        _ => {
            lx.refuse(at, format!("`{}` is not a duration in ms", t.duration), t.duration.span());
            return None;
        }
    };
    // Through the value walker, as the Rust it stands for:
    // `Easing::EaseOut`, `Easing::CubicBezier(a, b, c, d)`.
    let easing = &t.easing;
    let call: Expr = match &t.bezier {
        Some(args) => syn::parse_quote! { Easing::CubicBezier(#(#args),*) },
        None => syn::parse_quote! { Easing::#easing },
    };
    let shape = design_manifest::Shape::Named { name: "Easing".into() };
    let no_tokens = syn::Ident::new("__no_tokens", easing.span());
    let easing = lx.value(&call, &shape, false, &no_tokens, at)?;
    Some(lx.out(|| json!({ "duration_ms": ms, "easing": easing })))
}
