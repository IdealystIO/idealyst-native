//! The format-3 check (§5.11): facts about the framework (the manifest),
//! the project (other definitions, catalogued components, the token set,
//! registered actions) and pass 1's limits. Errors block generation;
//! warnings (`theme-only`, `hard-coded-text`) don't.
//!
//! What the check knows about the project comes through [`Scope`], so the
//! same check runs in design-mcp with the project's catalog and theme, in
//! the browser, and in tests with a stub. The theme's own checks (every
//! token has a value in every mode, `extends` chains end, `derive`
//! formulas parse) belong to the theme module and run there.

use std::collections::{BTreeMap, BTreeSet};

use design_manifest::{Data, Manifest, PropKind, Shape, TypeSchema};
use serde_json::Value as Json;

use super::def::{Definition, DefKind, Literal, Node, NodeKind, PropDecl, PropType, Restyle, Rules, Sheet, StyleBinding, FORMAT_3, SHORTHANDS};
use super::expr::{Action, Expr, TemplatePart};
use super::library::TokenUses;
use super::shared::{fits_rust_type, rust_type_refusal, shared_types};
use super::theme_only;
use super::value::check_value;
use crate::check::Diagnostic;
use crate::stock::{MAX_DEPTH, MAX_NODES};

/// The most nested component instances a body may reach (a component that
/// contains itself never ends).
pub const MAX_INSTANCE_DEPTH: usize = 32;

/// What the check needs to know about the project.
pub trait Scope {
    /// The token kind (`color`, `length`, `number`) of a token in the
    /// project's token set, tone tokens included.
    fn token_kind(&self, name: &str) -> Option<String>;

    /// A theme tone group: its members and the tokens each must define.
    fn tone_group(&self, group: &str) -> Option<ToneGroup>;

    /// A declarative definition by component path.
    fn definition(&self, _path: &str) -> Option<&Definition> {
        None
    }

    /// Every declarative definition of the project: what a value passed to
    /// a child is typed against across the project ([`super::shared`]).
    fn definitions(&self) -> Vec<&Definition> {
        Vec::new()
    }

    /// A catalogued component that isn't declarative, with its prop names
    /// (placed with `"native": true`, D-16).
    fn native(&self, _path: &str) -> Option<Vec<String>> {
        None
    }

    /// Why the definitions of this scope can't place `path`, a component
    /// that exists: the message of the `unknown-component` it gets.
    fn unplaceable(&self, _path: &str) -> Option<String> {
        None
    }

    /// Whether `path`'s definition was read from Rust, so its choice and
    /// record props have types of its own that no generated type is.
    fn read_from_rust(&self, _path: &str) -> bool {
        false
    }

    /// The components `path` could mean when it names no single one: each
    /// by the full path that names it alone ([`could_mean`]).
    fn ambiguous(&self, _path: &str) -> Vec<String> {
        Vec::new()
    }

    /// The values the event `prop` of the native component `path` carries,
    /// each with its type when it is one the format has; `None` when the
    /// catalog has no field type that says.
    fn native_event(&self, _path: &str, _prop: &str) -> Option<Vec<Option<PropType>>> {
        None
    }

    /// A sheet another definition or a Rust `component_styles!` exported
    /// as data, by `path.slot`.
    fn exported_sheet(&self, _path: &str) -> Option<&Sheet> {
        None
    }

    /// A registered action's argument types.
    fn action(&self, _name: &str) -> Option<Vec<PropType>> {
        None
    }

    /// The argument types of a function marked `#[declarative_fn]`, by its
    /// path (`app::actions::save`).
    fn function(&self, _path: &str) -> Option<Vec<PropType>> {
        None
    }

    /// The Rust number type of each argument of the function or action
    /// `callee` (`u32`), empty for an argument that isn't a number.
    fn number_types(&self, _callee: &str) -> Vec<String> {
        Vec::new()
    }

    /// Whether an app route id exists; `None` when no app is known.
    fn route(&self, _id: &str) -> Option<bool> {
        None
    }
}

/// One theme tone group (§4.3).
#[derive(Clone, Debug, PartialEq)]
pub struct ToneGroup {
    pub members: Vec<String>,
    pub tokens: Vec<String>,
}

/// The components among `paths` that `path` (`crate::Name`) could mean: a
/// vocabulary lists two components of one name in one crate under their
/// full module paths, and the short path then names neither. Empty unless
/// there are two or more.
pub fn could_mean<'a>(path: &str, paths: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let Some((krate, name)) = path.split_once("::").filter(|(_, name)| !name.contains("::")) else { return Vec::new() };
    let found: Vec<String> = paths
        .into_iter()
        .filter(|p| p.split_once("::").is_some_and(|(k, rest)| k == krate && rest.rsplit_once("::").is_some_and(|(_, n)| n == name)))
        .map(str::to_string)
        .collect();
    if found.len() > 1 {
        found
    } else {
        Vec::new()
    }
}

/// The message every pass-2 refusal carries.
pub const NEEDS_SIGNALS: &str = "needs declarative signals (pass 2)";

/// The Rust type generated code gives a `number` prop (D-36).
pub fn number_prop_type(integer: bool) -> &'static str {
    if integer {
        "i32"
    } else {
        "f32"
    }
}

/// Why the literal `n` can't be written in the Rust number type `ty`.
pub fn literal_number(ty: &str, n: f64) -> Result<(), String> {
    let (min, max) = match ty {
        "f32" | "f64" => return Ok(()),
        "i8" => (i8::MIN as f64, i8::MAX as f64),
        "i16" => (i16::MIN as f64, i16::MAX as f64),
        "i32" => (i32::MIN as f64, i32::MAX as f64),
        "u8" => (0.0, u8::MAX as f64),
        "u16" => (0.0, u16::MAX as f64),
        "u32" => (0.0, u32::MAX as f64),
        "u64" | "u128" | "usize" => (0.0, f64::MAX),
        _ => (f64::MIN, f64::MAX),
    };
    if n.fract() == 0.0 && n >= min && n <= max {
        Ok(())
    } else {
        Err(format!("{n} is not a `{ty}`"))
    }
}

/// Every finding about `def`. No errors means it generates.
///
/// A `shared-type` error is a choice (or a record list holding one) given
/// to a placed component where generated Rust would need one type for both
/// ends and can't have one: each end picks a sheet arm with it, so each has
/// its own sheet's axis type; or their keys differ or are in another order.
/// The definition can use a `match` node on the value and give the
/// component a literal choice in each arm ([`super::shared`]). The
/// interpreter draws such a pass; only the generated Rust can't.
///
/// A `number-type` error is a number given to a `#[declarative_fn]`
/// argument of another Rust type: an `integer` prop is an `i32`, any other
/// number an `f32`, and a literal must be one the argument's type holds.
/// Codegen reports the same for a handler's payload, whose type it knows.
pub fn check(def: &Definition, manifest: &Manifest, scope: &dyn Scope) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    let mut cx = Cx { def, m: manifest, scope, out: &mut out, ids: BTreeSet::new(), nodes: 0, children_placed: 0, uses: TokenUses::default() };
    cx.file();
    // The definition as checked, over its saved copy.
    let others = scope.definitions().into_iter().filter(|d| d.name != def.name);
    for c in shared_types(others.chain([def])).conflicts_of(&def.name) {
        out.push(Diagnostic::error("shared-type", Some(&c.node), Some(&c.prop), c.message.clone()));
    }
    out
}

/// Every token `def` reads, with the kind each place needs: the places the
/// check looks a token up at, whatever the check then finds.
pub(super) fn token_uses_of(def: &Definition, manifest: &Manifest, scope: &dyn Scope) -> TokenUses {
    let mut out = Vec::new();
    let mut cx = Cx { def, m: manifest, scope, out: &mut out, ids: BTreeSet::new(), nodes: 0, children_placed: 0, uses: TokenUses::default() };
    cx.file();
    cx.uses
}

/// The registered actions `def`'s body calls, in first-use order: what
/// its `uses` must list.
pub fn used_actions(def: &Definition) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for n in def.nodes() {
        for v in n.props.values() {
            if let Ok(actions) = Action::parse_list(v) {
                for a in actions {
                    if let Action::Registered { name, .. } = a {
                        if !out.contains(&name) {
                            out.push(name);
                        }
                    }
                }
            }
        }
    }
    out
}

/// A type an expression has.
#[derive(Clone, Debug, PartialEq)]
enum Ty {
    Text,
    Number,
    Bool,
    /// Keys, when known (a literal choice's aren't).
    Choice(Option<Vec<String>>),
    Tone(Option<String>),
    Icon,
    Image,
    /// A token, of a kind when known.
    Token(Option<String>),
    Color,
    List(Box<Ty>),
    Record(BTreeMap<String, Ty>),
    Slot,
    Event(Vec<Ty>),
    /// Unknown (an earlier error); fits anything.
    Any,
}

impl Ty {
    fn of(t: &PropType) -> Ty {
        match t {
            PropType::Text => Ty::Text,
            PropType::Bool => Ty::Bool,
            PropType::Number => Ty::Number,
            PropType::Icon => Ty::Icon,
            PropType::Image => Ty::Image,
            PropType::Slot | PropType::Children => Ty::Slot,
            PropType::Choice(keys) => Ty::Choice(Some(keys.clone())),
            PropType::Tone(g) => Ty::Tone(Some(g.clone())),
            PropType::Token(k) => Ty::Token(Some(k.clone())),
            PropType::List(t) => Ty::List(Box::new(Ty::of(t))),
            PropType::Record(fields) => Ty::Record(fields.iter().map(|(k, v)| (k.to_string(), Ty::of(v))).collect()),
            PropType::Event(args) => Ty::Event(args.iter().map(Ty::of).collect()),
        }
    }

    fn name(&self) -> String {
        match self {
            Ty::Text => "text".into(),
            Ty::Number => "number".into(),
            Ty::Bool => "bool".into(),
            Ty::Choice(Some(k)) => format!("choice of {}", k.join("/")),
            Ty::Choice(None) => "choice".into(),
            Ty::Tone(Some(g)) => format!("tone of `{g}`"),
            Ty::Tone(None) => "tone".into(),
            Ty::Icon => "icon".into(),
            Ty::Image => "image".into(),
            Ty::Token(Some(k)) => format!("{k} token"),
            Ty::Token(None) => "token".into(),
            Ty::Color => "colour".into(),
            Ty::List(t) => format!("list of {}", t.name()),
            Ty::Record(_) => "record".into(),
            Ty::Slot => "slot".into(),
            Ty::Event(_) => "event".into(),
            Ty::Any => "anything".into(),
        }
    }
}

/// Whether a value of type `got` can go where `want` is expected.
fn fits(want: &Ty, got: &Ty) -> bool {
    match (want, got) {
        (Ty::Any, _) | (_, Ty::Any) => true,
        (Ty::Choice(Some(w)), Ty::Choice(Some(g))) => g.iter().all(|k| w.contains(k)),
        (Ty::Choice(_), Ty::Choice(_)) => true,
        (Ty::Tone(Some(w)), Ty::Tone(Some(g))) => w == g,
        (Ty::Tone(_), Ty::Tone(_)) => true,
        (Ty::Token(Some(w)), Ty::Token(Some(g))) => w == g,
        (Ty::Token(_), Ty::Token(_)) => true,
        // A colour place takes a colour literal or a colour token.
        (Ty::Color, Ty::Token(k)) | (Ty::Token(k), Ty::Color) => k.as_deref().is_none_or(|k| k == "color"),
        // Paths and URLs are text.
        (Ty::Image, Ty::Text) => true,
        (Ty::List(w), Ty::List(g)) => fits(w, g),
        (Ty::Record(w), Ty::Record(g)) => w.len() == g.len() && w.iter().all(|(k, t)| g.get(k).is_some_and(|u| fits(t, u))),
        (Ty::Event(w), Ty::Event(g)) => w.len() == g.len() && w.iter().zip(g).all(|(a, b)| fits(a, b)),
        (a, b) => a == b,
    }
}

/// What expressions can read where they are.
#[derive(Clone, Default)]
struct Env {
    items: Vec<(String, Ty)>,
    /// Inside an event's action: its argument types.
    args: Option<Vec<Ty>>,
}

struct Cx<'a> {
    def: &'a Definition,
    m: &'a Manifest,
    scope: &'a dyn Scope,
    out: &'a mut Vec<Diagnostic>,
    ids: BTreeSet<String>,
    nodes: usize,
    children_placed: usize,
    /// Every token looked up ([`token_uses_of`]).
    uses: TokenUses,
}

impl<'a> Cx<'a> {
    fn err(&mut self, code: &str, node: Option<&str>, at: Option<&str>, msg: impl Into<String>) {
        self.out.push(Diagnostic::error(code, node, at, msg));
    }

    fn warn(&mut self, code: &str, node: Option<&str>, at: Option<&str>, msg: impl Into<String>) {
        self.out.push(Diagnostic::warning(code, node, at, msg));
    }

    fn file(&mut self) {
        let def = self.def;
        if def.format != FORMAT_3 {
            self.err("format", None, Some("format"), format!("a declarative definition is format {FORMAT_3}, not {}", def.format));
        }
        if def.name.is_empty() || !def.name.chars().next().is_some_and(|c| c.is_ascii_uppercase()) {
            self.err("name", None, Some("name"), format!("`{}` is not a PascalCase component name", def.name));
        }
        if !def.state.is_empty() {
            self.err("needs-signals", None, Some("state"), format!("local state: {NEEDS_SIGNALS}"));
        }
        if !def.derived.is_empty() {
            self.err("needs-signals", None, Some("derived"), format!("derived values: {NEEDS_SIGNALS}"));
        }
        if def.kind == DefKind::Screen && !def.props.is_empty() {
            self.err("screen-props", None, Some("props"), "a screen has no props");
        }
        self.props();
        for (name, sheet) in def.sheets.iter() {
            self.sheet(name, sheet);
        }
        let env = Env::default();
        for n in &def.body {
            self.node(n, &env, 1);
        }
        if self.nodes > MAX_NODES {
            self.err("too-many-nodes", None, None, format!("{} nodes; a definition holds at most {MAX_NODES}", self.nodes));
        }
        self.recursion();
        self.uses();
    }

    // ---- props ---------------------------------------------------------

    fn props(&mut self) {
        let def = self.def;
        let mut seen = BTreeSet::new();
        for p in &def.props {
            let at = Some(p.name.as_str());
            if !seen.insert(p.name.as_str()) {
                self.err("duplicate-prop", None, at, format!("prop `{}` is declared twice", p.name));
            }
            if (p.name == "children") != (p.ty == PropType::Children) {
                self.err("children-prop", None, at, "the `children` prop, and only it, has type `children`");
            }
            self.prop_type(&p.ty, at);
            if p.name.starts_with("on_") && !matches!(p.ty, PropType::Event(_) | PropType::Slot | PropType::Children) {
                let msg = format!("`{}` is data, and an `on_` prop is read as an event's handler wherever it's passed; rename it", p.name);
                self.err("data-prop-name", None, at, msg);
            }
            if let Some(d) = &p.default {
                if matches!(p.ty, PropType::Slot | PropType::Children | PropType::Event(_)) {
                    self.err("bad-default", None, at, "slots, children and events take no default");
                } else {
                    let got = self.literal_ty(d);
                    let want = Ty::of(&p.ty);
                    self.wanted(d, &want);
                    if !fits(&want, &got) {
                        self.err("bad-default", None, at, format!("the default is a {}, the prop a {}", got.name(), want.name()));
                    } else if let (PropType::Choice(keys), Literal::Choice(k)) = (&p.ty, d) {
                        if !keys.contains(k) {
                            self.err("choice-key", None, at, format!("`{k}` is not one of {}", keys.join(", ")));
                        }
                    } else if let (PropType::Tone(g), Literal::Tone(t)) = (&p.ty, d) {
                        if let Some(group) = self.scope.tone_group(g) {
                            if !group.members.contains(t) {
                                self.err("unknown-tone", None, at, format!("the theme's `{g}` group has no tone `{t}`"));
                            }
                        }
                    }
                }
            }
            if p.default.is_some() && p.optional {
                self.err("bad-default", None, at, "an optional prop reads as unset; it takes no default");
            }
            let number = p.ty == PropType::Number;
            if !number && (p.min.is_some() || p.max.is_some() || p.integer) {
                self.err("number-bounds", None, at, "`min`, `max` and `integer` are for `number` props");
            }
            if p.label && p.ty != PropType::Text {
                self.err("label-type", None, at, "`label` marks text props");
            }
            if let Some(u) = &p.updates {
                self.updates(p, u);
            }
            match &p.ty {
                PropType::Event(args) => {
                    let named: BTreeSet<_> = p.args.iter().collect();
                    if !p.args.is_empty() && (p.args.len() != args.len() || named.len() != p.args.len()) {
                        self.err("event-args", None, at, format!("`args` gives one distinct name per argument; `{}` has {} argument(s)", p.name, args.len()));
                    } else if p.args.is_empty() && args.len() > 1 {
                        self.warn("event-args", None, at, format!("name `{}`'s {} arguments with `args`, so a caller knows which is which", p.name, args.len()));
                    }
                    if !p.name.starts_with("on_") {
                        self.warn("event-name", None, at, format!("an event is named as the caller binds it: `on_{}`", p.name));
                    }
                }
                _ if !p.args.is_empty() => self.err("event-args", None, at, "`args` names an event's arguments"),
                _ => {}
            }
        }
    }

    fn prop_type(&mut self, t: &PropType, at: Option<&str>) {
        match t {
            PropType::Choice(keys) => {
                let unique: BTreeSet<_> = keys.iter().collect();
                if keys.is_empty() || unique.len() != keys.len() {
                    self.err("choice-keys", None, at, "a choice lists one or more distinct keys");
                }
            }
            PropType::Tone(g) => {
                self.uses.tones.entry(g.clone()).or_default();
                if self.scope.tone_group(g).is_none() {
                    self.err("unknown-tone-group", None, at, format!("the theme has no tone group `{g}`"));
                }
            }
            PropType::Token(k) => {
                if !self.m.token_kinds.contains(k) {
                    self.err("token-kind", None, at, format!("`{k}` is not a token kind ({})", self.m.token_kinds.join(", ")));
                }
            }
            PropType::List(t) => self.prop_type(t, at),
            PropType::Record(fields) => fields.values().for_each(|t| self.prop_type(t, at)),
            PropType::Event(args) => args.iter().for_each(|t| self.prop_type(t, at)),
            _ => {}
        }
    }

    fn updates(&mut self, p: &PropDecl, target: &str) {
        let at = Some(p.name.as_str());
        let PropType::Event(args) = &p.ty else {
            return self.err("updates", None, at, "`updates` is for events");
        };
        let Some(t) = self.def.prop(target) else {
            return self.err("updates", None, at, format!("`updates` names `{target}`, which isn't a prop"));
        };
        if args.len() != 1 || !fits(&Ty::of(&t.ty), &Ty::of(&args[0])) {
            self.err("updates", None, at, format!("`{}` must report one value of `{target}`'s type", p.name));
        }
    }

    // ---- sheets --------------------------------------------------------

    fn sheet(&mut self, name: &str, sheet: &Sheet) {
        let at = |layer: &str| format!("sheets.{name}.{layer}");
        self.rules(&sheet.base, &at("base"), None);
        for (bp, rules) in &sheet.breakpoints {
            self.breakpoint_name(bp, &at("breakpoints"));
            self.rules(rules, &at(&format!("breakpoints.{bp}")), None);
        }
        for (min, rules) in &sheet.containers {
            if min.parse::<u32>().is_err() {
                self.err("container-key", None, Some(&at("containers")), format!("`{min}` is not a min width in px"));
            }
            self.rules(rules, &at(&format!("containers.{min}")), None);
        }
        for (axis, a) in sheet.axes.iter() {
            if a.arms.is_empty() {
                self.err("axis-arms", None, Some(&at(&format!("axes.{axis}"))), format!("axis `{axis}` has no arms"));
            } else if !a.arms.contains_key(&a.default) {
                self.err("unknown-arm", None, Some(&at(&format!("axes.{axis}"))), format!("axis `{axis}`'s default `{}` is not an arm", a.default));
            }
            for (arm, rules) in a.arms.iter() {
                let here = at(&format!("axes.{axis}.{arm}"));
                self.rules(&rules.rules, &here, Some("arm"));
                if !rules.breakpoints.is_empty() && !self.m.features.arm_breakpoints {
                    self.err(
                        "arm-breakpoints-unavailable",
                        None,
                        Some(&here),
                        "breakpoints inside a variant arm need the framework's arm breakpoints (#3861), which this framework lacks",
                    );
                }
                for (bp, inner) in &rules.breakpoints {
                    self.breakpoint_name(bp, &here);
                    if inner.contains_key("breakpoints") {
                        self.err("nested-breakpoints", None, Some(&format!("{here}.breakpoints.{bp}")), "an arm's breakpoint can't hold breakpoints of its own");
                    }
                    self.rules(inner, &format!("{here}.breakpoints.{bp}"), Some("nested"));
                }
            }
        }
        for (state, rules) in &sheet.states {
            if !self.m.style.states.contains(state) {
                self.err("unknown-state", None, Some(&at("states")), format!("`{state}` is not a style state ({})", self.m.style.states.join(", ")));
            }
            self.rules(rules, &at(&format!("states.{state}")), None);
        }
        for (i, c) in sheet.compounds.iter().enumerate() {
            let here = at(&format!("compounds[{i}]"));
            for (axis, arm) in &c.when {
                match sheet.axes.get(axis) {
                    None => self.err("unknown-axis", None, Some(&here), format!("no axis `{axis}`")),
                    Some(a) if !a.arms.contains_key(arm) => self.err("unknown-arm", None, Some(&here), format!("axis `{axis}` has no arm `{arm}`")),
                    _ => {}
                }
            }
            self.rules(&c.rules, &here, None);
        }
        for (prop, value) in &sheet.transitions {
            let here = at(&format!("transitions.{prop}"));
            let field = format!("{prop}_transition");
            match self.m.style_property(&field).map(|p| p.value.clone()) {
                None => self.err("unknown-transition", None, Some(&here), format!("`{prop}` has no transition")),
                Some(shape) => self.value(value, &shape, &here, None, true),
            }
        }
    }

    fn breakpoint_name(&mut self, bp: &str, at: &str) {
        if !self.m.style.breakpoints.iter().any(|b| b == bp) {
            self.err("unknown-breakpoint", None, Some(at), format!("`{bp}` is not a breakpoint ({})", self.m.style.breakpoints.join(", ")));
        }
    }

    /// One block of `property: value` rules. `place` is `Some("nested")`
    /// inside an arm's breakpoint (where `breakpoints` was already refused).
    fn rules(&mut self, rules: &Rules, at: &str, place: Option<&str>) {
        for (prop, value) in rules {
            if prop == "breakpoints" && place == Some("nested") {
                continue;
            }
            let field = SHORTHANDS.iter().find(|(s, _)| s == prop).map(|(_, f)| f[0]).unwrap_or(prop);
            let here = format!("{at}.{prop}");
            match self.m.style_property(field).map(|p| p.value.clone()) {
                None => self.err("unknown-style-property", None, Some(&here), format!("`{prop}` is not a style property")),
                Some(shape) => {
                    self.value(value, &shape, &here, None, true);
                    if let Some(advice) = theme_only::advice(field, value) {
                        self.warn("theme-only", None, Some(&here), advice);
                    }
                }
            }
        }
    }

    fn value(&mut self, v: &Json, shape: &Shape, at: &str, node: Option<&str>, top: bool) {
        let mut tokens: Vec<(String, &'static str)> = Vec::new();
        let m = self.m;
        if let Err(e) = check_value(v, shape, m, top, &mut |name, kind| tokens.push((name.to_string(), kind))) {
            self.err("style-value", node, Some(at), e);
        }
        for (name, kind) in tokens {
            self.token(&name, kind, at, node);
        }
    }

    /// A `{"token": name}` in a place that needs a `kind` token: a token of
    /// the set, or a tone template (§4.3) whose every member resolves.
    fn token(&mut self, name: &str, kind: &str, at: &str, node: Option<&str>) {
        if name.contains('{') {
            return self.template(name, kind, at, node);
        }
        self.uses.token(name, Some(kind));
        match self.scope.token_kind(name) {
            None => self.err("unknown-token", node, Some(at), format!("the token set has no `{name}`")),
            Some(k) if k != kind => self.err("token-kind", node, Some(at), format!("`{name}` is a {k} token; this needs a {kind} token")),
            _ => {}
        }
    }

    /// `intent-{tone}-solid-bg`: `{tone}` names a prop typed `{"tone":
    /// "intent"}`, `solid-bg` is one of the group's tokens, and the token
    /// resolves for every member.
    fn template(&mut self, name: &str, kind: &str, at: &str, node: Option<&str>) {
        let bad = |why: String| ("unresolved-template", why);
        let result = (|| {
            let open = name.find('{').expect("a template");
            let close = name[open..].find('}').map(|i| open + i).ok_or_else(|| bad(format!("`{name}` has an unclosed `{{`")))?;
            let prop = &name[open + 1..close];
            if name[close + 1..].contains('{') {
                return Err(bad(format!("`{name}` has more than one hole")));
            }
            let group = match self.def.prop(prop).map(|p| &p.ty) {
                Some(PropType::Tone(g)) => g.clone(),
                _ => return Err(bad(format!("`{{{prop}}}` in `{name}` is not a tone prop of this definition"))),
            };
            let prefix = format!("{group}-");
            let (head, tail) = (&name[..open], &name[close + 1..]);
            let token = tail.strip_prefix('-').filter(|_| head == prefix).ok_or_else(|| {
                bad(format!("`{name}` must read `{group}-{{{prop}}}-<token>` for the `{group}` group"))
            })?;
            self.uses.tones.entry(group.clone()).or_default().tokens.insert(token.to_string(), kind.to_string());
            let Some(tones) = self.scope.tone_group(&group) else {
                return Err(bad(format!("the theme has no tone group `{group}`")));
            };
            if !tones.tokens.iter().any(|t| t == token) {
                return Err(bad(format!("`{token}` is not one of the `{group}` group's tokens ({})", tones.tokens.join(", "))));
            }
            for member in &tones.members {
                let resolved = format!("{head}{member}{tail}");
                match self.scope.token_kind(&resolved) {
                    None => return Err(bad(format!("`{name}` doesn't resolve for tone `{member}`: no token `{resolved}`"))),
                    Some(k) if k != kind => {
                        return Err(("token-kind", format!("`{resolved}` is a {k} token; this needs a {kind} token")))
                    }
                    _ => {}
                }
            }
            Ok(())
        })();
        if let Err((code, why)) = result {
            self.err(code, node, Some(at), why);
        }
    }

    // ---- nodes ---------------------------------------------------------

    fn node(&mut self, n: &Node, env: &Env, depth: usize) {
        self.nodes += 1;
        let id = Some(n.id.as_str());
        if n.id.is_empty() {
            self.err("node-id", None, None, "a node has no id");
        } else if !self.ids.insert(n.id.clone()) {
            self.err("duplicate-id", id, None, format!("id `{}` is used twice", n.id));
        }
        if depth > MAX_DEPTH {
            return self.err("too-deep", id, None, format!("nodes nest deeper than {MAX_DEPTH}"));
        }
        let Some(kind) = n.kind() else {
            return self.err("node-shape", id, None, "a node sets exactly one of `c`, `slot`, `if`, `match`, `for`");
        };
        self.stray(n, kind);
        match kind {
            NodeKind::Primitive(tag) => self.primitive(n, tag, env, depth),
            NodeKind::Component(path) => self.component(n, path, env, depth),
            NodeKind::Native(path) => self.native(n, path, env, depth),
            NodeKind::Slot(name) => self.slot(n, name),
            NodeKind::If => {
                let cond = n.cond.as_ref().expect("an if");
                self.expect(cond, &Ty::Bool, env, id, "if");
                self.children(&n.then, env, depth);
                self.children(&n.otherwise, env, depth);
            }
            NodeKind::Match => {
                let t = self.infer(n.scrutinee.as_ref().expect("a match"), env, id, "match");
                match t {
                    Ty::Choice(Some(keys)) => {
                        for arm in n.arms.keys().filter(|k| *k != "_") {
                            if !keys.contains(arm) {
                                self.err("unknown-arm", id, Some(arm), format!("`{arm}` is not one of {}", keys.join(", ")));
                            }
                        }
                    }
                    Ty::Tone(_) | Ty::Any => {}
                    other => self.err("match-type", id, Some("match"), format!("a match takes a choice, not a {}", other.name())),
                }
                for nodes in n.arms.values() {
                    self.children(nodes, env, depth);
                }
            }
            NodeKind::For => {
                let item = match self.infer(n.each.as_ref().expect("a for"), env, id, "for") {
                    Ty::List(t) => *t,
                    Ty::Any => Ty::Any,
                    other => {
                        self.err("for-type", id, Some("for"), format!("a for repeats over a list, not a {}", other.name()));
                        Ty::Any
                    }
                };
                let Some(name) = n.item.clone() else {
                    return self.err("for-as", id, Some("as"), "a for names its item with `as`");
                };
                let mut inner = env.clone();
                inner.items.push((name, item));
                match &n.key {
                    None => self.err("for-key", id, Some("key"), "a for is keyed: give `key`"),
                    Some(k) => match self.infer(k, &inner, id, "key") {
                        Ty::Text | Ty::Number | Ty::Choice(_) | Ty::Any => {}
                        other => self.err("for-key", id, Some("key"), format!("a key is text or a number, not a {}", other.name())),
                    },
                }
                self.children(&n.body, &inner, depth);
            }
        }
    }

    fn children(&mut self, nodes: &[Node], env: &Env, depth: usize) {
        for c in nodes {
            self.node(c, env, depth + 1);
        }
    }

    /// Fields that belong to another kind of node.
    fn stray(&mut self, n: &Node, kind: NodeKind) {
        let element = matches!(kind, NodeKind::Primitive(_) | NodeKind::Component(_) | NodeKind::Native(_));
        let mut stray = Vec::new();
        if !element && (!n.props.is_empty() || !n.children.is_empty() || !n.slots.is_empty() || !n.restyle.is_empty() || n.native) {
            stray.push("props/children/slots/restyle/native");
        }
        if kind != NodeKind::If && (!n.then.is_empty() || !n.otherwise.is_empty()) {
            stray.push("then/else");
        }
        if kind != NodeKind::Match && !n.arms.is_empty() {
            stray.push("arms");
        }
        if kind != NodeKind::For && (n.item.is_some() || n.key.is_some() || !n.body.is_empty()) {
            stray.push("as/key/body");
        }
        if !stray.is_empty() {
            self.err("node-shape", Some(&n.id), None, format!("this node can't hold {}", stray.join(", ")));
        }
    }

    fn primitive(&mut self, n: &Node, tag: &str, env: &Env, depth: usize) {
        let id = Some(n.id.as_str());
        let m = self.m;
        let Some(p) = m.primitive(tag) else {
            return self.err("unknown-primitive", id, Some("c"), format!("`{tag}` is not a framework primitive"));
        };
        if let Some(why) = &p.refused {
            self.err("refused-primitive", id, Some("c"), format!("`{tag}` can't be in a model: {why}"));
        }
        if !n.slots.is_empty() || !n.restyle.is_empty() {
            self.err("node-shape", id, None, "a primitive takes no `slots` or `restyle`; style it with `style`");
        }
        for (name, value) in &n.props {
            let Some(prop) = p.prop(name).or_else(|| m.common_props.iter().find(|c| c.name == *name)) else {
                self.err("unknown-prop", id, Some(name), format!("`{tag}` has no prop `{name}`"));
                continue;
            };
            match &prop.data {
                Data::Yes => {}
                Data::Generated { message } => {
                    if !self.is_callers(value, env) {
                        self.err("generated-prop", id, Some(name), format!(
                            "`{name}` isn't authored: {message}. A component may pass on the one its caller gives, as {{\"prop\": <an optional text prop>}}"
                        ));
                    }
                    continue;
                }
                Data::No { message, .. } => {
                    self.err("not-data-prop", id, Some(name), format!("`{name}` is not data: {message}"));
                    continue;
                }
            }
            self.primitive_value(n, name, &prop.kind, value, env);
        }
        let takes_children = p.props.iter().any(|x| x.kind == PropKind::Children);
        if !n.children.is_empty() && !takes_children {
            self.err("no-children", id, Some("children"), format!("`{tag}` takes no children"));
        }
        self.children(&n.children, env, depth);
    }

    /// Whether `value` is an optional text prop as it is: the one value a
    /// definition may give a generated prop (`test_id`), since it is the
    /// caller's and unset by default.
    fn is_callers(&self, value: &Json, env: &Env) -> bool {
        let Ok(Expr::Prop(p)) = Expr::parse(value) else { return false };
        let shadowed = env.items.iter().any(|(item, _)| *item == p);
        !shadowed && self.def.prop(&p).is_some_and(|d| d.optional && d.ty == PropType::Text)
    }

    fn primitive_value(&mut self, n: &Node, name: &str, kind: &PropKind, value: &Json, env: &Env) {
        let id = Some(n.id.as_str());
        let want = match kind {
            PropKind::Style => return self.style_binding(n, name, value, env),
            PropKind::Event { args } => {
                let args = args.iter().map(kind_ty).collect();
                return self.actions(value, args, env, id, name);
            }
            PropKind::NamedEvents => {
                let Some(obj) = value.as_object() else {
                    return self.err("prop-kind", id, Some(name), "named actions are an object of name → action");
                };
                for v in obj.values() {
                    self.actions(v, Vec::new(), env, id, name);
                }
                return;
            }
            PropKind::Children => return self.err("children-prop", id, Some(name), "children go in `children`"),
            PropKind::Accessibility => {
                return self.err("prop-kind", id, Some(name), "set accessibility with the `a11y_*` props");
            }
            PropKind::NodeRef => {
                match Expr::parse(value) {
                    Ok(Expr::Lit(Literal::Text(target))) => {
                        if self.def.find(&target).is_none() {
                            self.err("unknown-node-ref", id, Some(name), format!("no node `{target}` in this definition"));
                        }
                    }
                    _ => self.err("prop-kind", id, Some(name), "a node reference is {\"text\": <node id>}"),
                }
                return;
            }
            PropKind::Route => {
                match Expr::parse(value) {
                    Ok(Expr::Lit(Literal::Text(route))) => {
                        if self.scope.route(&route) == Some(false) {
                            self.err("unknown-route", id, Some(name), format!("the app has no route `{route}`"));
                        }
                    }
                    _ => self.err("prop-kind", id, Some(name), "a route is {\"text\": <route id>}"),
                }
                return;
            }
            PropKind::Struct { .. } | PropKind::Flags { .. } | PropKind::Tuple { .. } => {
                let Some(shape) = kind_shape(kind) else { return };
                return self.value(value, &shape, name, id, false);
            }
            PropKind::Choice { of } => match unit_variants(self.m, of) {
                // A unit-only enum is a choice expression, so a component's
                // own choice prop can feed it when its keys fit.
                Some(variants) => {
                    match Expr::parse(value) {
                        Ok(e) => self.variant(&e, &variants, env, id, name),
                        Err(e) => self.err("expression", id, Some(name), e),
                    }
                    return;
                }
                // Variants with payloads take the style-value forms.
                None => return self.value(value, &Shape::Named { name: of.clone() }, name, id, false),
            },
            PropKind::Opaque => return,
            other => kind_ty(other),
        };
        match Expr::parse(value) {
            Ok(e) => {
                self.expect(&e, &want, env, id, name);
                self.hard_coded_text(&e, id, name);
            }
            Err(e) => self.err("expression", id, Some(name), e),
        }
    }

    /// Check `e` against a framework enum's `variants`. A literal is a
    /// variant's name; a choice prop's keys may also be in snake case, as a
    /// declarative component's are when the prop's type is that enum.
    fn variant(&mut self, e: &Expr, variants: &[String], env: &Env, id: Option<&str>, name: &str) {
        match e {
            Expr::Select(c, t, f) => {
                self.expect(c, &Ty::Bool, env, id, name);
                self.variant(t, variants, env, id, name);
                self.variant(f, variants, env, id, name);
            }
            Expr::Lit(_) => self.expect(e, &Ty::Choice(Some(variants.to_vec())), env, id, name),
            _ => {
                let want = |keys: Vec<String>| Ty::Choice(Some(keys));
                let got = self.infer(e, env, id, name);
                let snake: Vec<String> = variants.iter().map(|v| design_manifest::snake_case(v)).collect();
                if !fits(&want(variants.to_vec()), &got) && !fits(&want(snake), &got) {
                    let message = format!("expected a {}, got a {}", want(variants.to_vec()).name(), got.name());
                    self.err("type-mismatch", id, Some(name), message);
                }
            }
        }
    }

    fn style_binding(&mut self, n: &Node, name: &str, value: &Json, env: &Env) {
        let id = Some(n.id.as_str());
        let b: StyleBinding = match serde_json::from_value(value.clone()) {
            Ok(b) => b,
            Err(e) => return self.err("style-binding", id, Some(name), format!("a style is {{\"sheet\": …, \"axes\": …}}: {e}")),
        };
        let sheet = self.def.sheets.get(&b.sheet).or_else(|| self.scope.exported_sheet(&b.sheet));
        let Some(sheet) = sheet.cloned() else {
            return self.err("unknown-sheet", id, Some(name), format!("no sheet `{}`", b.sheet));
        };
        for (axis, expr) in &b.axes {
            let Some(a) = sheet.axes.get(axis) else {
                self.err("unknown-axis", id, Some(name), format!("sheet `{}` has no axis `{axis}`", b.sheet));
                continue;
            };
            let arms: Vec<String> = a.arms.keys().map(str::to_string).collect();
            match self.infer(expr, env, id, name) {
                Ty::Bool => {
                    if !arms.iter().any(|k| k == "on") || arms.iter().any(|k| k != "on" && k != "off") {
                        self.err("axis-type", id, Some(name), format!("a bool binds an on/off axis; `{axis}` has {}", arms.join(", ")));
                    }
                }
                Ty::Choice(_) => self.expect(expr, &Ty::Choice(Some(arms)), env, id, name),
                Ty::Tone(_) | Ty::Any => {}
                other => self.err("axis-type", id, Some(name), format!("axis `{axis}` takes a choice or a bool, not a {}", other.name())),
            }
        }
    }

    /// Report a path that could mean two components, naming them.
    fn ambiguous(&mut self, node: Option<&str>, path: &str) -> bool {
        let could = self.scope.ambiguous(path);
        if could.is_empty() {
            return false;
        }
        let could = could.iter().map(|p| format!("`{p}`")).collect::<Vec<_>>().join(" or ");
        self.err("ambiguous-component", node, Some("c"), format!("`{path}` could be {could}; name one by its full path"));
        true
    }

    fn component(&mut self, n: &Node, path: &str, env: &Env, depth: usize) {
        let id = Some(n.id.as_str());
        let Some(target) = self.scope.definition(path) else {
            if self.ambiguous(id, path) {
                return;
            }
            if self.scope.native(path).is_some() {
                return self.err("not-declarative", id, Some("c"), format!("`{path}` isn't declarative; place it with \"native\": true"));
            }
            let why = self.scope.unplaceable(path).unwrap_or_else(|| format!("no component `{path}`"));
            return self.err("unknown-component", id, Some("c"), why);
        };
        let target = target.clone();
        let rust = self.scope.read_from_rust(path);
        for (name, value) in &n.props {
            let Some(decl) = target.prop(name) else {
                self.err("unknown-prop", id, Some(name), format!("`{path}` has no prop `{name}`"));
                continue;
            };
            match &decl.ty {
                PropType::Slot | PropType::Children => {
                    self.err("slot-in-props", id, Some(name), format!("fill `{name}` with `slots` (or `children`)"));
                }
                PropType::Event(args) => {
                    let args = args.iter().map(Ty::of).collect();
                    self.actions(value, args, env, id, name);
                }
                t => match Expr::parse(value) {
                    Ok(e) => {
                        let want = Ty::of(t);
                        self.expect(&e, &want, env, id, name);
                        if let (PropType::Choice(keys), Expr::Lit(Literal::Choice(k))) = (t, &e) {
                            if !keys.contains(k) {
                                self.err("choice-key", id, Some(name), format!("`{k}` is not one of {}", keys.join(", ")));
                            }
                        }
                        if rust && !fits_rust_type(&e, t) {
                            self.err("shared-type", id, Some(name), rust_type_refusal(path, name));
                        }
                        self.hard_coded_text(&e, id, name);
                    }
                    Err(e) => self.err("expression", id, Some(name), e),
                },
            }
        }
        for decl in target.props.iter().filter(|d| d.required() && !matches!(d.ty, PropType::Event(_))) {
            if !n.props.contains_key(&decl.name) {
                self.err("missing-prop", id, Some(&decl.name), format!("`{path}` needs `{}`", decl.name));
            }
        }
        if !n.children.is_empty() && target.prop("children").is_none() {
            self.err("no-children", id, Some("children"), format!("`{path}` takes no children"));
        }
        for slot in n.slots.keys() {
            if slot == "children" {
                self.err("children-slot", id, Some(slot), "children go in `children`, not `slots`");
            } else if !matches!(target.prop(slot).map(|d| &d.ty), Some(PropType::Slot)) {
                self.err("unknown-slot", id, Some(slot), format!("`{path}` has no slot `{slot}`"));
            }
        }
        for (slot, r) in &n.restyle {
            match target.sheets.get(slot) {
                None => self.err("unknown-sheet", id, Some(slot), format!("`{path}` has no sheet `{slot}`")),
                Some(sheet) => {
                    let sheet = sheet.clone();
                    self.restyle(n, slot, r, &sheet);
                }
            }
        }
        self.children(&n.children, env, depth);
        for nodes in n.slots.values() {
            self.children(nodes, env, depth);
        }
    }

    fn restyle(&mut self, n: &Node, slot: &str, r: &Restyle, sheet: &Sheet) {
        let id = Some(n.id.as_str());
        let at = format!("restyle.{slot}");
        self.node_rules(&r.base, &format!("{at}.base"), id);
        for (axis, arms) in &r.axes {
            let Some(a) = sheet.axes.get(axis) else {
                self.err("unknown-axis", id, Some(&at), format!("sheet `{slot}` has no axis `{axis}`"));
                continue;
            };
            for (arm, rules) in arms {
                if !a.arms.contains_key(arm) {
                    self.err("unknown-arm", id, Some(&at), format!("axis `{axis}` has no arm `{arm}`"));
                }
                self.node_rules(rules, &format!("{at}.{axis}.{arm}"), id);
            }
        }
    }

    fn node_rules(&mut self, rules: &Rules, at: &str, node: Option<&str>) {
        for (prop, value) in rules {
            let field = SHORTHANDS.iter().find(|(s, _)| s == prop).map(|(_, f)| f[0]).unwrap_or(prop);
            match self.m.style_property(field).map(|p| p.value.clone()) {
                None => self.err("unknown-style-property", node, Some(at), format!("`{prop}` is not a style property")),
                Some(shape) => {
                    self.value(value, &shape, &format!("{at}.{prop}"), node, true);
                    if let Some(advice) = theme_only::advice(field, value) {
                        self.warn("theme-only", node, Some(at), advice);
                    }
                }
            }
        }
    }

    fn native(&mut self, n: &Node, path: &str, env: &Env, depth: usize) {
        let id = Some(n.id.as_str());
        let Some(props) = self.scope.native(path) else {
            if self.ambiguous(id, path) {
                return;
            }
            let why = self.scope.unplaceable(path).unwrap_or_else(|| format!("no catalogued component `{path}`"));
            return self.err("unknown-component", id, Some("c"), why);
        };
        for (name, value) in &n.props {
            if !props.contains(name) {
                self.err("unknown-prop", id, Some(name), format!("`{path}` has no prop `{name}`"));
                continue;
            }
            if super::expr::looks_like_action(value) {
                match self.scope.native_event(path, name) {
                    Some(args) => {
                        let args = args.iter().map(|t| t.as_ref().map_or(Ty::Any, Ty::of)).collect();
                        self.actions(value, args, env, id, name);
                    }
                    None if self.uses_payload(value) => self.err(
                        "native-payload",
                        id,
                        Some(name),
                        format!("the catalog doesn't say what `{path}`'s `{name}` carries, so a handler can't read or pass on its values"),
                    ),
                    None => self.actions(value, Vec::new(), env, id, name),
                }
            } else if let Err(e) = Expr::parse(value).map(|e| self.infer(&e, env, id, name)) {
                self.err("expression", id, Some(name), e);
            }
        }
        if !n.restyle.is_empty() {
            self.err("node-shape", id, None, "a native component takes no `restyle`");
        }
        self.children(&n.children, env, depth);
        for nodes in n.slots.values() {
            self.children(nodes, env, depth);
        }
    }

    /// Whether the handler `value` reads its event's values, or passes
    /// them on to an event that takes some.
    fn uses_payload(&self, value: &Json) -> bool {
        Action::parse_list(value).into_iter().flatten().any(|a| {
            let passed_on = matches!(&a, Action::Emit { event, args } if args.is_empty()
                && matches!(self.def.prop(event).map(|p| &p.ty), Some(PropType::Event(want)) if !want.is_empty()));
            passed_on || a.exprs().into_iter().any(|e| {
                let mut reads = false;
                e.walk(&mut |x| reads |= matches!(x, Expr::Arg { .. }));
                reads
            })
        })
    }

    fn slot(&mut self, n: &Node, name: &str) {
        let id = Some(n.id.as_str());
        if name == "children" {
            if self.def.prop("children").is_none() {
                return self.err("unknown-slot", id, Some("slot"), "this definition declares no `children` prop");
            }
            self.children_placed += 1;
            if self.children_placed == 2 {
                self.err("children-twice", id, Some("slot"), "`children` is placed at most once");
            }
            return;
        }
        if !matches!(self.def.prop(name).map(|p| &p.ty), Some(PropType::Slot)) {
            self.err("unknown-slot", id, Some("slot"), format!("`{name}` is not a slot prop of this definition"));
        }
    }

    // ---- actions -------------------------------------------------------

    fn actions(&mut self, value: &Json, args: Vec<Ty>, env: &Env, node: Option<&str>, at: &str) {
        let list = match Action::parse_list(value) {
            Ok(l) => l,
            Err(e) => return self.err("action", node, Some(at), e),
        };
        let mut inner = env.clone();
        inner.args = Some(args);
        for a in &list {
            self.action(a, &inner, node, at);
        }
    }

    fn action(&mut self, a: &Action, env: &Env, node: Option<&str>, at: &str) {
        match a {
            Action::Emit { event, args } => {
                let Some(PropType::Event(want)) = self.def.prop(event).map(|p| p.ty.clone()) else {
                    return self.err("unknown-event", node, Some(at), format!("`{event}` is not an event prop of this definition"));
                };
                // No `args`: the incoming payload is passed on as it is.
                if args.is_empty() && !want.is_empty() {
                    let want: Vec<Ty> = want.iter().map(Ty::of).collect();
                    let got = env.args.clone().unwrap_or_default();
                    if want.len() != got.len() || !want.iter().zip(&got).all(|(w, g)| fits(w, g)) {
                        let list = |ts: &[Ty]| match ts {
                            [] => "nothing".to_string(),
                            ts => ts.iter().map(Ty::name).collect::<Vec<_>>().join(", "),
                        };
                        self.err(
                            "emit-args",
                            node,
                            Some(at),
                            format!("`{event}` takes {}, and the payload passed on is {}; write its `args`", list(&want), list(&got)),
                        );
                    }
                    return;
                }
                self.arguments(event, &want, args, env, node, at);
            }
            Action::Navigate(route) => {
                if route != "back" && self.scope.route(route) == Some(false) {
                    self.err("unknown-route", node, Some(at), format!("the app has no route `{route}`"));
                }
            }
            Action::OpenUrl(e) => self.expect(e, &Ty::Text, env, node, at),
            Action::Registered { name, args } => match self.scope.action(name) {
                None => self.err("unknown-action", node, Some(at), format!("unknown action `{name}`")),
                Some(want) => {
                    self.arguments(name, &want, args, env, node, at);
                    self.numbers(name, args, env, node, at);
                }
            },
            Action::Call { path, args } => {
                let segments: Vec<&str> = path.split("::").collect();
                if !segments.iter().all(|s| is_rust_name(s)) {
                    return self.err("call-path", node, Some(at), format!("`{path}` is not the path of a Rust function"));
                }
                // One segment: a function of the definition's functions
                // file, whose signature codegen writes from this call.
                if segments.len() == 1 {
                    for e in args {
                        self.infer(e, env, node, at);
                    }
                    return;
                }
                match self.scope.function(path) {
                    Some(want) => {
                        self.arguments(path, &want, args, env, node, at);
                        self.numbers(path, args, env, node, at);
                    }
                    None => self.err(
                        "unknown-function",
                        node,
                        Some(at),
                        format!("no function `{path}` marked `#[declarative_fn]`; a definition calls only marked functions"),
                    ),
                }
            }
            Action::Reserved { form, .. } => {
                self.err("needs-signals", node, Some(at), format!("the `{form}` action {NEEDS_SIGNALS}"));
            }
        }
    }

    /// The arguments given to `callee`, one per parameter and of its type.
    fn arguments(&mut self, callee: &str, want: &[PropType], args: &[Expr], env: &Env, node: Option<&str>, at: &str) {
        if want.len() != args.len() {
            return self.err("emit-args", node, Some(at), format!("`{callee}` takes {} argument(s), not {}", want.len(), args.len()));
        }
        for (w, e) in want.iter().zip(args) {
            self.expect(e, &Ty::of(w), env, node, at);
        }
    }

    /// The number arguments of `callee`, each in its Rust type.
    fn numbers(&mut self, callee: &str, args: &[Expr], env: &Env, node: Option<&str>, at: &str) {
        for (ty, e) in self.scope.number_types(callee).iter().zip(args) {
            if !ty.is_empty() {
                self.number(callee, ty, e, env, node, at);
            }
        }
    }

    fn number(&mut self, callee: &str, ty: &str, e: &Expr, env: &Env, node: Option<&str>, at: &str) {
        let got = match e {
            Expr::Lit(Literal::Number(n)) => {
                if let Err(why) = literal_number(ty, n.as_f64().unwrap_or(0.0)) {
                    self.err("number-type", node, Some(at), format!("`{callee}` takes a `{ty}`: {why}"));
                }
                return;
            }
            Expr::Select(_, a, b) => {
                self.number(callee, ty, a, env, node, at);
                return self.number(callee, ty, b, env, node, at);
            }
            Expr::Prop(p) => match self.def.prop(p) {
                Some(d) if d.ty == PropType::Number => number_prop_type(d.integer),
                Some(d) if d.ty == PropType::List(Box::new(PropType::Number)) => "f32",
                _ => return,
            },
            // A record field or a list item; a payload's type is codegen's
            // to know.
            Expr::Item { name, field } => {
                let item = env.items.iter().rev().find(|(n, _)| n == name).map(|(_, t)| t);
                let t = match (item, field) {
                    (Some(Ty::Record(fields)), Some(f)) => fields.get(f),
                    (t, None) => t,
                    _ => None,
                };
                match t {
                    Some(Ty::Number) => "f32",
                    Some(Ty::List(t)) if **t == Ty::Number => "f32",
                    _ => return,
                }
            }
            _ => return,
        };
        if got != ty {
            self.err(
                "number-type",
                node,
                Some(at),
                format!("`{callee}` takes a `{ty}`, and `{}` is an `{got}` in Rust; change the function's argument to `{got}`", e.to_json()),
            );
        }
    }

    // ---- expressions ---------------------------------------------------

    /// Check `e` fits `want`, including a literal choice key against the
    /// keys `want` lists.
    fn expect(&mut self, e: &Expr, want: &Ty, env: &Env, node: Option<&str>, at: &str) {
        if let Expr::Lit(l) = e {
            self.wanted(l, want);
        }
        match (e, want) {
            (Expr::Lit(Literal::Choice(k)), Ty::Choice(Some(keys))) => {
                if !keys.contains(k) {
                    self.err("choice-key", node, Some(at), format!("`{k}` is not one of {}", keys.join(", ")));
                }
            }
            (Expr::Select(c, t, f), _) => {
                self.expect(c, &Ty::Bool, env, node, at);
                self.expect(t, want, env, node, at);
                self.expect(f, want, env, node, at);
            }
            _ => {
                let got = self.infer(e, env, node, at);
                if !fits(want, &got) {
                    self.err("type-mismatch", node, Some(at), format!("expected a {}, got a {}", want.name(), got.name()));
                }
            }
        }
    }

    /// Note the tokens and tones the literal `l` names where a `want` goes.
    fn wanted(&mut self, l: &Literal, want: &Ty) {
        match (l, want) {
            (Literal::Token(name), Ty::Token(kind)) => self.uses.token(name, kind.as_deref()),
            (Literal::Token(name), Ty::Color) => self.uses.token(name, Some("color")),
            (Literal::Token(name), _) => self.uses.token(name, None),
            (Literal::Tone(tone), Ty::Tone(Some(group))) => {
                self.uses.tones.entry(group.clone()).or_default().members.insert(tone.clone());
            }
            (Literal::List(items), Ty::List(want)) => items.iter().for_each(|l| self.wanted(l, want)),
            (Literal::Record(fields), Ty::Record(want)) => {
                for (name, l) in fields {
                    self.wanted(l, want.get(name).unwrap_or(&Ty::Any));
                }
            }
            _ => {}
        }
    }

    fn literal_ty(&mut self, l: &Literal) -> Ty {
        match l {
            Literal::Text(_) => Ty::Text,
            Literal::Number(_) => Ty::Number,
            Literal::Bool(_) => Ty::Bool,
            Literal::Choice(_) => Ty::Choice(None),
            Literal::Tone(_) => Ty::Tone(None),
            Literal::Icon(_) => Ty::Icon,
            Literal::Image(_) => Ty::Image,
            Literal::Color(_) => Ty::Color,
            Literal::Token(name) => Ty::Token(self.scope.token_kind(name)),
            Literal::List(items) => Ty::List(Box::new(items.first().map(|i| self.literal_ty(i)).unwrap_or(Ty::Any))),
            Literal::Record(fields) => Ty::Record(fields.iter().map(|(k, v)| (k.clone(), self.literal_ty(v))).collect()),
        }
    }

    fn infer(&mut self, e: &Expr, env: &Env, node: Option<&str>, at: &str) -> Ty {
        match e {
            Expr::Lit(Literal::Token(name)) => {
                self.uses.token(name, None);
                if self.scope.token_kind(name).is_none() {
                    self.err("unknown-token", node, Some(at), format!("the token set has no `{name}`"));
                }
                self.literal_ty(&Literal::Token(name.clone()))
            }
            Expr::Lit(l) => self.literal_ty(l),
            Expr::Prop(name) => match self.def.prop(name) {
                None => {
                    self.err("unknown-prop-read", node, Some(at), format!("no prop `{name}`"));
                    Ty::Any
                }
                Some(p) => Ty::of(&p.ty),
            },
            Expr::Item { name, field } => {
                let Some((_, t)) = env.items.iter().rev().find(|(n, _)| n == name) else {
                    self.err("unknown-item", node, Some(at), format!("no loop item `{name}` here"));
                    return Ty::Any;
                };
                self.field(name, t.clone(), field.as_deref(), "unknown-item", node, at)
            }
            Expr::Arg { index, field } => match &env.args {
                None => {
                    self.err("arg-outside-action", node, Some(at), "`arg` reads an event's argument, inside an action");
                    Ty::Any
                }
                Some(args) => match args.get(*index).cloned() {
                    Some(t) => self.field(&format!("arg {index}"), t, field.as_deref(), "unknown-arg-field", node, at),
                    None => {
                        self.err("arg-outside-action", node, Some(at), format!("the event has {} argument(s); no `arg` {index}", args.len()));
                        Ty::Any
                    }
                },
            },
            Expr::Template(parts) => {
                for p in parts {
                    if let TemplatePart::Expr(e) = p {
                        match self.infer(e, env, node, at) {
                            Ty::Text | Ty::Number | Ty::Choice(_) | Ty::Any => {}
                            other => self.err("type-mismatch", node, Some(at), format!("a template hole takes text or a number, not a {}", other.name())),
                        }
                    }
                }
                Ty::Text
            }
            Expr::Not(x) => {
                self.expect(x, &Ty::Bool, env, node, at);
                Ty::Bool
            }
            Expr::And(xs) | Expr::Or(xs) => {
                for x in xs {
                    self.expect(x, &Ty::Bool, env, node, at);
                }
                Ty::Bool
            }
            Expr::Eq(a, b) | Expr::Ne(a, b) => {
                let (ta, tb) = (self.infer(a, env, node, at), self.infer(b, env, node, at));
                if !fits(&ta, &tb) && !fits(&tb, &ta) {
                    self.err("type-mismatch", node, Some(at), format!("can't compare a {} with a {}", ta.name(), tb.name()));
                }
                for (lit, other) in [(a, &tb), (b, &ta)] {
                    if let (Expr::Lit(Literal::Choice(k)), Ty::Choice(Some(keys))) = (&**lit, other) {
                        if !keys.contains(k) {
                            self.err("choice-key", node, Some(at), format!("`{k}` is not one of {}", keys.join(", ")));
                        }
                    }
                }
                Ty::Bool
            }
            Expr::IsSet(x) => {
                let ok = match &**x {
                    Expr::Prop(name) => match self.def.prop(name) {
                        Some(p) => p.optional || matches!(p.ty, PropType::Slot | PropType::Children | PropType::Event(_)),
                        None => {
                            self.infer(x, env, node, at);
                            true
                        }
                    },
                    _ => false,
                };
                if !ok {
                    self.err("type-mismatch", node, Some(at), "`is_set` reads an optional prop, slot or event");
                }
                Ty::Bool
            }
            Expr::IsEmpty(x) => {
                match self.infer(x, env, node, at) {
                    Ty::Text | Ty::List(_) | Ty::Any => {}
                    other => self.err("type-mismatch", node, Some(at), format!("`is_empty` reads text or a list, not a {}", other.name())),
                }
                Ty::Bool
            }
            Expr::Select(c, t, f) => {
                self.expect(c, &Ty::Bool, env, node, at);
                let (tt, tf) = (self.infer(t, env, node, at), self.infer(f, env, node, at));
                if !fits(&tt, &tf) && !fits(&tf, &tt) {
                    self.err("type-mismatch", node, Some(at), format!("`select`'s branches differ: {} and {}", tt.name(), tf.name()));
                    return Ty::Any;
                }
                match (tt, tf) {
                    // Two literal choices: the result may be either key.
                    (Ty::Choice(None), Ty::Choice(None)) => {
                        let keys = [&**t, &**f].into_iter().filter_map(|e| match e {
                            Expr::Lit(Literal::Choice(k)) => Some(k.clone()),
                            _ => None,
                        });
                        Ty::Choice(Some(keys.collect()))
                    }
                    (Ty::Any, other) | (other, _) => other,
                }
            }
            Expr::State(_) | Expr::Derived(_) => {
                self.err("needs-signals", node, Some(at), format!("reading local state {NEEDS_SIGNALS}"));
                Ty::Any
            }
            Expr::Op { op, .. } => {
                self.err("needs-signals", node, Some(at), format!("operator `{op}`: {NEEDS_SIGNALS}"));
                Ty::Any
            }
        }
    }

    /// The type of `field` of a value `name` of type `t`, or `t` itself.
    fn field(&mut self, name: &str, t: Ty, field: Option<&str>, code: &str, node: Option<&str>, at: &str) -> Ty {
        let Some(f) = field else { return t };
        match t {
            Ty::Any => Ty::Any,
            Ty::Record(fields) => fields.get(f).cloned().unwrap_or_else(|| {
                self.err(code, node, Some(at), format!("`{name}` has no field `{f}`"));
                Ty::Any
            }),
            other => {
                self.err(code, node, Some(at), format!("`{name}` is a {}, with no field `{f}`", other.name()));
                Ty::Any
            }
        }
    }

    fn hard_coded_text(&mut self, e: &Expr, node: Option<&str>, at: &str) {
        let mut found = None;
        e.walk(&mut |x| match x {
            Expr::Lit(Literal::Text(s)) if !s.trim().is_empty() => found = found.take().or(Some(s.clone())),
            Expr::Template(parts) => {
                for p in parts {
                    if let TemplatePart::Text(s) = p {
                        if !s.trim().is_empty() && found.is_none() {
                            found = Some(s.clone());
                        }
                    }
                }
            }
            _ => {}
        });
        if let Some(s) = found {
            self.warn("hard-coded-text", node, Some(at), format!("hard-coded text `{s}`: make it a prop with a default so callers can replace it"));
        }
    }

    // ---- file-wide -----------------------------------------------------

    /// A component that places itself, directly or through others.
    fn recursion(&mut self) {
        let mut stack = vec![format!("app::{}", self.def.name)];
        if let Some(path) = self.reaches_self(self.def, &mut stack) {
            self.err("recursive-component", None, None, format!("the component places itself: {path}"));
        }
    }

    /// `stack` holds the full path of each definition entered. Only the
    /// project's definitions can place this one again: a crate's component
    /// of the same name is another component.
    fn reaches_self(&self, def: &Definition, stack: &mut Vec<String>) -> Option<String> {
        if stack.len() > MAX_INSTANCE_DEPTH {
            return Some(format!("{} (deeper than {MAX_INSTANCE_DEPTH})", stack.join(" → ")));
        }
        for n in def.nodes() {
            let Some(NodeKind::Component(path)) = n.kind() else { continue };
            if path.strip_prefix("app::") == Some(self.def.name.as_str()) {
                return Some(format!("{} → {path}", stack.join(" → ")));
            }
            if stack.iter().any(|s| s == path) {
                continue;
            }
            if let Some(inner) = self.scope.definition(path) {
                stack.push(path.to_string());
                if let Some(found) = self.reaches_self(inner, stack) {
                    return Some(found);
                }
                stack.pop();
            }
        }
        None
    }

    fn uses(&mut self) {
        let used = used_actions(self.def);
        for name in &used {
            if !self.def.uses.contains(name) {
                self.err("uses", None, Some("uses"), format!("the body calls `{name}`; list it in `uses`"));
            }
        }
        for name in &self.def.uses {
            if self.scope.action(name).is_none() {
                self.err("unknown-action", None, Some("uses"), format!("unknown action `{name}`"));
            } else if !used.contains(name) {
                self.warn("unused-use", None, Some("uses"), format!("`{name}` is listed in `uses` but never called"));
            }
        }
    }
}

/// Whether `s` can name a Rust function.
fn is_rust_name(s: &str) -> bool {
    !s.is_empty() && !s.starts_with(|c: char| c.is_ascii_digit()) && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// The expression type a primitive prop kind takes.
fn kind_ty(k: &PropKind) -> Ty {
    match k {
        PropKind::Text => Ty::Text,
        PropKind::Bool => Ty::Bool,
        PropKind::Number { .. } => Ty::Number,
        PropKind::Choice { .. } => Ty::Choice(None),
        PropKind::Color => Ty::Color,
        PropKind::Length => Ty::Token(Some("length".into())),
        PropKind::Icon => Ty::Icon,
        PropKind::Image => Ty::Image,
        PropKind::List => Ty::List(Box::new(Ty::Any)),
        _ => Ty::Any,
    }
}

/// The style-value shape of a struct, flags or tuple prop.
fn kind_shape(k: &PropKind) -> Option<Shape> {
    Some(match k {
        PropKind::Struct { of } | PropKind::Flags { of } | PropKind::Choice { of } => Shape::Named { name: of.clone() },
        PropKind::Number { integer } => Shape::Number { integer: *integer },
        PropKind::Bool => Shape::Bool,
        PropKind::Text => Shape::Text,
        PropKind::Tuple { items } => Shape::Tuple { items: items.iter().map(kind_shape).collect::<Option<_>>()? },
        _ => return None,
    })
}

/// The variant names of `of` when every variant is a unit; `None` when
/// any carries a payload or the type is not an enum.
fn unit_variants(m: &Manifest, of: &str) -> Option<Vec<String>> {
    match m.types.get(of) {
        Some(TypeSchema::Enum { variants }) if variants.iter().all(|v| v.payload == design_manifest::Payload::Unit) => {
            Some(variants.iter().map(|v| v.name.clone()).collect())
        }
        _ => None,
    }
}

/// Choices a primitive's choice prop accepts, for callers that want them.
pub fn choice_variants<'m>(m: &'m Manifest, of: &str) -> Vec<&'m str> {
    match m.types.get(of) {
        Some(TypeSchema::Enum { variants }) => variants.iter().map(|v| v.name.as_str()).collect(),
        _ => Vec::new(),
    }
}
