//! A definition as one module: `#[component(declarative)]` in the §9.2
//! subset, its `component_styles!`, and the types its props name
//! (docs/specs/3868-design-primitives.md §9.3, §9.4).
//!
//! Every spelling is the one `runtime-macros-declarative` reads back:
//!
//! | Model | Rust |
//! |---|---|
//! | a prop | an inline prop: `#[prop(default = "Remove", label)] label: String`, `Option<T>` when optional, `///` docs |
//! | `{"choice": [...]}` prop | the sheet axis type it binds (`BadgeTone`), or `#[derive(PropControl)] enum <Name><Prop>` |
//! | `{"list": {"record": …}}` prop | `Vec<<Name><Prop>Item>`, a `#[derive(IdealystSchema)]` struct |
//! | `{"event": [...]}` prop | `Rc<dyn Fn(…)>` |
//! | primitive / component node | `view(gap = …) { … }` / `Badge(tone = BadgeTone::Danger, header = ui! { … }) { … }` |
//! | `{"slot": "leading"}` | `leading` |
//! | `{"if": {"is_set": {"prop": "icon"}}}` | `if let Some(icon) = icon { … }` |
//! | `if` / `match` / `for` | `if c { … } else { … }`, `match size { Size::Sm => { … } _ => {} }`, `for tab in tabs, key = tab.id { … }` |
//! | `{"select": [c, a, b]}` | `if c { a } else { b }`, written inline where it's used |
//! | a template in `text` | an f-string: `text { "Hi {name}" }` |
//! | `{"sheet": "root", "axes": {"tone": e}}` | `style = BadgeStyles::root().set(e)` when `e` has the axis type, else `.tone(e)` |
//! | actions | `on_click = on_remove`, `move \|\| on_change(!checked)`, `move \|\| navigate("home")`, `move \|\| open_url(url)`, `move \|\| action::toast::show(m)`, `move \|\| save()` |
//!
//! Refused, each with a message naming the node or prop: the pass-2 forms
//! (state, derived, ops, reserved actions), a token prop (no Rust type
//! carries a token yet), a number prop's `min`/`max` (`#[prop]` has no
//! range), a single record prop (the lowering reads only a list of
//! records), a non-empty list or a record default, a literal image,
//! colour or token in the body (the lowering has no Rust spelling for
//! them), a choice literal whose Rust type isn't known (a native
//! component's prop), a template outside `text` or with a hole other
//! than a prop or a loop item, a per-instance restyle (the lowering
//! refuses `styles = …` until it has a form), more than one action on
//! an event, a binding to another component's sheet, and anything a
//! name can't spell as an identifier.
//!
//! `navigate` (by route id) and hand-written fns (`slot_fn`) are imported
//! from the definition's slot module, `<module>_slots.rs`, written once as
//! a stub ([`DefinitionFiles::slots`]) and owned by the developer after
//! that; registered actions are called as `action::<a>::<b>` from the
//! app's `crate::action` module.

use std::collections::{BTreeMap, BTreeSet};

use design_manifest::PropKind;
use design_model::v3::{Action, Definition, Expr, Literal, Node, NodeKind, PropDecl, PropType, StyleBinding, TemplatePart};
use serde_json::Value as Json;

use super::value::TokenNames;
use super::{header, names, sheets, File, Imports, Project};

/// What a definition generates.
#[derive(Clone, Debug, PartialEq)]
pub struct DefinitionFiles {
    /// The definition's module, rewritten on every generate.
    pub module: File,
    /// The slot module's first version, when the definition calls
    /// `navigate` or a hand-written fn: a stub per function. Write it only
    /// when the file doesn't exist; the developer owns it after that.
    pub slots: Option<File>,
}

/// Generate `def`'s module against `project`. `sources` are the design
/// files it came from, for the header. The error lists every refusal.
pub fn generate_definition(def: &Definition, project: &Project, sources: &[&str]) -> Result<DefinitionFiles, String> {
    let tokens = TokenNames::new(project.tokens, project.themes);
    let mut g = Gen {
        def,
        p: project,
        tokens: &tokens,
        module: names::snake_case(&def.name),
        imports: Imports::default(),
        errs: Vec::new(),
        items: Vec::new(),
        slot_fns: BTreeMap::new(),
        tags: BTreeMap::new(),
        props: BTreeMap::new(),
        used_actions: BTreeSet::new(),
    };
    let text = g.run(sources);
    if !g.errs.is_empty() {
        return Err(format!("`{}` can't be generated as Rust:\n- {}", def.name, g.errs.join("\n- ")));
    }
    let slots = (!g.slot_fns.is_empty()).then(|| g.slots_file());
    Ok(DefinitionFiles { module: File { path: format!("{}.rs", g.module), text }, slots })
}

/// The Rust type a choice prop of `def` takes: the sheet axis type when
/// the prop drives that axis and has exactly its keys, in order;
/// otherwise its own enum. Also how another definition's module names it
/// (a component node's choice literal).
pub fn choice_type(def: &Definition, prop: &str) -> String {
    match bound_axis(def, prop) {
        Some(axis) => axis_type(def, &axis),
        None => format!("{}{}", def.name, names::pascal_case(prop)),
    }
}

/// The sheet axis a choice prop drives and whose keys it has, if any.
fn bound_axis(def: &Definition, prop: &str) -> Option<String> {
    if let Some(PropType::Choice(keys)) = def.props.iter().find(|p| p.name == prop).map(|p| &p.ty) {
        let mut bound = BTreeSet::new();
        walk(&def.body, &mut |n| {
            if let Some(b) = n.props.get("style").and_then(|s| serde_json::from_value::<StyleBinding>(s.clone()).ok()) {
                for (axis, e) in &b.axes {
                    if *e == Expr::Prop(prop.to_string()) {
                        bound.insert(axis.clone());
                    }
                }
            }
        });
        // As sets: a sheet's arms may come back in another order (JSON
        // objects read through `serde_json::Value` are sorted), and the
        // axis is declared in the prop's key order ([`declared_axes`]).
        let mut want: Vec<&String> = keys.iter().collect();
        want.sort();
        for (axis, _, arms) in axes(def) {
            let mut have: Vec<&String> = arms.iter().collect();
            have.sort();
            if bound.contains(&axis) && have == want {
                return Some(axis);
            }
        }
    }
    None
}

/// `Badge` + `tone` → `BadgeTone`: the type `component_styles!` makes.
fn axis_type(def: &Definition, axis: &str) -> String {
    format!("{}{}", def.name, names::pascal_case(axis))
}

/// Every axis across `def`'s sheets, merged: name, default, arm keys in
/// first-seen order.
pub(super) fn axes(def: &Definition) -> Vec<(String, String, Vec<String>)> {
    let mut out: Vec<(String, String, Vec<String>)> = Vec::new();
    for (_, sheet) in def.sheets.iter() {
        for (axis, a) in sheet.axes.iter() {
            let i = match out.iter().position(|(n, _, _)| n == axis) {
                Some(i) => i,
                None => {
                    out.push((axis.to_string(), a.default.clone(), Vec::new()));
                    out.len() - 1
                }
            };
            for (arm, _) in a.arms.iter() {
                if !out[i].2.iter().any(|k| k == arm) {
                    out[i].2.push(arm.to_string());
                }
            }
        }
    }
    out
}

/// [`axes`], each in the key order of a choice prop that takes its type,
/// so the axis type lists its keys as the prop declares them.
fn declared_axes(def: &Definition) -> Vec<(String, String, Vec<String>)> {
    let mut out = axes(def);
    for (axis, _, keys) in &mut out {
        let ty = axis_type(def, axis);
        for p in &def.props {
            if let PropType::Choice(prop_keys) = &p.ty {
                if choice_type(def, &p.name) == ty {
                    *keys = prop_keys.clone();
                }
            }
        }
    }
    out
}

/// Visit every node of `list`, depth first.
fn walk(list: &[Node], f: &mut dyn FnMut(&Node)) {
    for n in list {
        f(n);
        for (_, nodes) in &n.slots {
            walk(nodes, f);
        }
        walk(&n.children, f);
        walk(&n.then, f);
        walk(&n.otherwise, f);
        for (_, nodes) in &n.arms {
            walk(nodes, f);
        }
        walk(&n.body, f);
    }
}

/// What a value is expected to be where it's written.
#[derive(Clone, Debug)]
enum Want {
    Any,
    /// A choice by its key, of this Rust type (`BadgeTone::Danger`).
    Choice(String),
    /// A primitive's enum prop: the model holds the variant name.
    Variant(String),
    Int,
}

/// A loop item in scope.
#[derive(Clone, Debug)]
enum ItemTy {
    /// An item of the record list prop `prop`.
    Record(String),
    /// A choice item of this Rust type.
    Choice(String),
    /// A plain value of this Rust type.
    Plain(String),
}

#[derive(Clone, Default)]
struct Sc {
    items: Vec<(String, ItemTy)>,
    /// Inside a handler: its parameters, by position.
    args: usize,
}

impl Sc {
    fn item(&self, name: &str) -> Option<&ItemTy> {
        self.items.iter().rev().find(|(n, _)| n == name).map(|(_, t)| t)
    }
}

struct Gen<'a> {
    def: &'a Definition,
    p: &'a Project<'a>,
    tokens: &'a TokenNames,
    module: String,
    imports: Imports,
    errs: Vec<String>,
    /// Enums and structs the props need, in order.
    items: Vec<String>,
    /// Hand-written fns the handlers call, with their parameter types.
    slot_fns: BTreeMap<String, Vec<String>>,
    /// `ui!` tag → the component path it names, so two can't share a tag.
    tags: BTreeMap<String, String>,
    /// Prop name → its Rust type, without the `Option`.
    props: BTreeMap<String, String>,
    used_actions: BTreeSet<String>,
}

impl Gen<'_> {
    fn err(&mut self, at: &str, message: impl AsRef<str>) {
        self.errs.push(format!("{at}: {}", message.as_ref()));
    }

    fn surface(&self) -> &str {
        &self.p.options.surface
    }

    fn import_surface(&mut self, item: &str) -> String {
        let s = self.surface().to_string();
        self.imports.add(&format!("{s}::{item}"));
        item.to_string()
    }

    fn decl(&self, name: &str) -> Option<&PropDecl> {
        self.def.props.iter().find(|p| p.name == name)
    }

    fn run(&mut self, sources: &[&str]) -> String {
        let def = self.def;
        if !def.state.is_empty() || !def.derived.is_empty() {
            self.err(&def.name, "local state and derived values are pass 2 (declarative signals); pass 1 generates neither");
        }
        if !names::is_ident(&def.name) || !def.name.starts_with(|c: char| c.is_ascii_uppercase()) {
            self.err(&def.name, "a definition's name is a PascalCase identifier");
        }
        self.import_surface("component");
        self.import_surface("ui");
        self.import_surface("Element");

        // Props first: the body reads their types.
        let mut params = Vec::new();
        for p in &def.props {
            if let Some(param) = self.param(p) {
                params.push(param);
            }
        }
        let styles = self.styles();
        let mut body = Vec::new();
        let sc = Sc::default();
        for line in self.nodes(&def.body, 2, &sc) {
            body.push(line);
        }
        for name in &def.uses {
            if !self.used_actions.contains(name) {
                self.err(&def.name, format!("`uses` lists the action `{name}`, which no handler calls; a generated module lists what it calls"));
            }
        }
        let slot_fns: Vec<String> = self.slot_fns.keys().cloned().collect();
        for n in slot_fns {
            let m = self.module.clone();
            self.imports.add(&format!("super::{m}_slots::{n}"));
        }

        let mut out = header(sources);
        out.push('\n');
        for line in self.imports.lines() {
            out.push_str(&line);
            out.push('\n');
        }
        if let Some(styles) = styles {
            out.push('\n');
            out.push_str(&styles);
            out.push('\n');
        }
        for item in &self.items {
            out.push('\n');
            out.push_str(item);
            out.push('\n');
        }
        out.push('\n');
        for line in def.doc.lines() {
            out.push_str(&doc_line("", line));
        }
        out.push_str("#[component(declarative)]\n");
        out.push_str(&format!("pub fn {}(\n", def.name));
        for p in params {
            out.push_str(&p);
        }
        out.push_str(") -> Element {\n    ui! {\n");
        for line in body {
            out.push_str(&line);
            out.push('\n');
        }
        out.push_str("    }\n}\n");
        out
    }

    fn styles(&mut self) -> Option<String> {
        if self.def.sheets.is_empty() {
            return None;
        }
        let vocabulary = match self.p.tokens {
            Some(set) => {
                let m = names::snake_case(&set.name);
                self.imports.add(&format!("super::{m}::{}", set.name));
                Some(set.name.clone())
            }
            None => None,
        };
        let surface = self.surface().to_string();
        let axes = declared_axes(self.def);
        match sheets::component_styles(self.def, &axes, vocabulary.as_deref(), self.tokens, self.p.manifest, &mut self.imports, &surface) {
            Ok(s) => s,
            Err(e) => {
                let at = format!("{}.sheets", self.def.name);
                self.err(&at, e);
                None
            }
        }
    }

    // ---- props ------------------------------------------------------

    fn param(&mut self, p: &PropDecl) -> Option<String> {
        let at = format!("prop `{}`", p.name);
        if !names::is_ident(&p.name) || p.name.starts_with("arg") && p.name[3..].chars().all(|c| c.is_ascii_digit()) {
            self.err(&at, "the name must be a snake_case identifier other than `argN` (handler parameters)");
            return None;
        }
        if p.min.is_some() || p.max.is_some() {
            self.err(&at, "`min`/`max` have no `#[prop]` form, so they wouldn't survive the trip through Rust");
        }
        let inner = self.prop_type(p, &at)?;
        self.props.insert(p.name.clone(), inner.clone());
        let ty = if p.optional {
            if p.ty == PropType::Children {
                self.err(&at, "children are never optional (an empty list is no children)");
                return None;
            }
            format!("Option<{inner}>")
        } else {
            inner.clone()
        };
        let mut attrs: Vec<String> = Vec::new();
        if let Some(d) = &p.default {
            attrs.push(format!("default = {}", self.default_value(p, d, &inner, &at)?));
        } else if !p.optional && p.ty != PropType::Children {
            attrs.push("required".into());
        }
        if let Some(u) = &p.updates {
            if !names::is_ident(u) {
                self.err(&at, format!("`updates` names `{u}`, not an identifier"));
            }
            attrs.push(format!("updates = {u}"));
        }
        if p.label {
            attrs.push("label".into());
        }
        if let PropType::Tone(group) = &p.ty {
            if group != "intent" {
                attrs.push(format!("tone_group = {}", names::string(group)));
            }
        }
        let mut out = String::new();
        for line in p.doc.lines() {
            out.push_str(&doc_line("    ", line));
        }
        let attr = if attrs.is_empty() { String::new() } else { format!("#[prop({})] ", attrs.join(", ")) };
        out.push_str(&format!("    {attr}{}: {ty},\n", p.name));
        Some(out)
    }

    /// A prop's Rust type (without `Option`), generating the enum or
    /// struct it names.
    fn prop_type(&mut self, p: &PropDecl, at: &str) -> Option<String> {
        let owner = format!("{}{}", self.def.name, names::pascal_case(&p.name));
        Some(match &p.ty {
            PropType::Number if p.integer => "i32".into(),
            PropType::Choice(keys) => {
                let ty = choice_type(self.def, &p.name);
                if bound_axis(self.def, &p.name).is_none() {
                    if axes(self.def).iter().any(|(a, _, _)| axis_type(self.def, a) == owner) {
                        self.err(at, format!("its enum `{owner}` would clash with the sheet axis type of that name; bind the prop to the axis or rename one"));
                        return None;
                    }
                    let default = match &p.default {
                        Some(Literal::Choice(k)) => Some(k.as_str()),
                        _ => None,
                    };
                    self.choice_enum(&owner, keys, default, &p.doc, at)?;
                }
                ty
            }
            PropType::Record(_) => {
                self.err(at, "a single record prop: the lowering reads a list of records (`Vec<Item>`) only; use a list");
                return None;
            }
            PropType::List(inner) => match &**inner {
                PropType::Record(fields) => {
                    let ty = format!("{owner}Item");
                    self.record_struct(&ty, fields, at)?;
                    format!("Vec<{ty}>")
                }
                PropType::Choice(keys) => {
                    let ty = format!("{owner}Item");
                    self.choice_enum(&ty, keys, None, "", at)?;
                    format!("Vec<{ty}>")
                }
                other => format!("Vec<{}>", self.value_type(other, &format!("{owner}Item"), at)?),
            },
            PropType::Event(args) => {
                let mut tys = Vec::new();
                for (i, a) in args.iter().enumerate() {
                    tys.push(self.value_type(a, &format!("{owner}Arg{i}"), at)?);
                }
                self.imports.add("std::rc::Rc");
                format!("Rc<dyn Fn({})>", tys.join(", "))
            }
            PropType::Slot => self.import_surface("Element"),
            PropType::Children => format!("Vec<{}>", self.import_surface("Element")),
            other => self.value_type(other, &owner, at)?,
        })
    }

    /// A plain value type: a prop, a list item, a record field, an event
    /// argument. `owner` names a choice enum made for it.
    fn value_type(&mut self, ty: &PropType, owner: &str, at: &str) -> Option<String> {
        Some(match ty {
            PropType::Text => "String".into(),
            PropType::Bool => "bool".into(),
            PropType::Number => "f32".into(),
            PropType::Icon => self.import_surface("IconData"),
            PropType::Image => self.import_surface("ImageSource"),
            PropType::Tone(_) => {
                let t = self.p.options.tone_ref.clone();
                self.imports.add(&t);
                t.rsplit("::").next().unwrap_or(&t).to_string()
            }
            PropType::Choice(keys) => {
                self.choice_enum(owner, keys, None, "", at)?;
                owner.to_string()
            }
            PropType::Token(kind) => {
                self.err(at, format!("a `{kind}` token prop: no Rust type carries a token into a component yet"));
                return None;
            }
            other => {
                self.err(at, format!("`{}` has no Rust form here", type_name(other)));
                return None;
            }
        })
    }

    fn choice_enum(&mut self, ty: &str, keys: &[String], default: Option<&str>, doc: &str, at: &str) -> Option<()> {
        if keys.is_empty() {
            self.err(at, "a choice with no keys");
            return None;
        }
        let mut variants = Vec::new();
        for k in keys {
            match names::variant_of(k) {
                Ok(v) => {
                    let mark = if Some(k.as_str()) == default.or(keys.first().map(String::as_str)) { "    #[default]\n" } else { "" };
                    variants.push(format!("{mark}    {v},"));
                }
                Err(e) => {
                    self.err(at, e);
                    return None;
                }
            }
        }
        self.import_surface("PropControl");
        let mut out = String::new();
        if doc.is_empty() {
            out.push_str(&format!("/// The keys of [`{}`]'s choice.\n", self.def.name));
        } else {
            for line in doc.lines() {
                out.push_str(&doc_line("", line));
            }
        }
        out.push_str(&format!(
            "#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PropControl)]\npub enum {ty} {{\n{}\n}}",
            variants.join("\n")
        ));
        self.items.push(out);
        Some(())
    }

    fn record_struct(&mut self, ty: &str, fields: &BTreeMap<String, PropType>, at: &str) -> Option<()> {
        let mut lines = Vec::new();
        for (name, fty) in fields {
            if !names::is_ident(name) {
                self.err(at, format!("the record field `{name}` is not an identifier"));
                return None;
            }
            let owner = format!("{ty}{}", names::pascal_case(name));
            let t = match fty {
                PropType::List(inner) => format!("Vec<{}>", self.value_type(inner, &owner, at)?),
                other => self.value_type(other, &owner, at)?,
            };
            lines.push(format!("    pub {name}: {t},"));
        }
        self.import_surface("IdealystSchema");
        self.items.push(format!(
            "/// One item of [`{}`]'s list.\n#[derive(Clone, Debug, PartialEq, IdealystSchema)]\npub struct {ty} {{\n{}\n}}",
            self.def.name,
            lines.join("\n")
        ));
        Some(())
    }

    fn default_value(&mut self, p: &PropDecl, d: &Literal, ty: &str, at: &str) -> Option<String> {
        let out = match (&p.ty, d) {
            (PropType::Text, Literal::Text(s)) => names::string(s),
            (PropType::Bool, Literal::Bool(b)) => b.to_string(),
            (PropType::Number, Literal::Number(n)) => number(n.as_f64().unwrap_or(0.0), p.integer),
            (PropType::Choice(_), Literal::Choice(k)) => self.choice(ty, k, at)?,
            (PropType::Tone(_), Literal::Tone(t)) => self.tone(t, at)?,
            (PropType::Icon, Literal::Icon(n)) => self.icon(n, at)?,
            (PropType::List(_), Literal::List(items)) if items.is_empty() => "vec![]".into(),
            _ => {
                self.err(at, format!("the default `{}` has no `#[prop(default = …)]` spelling that reads back", serde_json::to_string(d).unwrap_or_default()));
                return None;
            }
        };
        Some(out)
    }

    fn choice(&mut self, ty: &str, key: &str, at: &str) -> Option<String> {
        match names::variant_of(key) {
            Ok(v) => Some(format!("{ty}::{v}")),
            Err(e) => {
                self.err(at, e);
                None
            }
        }
    }

    fn tone(&mut self, t: &str, at: &str) -> Option<String> {
        let v = match names::variant_of(t) {
            Ok(v) => v,
            Err(e) => {
                self.err(at, e);
                return None;
            }
        };
        let m = self.p.options.tone_module.clone();
        self.imports.add(&m);
        let last = m.rsplit("::").next().unwrap_or(&m).to_string();
        if last != "tone" {
            self.err(at, format!("the tone module `{m}` must be named `tone`: the lowering reads `tone::{v}`"));
        }
        Some(format!("tone::{v}"))
    }

    fn icon(&mut self, n: &str, at: &str) -> Option<String> {
        match names::icon_const(n) {
            Ok(c) => Some(c),
            Err(e) => {
                self.err(at, e);
                None
            }
        }
    }

    // ---- body -------------------------------------------------------

    fn nodes(&mut self, list: &[Node], ind: usize, sc: &Sc) -> Vec<String> {
        let mut out = Vec::new();
        for n in list {
            out.extend(self.node(n, ind, sc));
        }
        out
    }

    fn node(&mut self, n: &Node, ind: usize, sc: &Sc) -> Vec<String> {
        let pad = "    ".repeat(ind);
        let at = format!("node `{}`", n.id);
        let Some(kind) = n.kind() else {
            self.err(&at, "a node is exactly one of `c`, `slot`, `if`, `match` or `for`");
            return Vec::new();
        };
        match kind {
            NodeKind::Primitive(tag) => self.primitive(n, tag, ind, sc, &at),
            NodeKind::Component(c) => {
                let name = c.strip_prefix("app::").unwrap_or(c);
                self.component(n, name, None, ind, sc, &at)
            }
            NodeKind::Native(path) => {
                let name = path.rsplit("::").next().unwrap_or(path);
                self.component(n, name, Some(path), ind, sc, &at)
            }
            NodeKind::Slot(s) => {
                let ok = matches!(self.decl(s).map(|d| &d.ty), Some(PropType::Slot | PropType::Children));
                if !ok {
                    self.err(&at, format!("places `{s}`, which is not a slot or children prop"));
                } else if sc.item(s).is_some() {
                    self.err(&at, format!("places the slot `{s}` inside a loop whose item has that name"));
                }
                vec![format!("{pad}{s}")]
            }
            NodeKind::If => {
                let cond = n.cond.as_ref().expect("an if node");
                let head = match cond {
                    Expr::IsSet(inner) => match &**inner {
                        Expr::Prop(p) if self.decl(p).is_some_and(|d| d.optional) && sc.item(p).is_none() => {
                            format!("if let Some({p}) = {p}")
                        }
                        other => format!("if let Some(_) = {}", self.expr(other, &Want::Any, sc, &at)),
                    },
                    other => format!("if {}", self.expr(other, &Want::Any, sc, &at)),
                };
                let mut out = vec![format!("{pad}{head} {{")];
                out.extend(self.nodes(&n.then, ind + 1, sc));
                if n.otherwise.is_empty() {
                    out.push(format!("{pad}}}"));
                } else {
                    out.push(format!("{pad}}} else {{"));
                    out.extend(self.nodes(&n.otherwise, ind + 1, sc));
                    out.push(format!("{pad}}}"));
                }
                out
            }
            NodeKind::Match => {
                let scrut = n.scrutinee.as_ref().expect("a match node");
                let Some((ty, keys)) = self.choice_of(scrut, sc) else {
                    self.err(&at, "matches a value that isn't a choice prop or a loop item's choice field");
                    return Vec::new();
                };
                let mut out = vec![format!("{pad}match {} {{", self.expr(scrut, &Want::Any, sc, &at))];
                let mut covered = 0;
                for (key, body) in n.arms.iter().filter(|(k, _)| *k != "_") {
                    if !keys.contains(key) {
                        self.err(&at, format!("the arm `{key}` is not one of the choice's keys"));
                        continue;
                    }
                    covered += 1;
                    let Some(pat) = self.choice(&ty, key, &at) else { continue };
                    out.push(format!("{pad}    {pat} => {{"));
                    out.extend(self.nodes(body, ind + 2, sc));
                    out.push(format!("{pad}    }}"));
                }
                match n.arms.get("_") {
                    Some(body) => {
                        out.push(format!("{pad}    _ => {{"));
                        out.extend(self.nodes(body, ind + 2, sc));
                        out.push(format!("{pad}    }}"));
                    }
                    // Rust wants every key; the lowering reads this back
                    // as an empty `_` arm, which is no arm.
                    None if covered < keys.len() => out.push(format!("{pad}    _ => {{}}")),
                    None => {}
                }
                out.push(format!("{pad}}}"));
                out
            }
            NodeKind::For => {
                let each = n.each.as_ref().expect("a for node");
                let Some(item) = n.item.clone() else {
                    self.err(&at, "a `for` names its item with `as`");
                    return Vec::new();
                };
                if !names::is_ident(&item) || self.decl(&item).is_some() {
                    self.err(&at, format!("the item name `{item}` must be an identifier that isn't a prop"));
                }
                let item_ty = match each {
                    Expr::Prop(p) => match self.decl(p).map(|d| d.ty.clone()) {
                        Some(PropType::List(inner)) => match *inner {
                            PropType::Record(_) => ItemTy::Record(p.clone()),
                            PropType::Choice(_) => ItemTy::Choice(format!("{}{}Item", self.def.name, names::pascal_case(p))),
                            _ => ItemTy::Plain(self.props.get(p).map(|t| t.trim_start_matches("Vec<").trim_end_matches('>').to_string()).unwrap_or_default()),
                        },
                        _ => {
                            self.err(&at, format!("iterates `{p}`, which is not a list prop"));
                            ItemTy::Plain(String::new())
                        }
                    },
                    _ => {
                        self.err(&at, "iterates something other than a list prop");
                        ItemTy::Plain(String::new())
                    }
                };
                let each_s = self.expr(each, &Want::Any, sc, &at);
                let mut inner = sc.clone();
                inner.items.push((item.clone(), item_ty));
                let key = n.key.as_ref().map(|k| format!(", key = {}", self.expr(k, &Want::Any, &inner, &at))).unwrap_or_default();
                let mut out = vec![format!("{pad}for {item} in {each_s}{key} {{")];
                out.extend(self.nodes(&n.body, ind + 1, &inner));
                out.push(format!("{pad}}}"));
                out
            }
        }
    }

    fn primitive(&mut self, n: &Node, tag: &str, ind: usize, sc: &Sc, at: &str) -> Vec<String> {
        let pad = "    ".repeat(ind);
        let m = self.p.manifest;
        let Some(prim) = m.primitive(tag) else {
            self.err(at, format!("`{tag}` is not a primitive"));
            return Vec::new();
        };
        if let Some(why) = &prim.refused {
            self.err(at, format!("`{tag}` can't be placed: {why}"));
        }
        if !n.slots.is_empty() || !n.restyle.is_empty() {
            self.err(at, "a primitive has no slots or restyles");
        }
        let mut props = Vec::new();
        let mut content = None;
        for (name, v) in &n.props {
            let pat = format!("{at}.{name}");
            if tag == "text" && name == "content" {
                content = Some(self.content(v, sc, &pat));
                continue;
            }
            let Some(prop) = prim.prop(name).or_else(|| m.common_props.iter().find(|c| c.name == *name)) else {
                self.err(&pat, format!("`{tag}` has no prop `{name}`"));
                continue;
            };
            let s = match &prop.kind {
                PropKind::Style => self.binding(v, sc, &pat),
                PropKind::Event { args } => self.handler(v, Some(args.len()), sc, &pat),
                kind => {
                    let want = match kind {
                        PropKind::Choice { of } => Want::Variant(of.clone()),
                        PropKind::Number { integer: true } => Want::Int,
                        _ => Want::Any,
                    };
                    match Expr::parse(v) {
                        Ok(e) => {
                            if matches!(e, Expr::Lit(_)) && !matches!(kind, PropKind::Text | PropKind::Bool | PropKind::Number { .. } | PropKind::Choice { .. } | PropKind::Icon) {
                                self.err(&pat, format!("a literal for a `{}` prop has no Rust spelling the lowering reads back", prop.rust_type));
                                continue;
                            }
                            self.expr(&e, &want, sc, &pat)
                        }
                        Err(e) => {
                            self.err(&pat, e);
                            continue;
                        }
                    }
                }
            };
            props.push(format!("{name} = {s}"));
        }
        let head = if props.is_empty() { tag.to_string() } else { format!("{tag}({})", props.join(", ")) };
        if let Some(c) = content {
            return vec![format!("{pad}{head} {{ {c} }}")];
        }
        if n.children.is_empty() {
            return vec![if props.is_empty() { format!("{pad}{tag} {{}}") } else { format!("{pad}{head}") }];
        }
        let mut out = vec![format!("{pad}{head} {{")];
        out.extend(self.nodes(&n.children, ind + 1, sc));
        out.push(format!("{pad}}}"));
        out
    }

    /// `text`'s one child: a literal, an f-string or a value.
    fn content(&mut self, v: &Json, sc: &Sc, at: &str) -> String {
        let e = match Expr::parse(v) {
            Ok(e) => e,
            Err(e) => {
                self.err(at, e);
                return String::new();
            }
        };
        match &e {
            Expr::Lit(Literal::Text(s)) => names::text_literal(s),
            Expr::Template(parts) => {
                let mut s = String::new();
                for part in parts {
                    match part {
                        TemplatePart::Text(t) => s.push_str(&t.replace('{', "{{").replace('}', "}}")),
                        TemplatePart::Expr(Expr::Prop(p)) if sc.item(p).is_none() => s.push_str(&format!("{{{p}}}")),
                        TemplatePart::Expr(Expr::Item { name, field: None }) => s.push_str(&format!("{{{name}}}")),
                        // G-3: `{tab.label}`, which the lowering reads back as
                        // the field. `ui!` itself refuses a field hole today
                        // (identifier holes only), so this spelling round-trips
                        // but doesn't compile; definition modules don't compile
                        // yet anyway (G-12).
                        TemplatePart::Expr(Expr::Item { name, field: Some(f) }) if names::is_ident(f) => {
                            s.push_str(&format!("{{{name}.{f}}}"))
                        }
                        TemplatePart::Expr(other) => {
                            self.err(
                                at,
                                format!(
                                    "a template hole `{}`: an f-string hole names a prop, a loop item or an item's field",
                                    other.to_json()
                                ),
                            );
                        }
                    }
                }
                names::string(&s)
            }
            Expr::Select(..) => format!("({})", self.expr(&e, &Want::Any, sc, at)),
            other => self.expr(other, &Want::Any, sc, at),
        }
    }

    fn component(&mut self, n: &Node, name: &str, native: Option<&str>, ind: usize, sc: &Sc, at: &str) -> Vec<String> {
        let pad = "    ".repeat(ind);
        let path = match native {
            Some(p) => self.p.options.natives.get(p).cloned().unwrap_or_else(|| p.to_string()),
            None => {
                if !self.p.definitions.contains_key(name) {
                    self.err(at, format!("places `{name}`, which is not one of the project's definitions"));
                    return Vec::new();
                }
                format!("super::{}::{name}", names::snake_case(name))
            }
        };
        let tag = path.rsplit("::").next().unwrap_or(&path).to_string();
        match self.tags.get(&tag) {
            Some(other) if *other != path => {
                self.err(at, format!("`{path}` and `{other}` would both be `{tag}` in `ui!`"));
                return Vec::new();
            }
            _ => {
                self.tags.insert(tag.clone(), path.clone());
            }
        }
        if path != format!("super::{}::{}", self.module, self.def.name) {
            self.imports.add(&path);
        }
        if !n.restyle.is_empty() {
            self.err(at, "a per-instance restyle: the lowering has no form for `styles = …` yet");
        }
        let target: Option<&Definition> = if native.is_none() { self.p.definitions.get(name).copied() } else { None };
        let mut props = Vec::new();
        for (pname, v) in &n.props {
            let pat = format!("{at}.{pname}");
            let decl = target.and_then(|d| d.props.iter().find(|p| p.name == *pname));
            if target.is_some() && decl.is_none() {
                self.err(&pat, format!("`{name}` has no prop `{pname}`"));
                continue;
            }
            let s = match decl.map(|d| &d.ty) {
                Some(PropType::Event(args)) => self.handler(v, Some(args.len()), sc, &pat),
                None if pname.starts_with("on_") => self.handler(v, None, sc, &pat),
                ty => {
                    let want = match (ty, target) {
                        (Some(PropType::Choice(_)), Some(d)) => {
                            let t = choice_type(d, pname);
                            if d.name != self.def.name {
                                self.imports.add(&format!("super::{}::{t}", names::snake_case(&d.name)));
                            }
                            Want::Choice(t)
                        }
                        (Some(PropType::Number), Some(d)) if d.props.iter().any(|p| p.name == *pname && p.integer) => Want::Int,
                        _ => Want::Any,
                    };
                    match Expr::parse(v) {
                        Ok(e) => self.expr(&e, &want, sc, &pat),
                        Err(e) => {
                            self.err(&pat, e);
                            continue;
                        }
                    }
                }
            };
            props.push(format!("{pname} = {s}"));
        }
        let mut lines_after = Vec::new();
        for (slot, nodes) in &n.slots {
            if let Some(d) = target {
                if !d.props.iter().any(|p| p.name == *slot && p.ty == PropType::Slot) {
                    self.err(at, format!("`{name}` has no slot `{slot}`"));
                }
            }
            let mut fill = vec![format!("{pad}    {slot} = ui! {{")];
            fill.extend(self.nodes(nodes, ind + 2, sc));
            fill.push(format!("{pad}    }},"));
            lines_after.push(fill);
        }
        let mut out = Vec::new();
        if lines_after.is_empty() {
            let head = if props.is_empty() { tag.clone() } else { format!("{tag}({})", props.join(", ")) };
            if n.children.is_empty() {
                out.push(if props.is_empty() { format!("{pad}{tag}()") } else { format!("{pad}{head}") });
                return out;
            }
            out.push(format!("{pad}{head} {{"));
        } else {
            out.push(format!("{pad}{tag}("));
            for p in &props {
                out.push(format!("{pad}    {p},"));
            }
            for fill in lines_after {
                out.extend(fill);
            }
            out.push(if n.children.is_empty() { format!("{pad})") } else { format!("{pad}) {{") });
            if n.children.is_empty() {
                return out;
            }
        }
        out.extend(self.nodes(&n.children, ind + 1, sc));
        out.push(format!("{pad}}}"));
        out
    }

    /// `style = BadgeStyles::root().set(tone)`, or `.active(a == b)`.
    fn binding(&mut self, v: &Json, sc: &Sc, at: &str) -> String {
        let b: StyleBinding = match serde_json::from_value(v.clone()) {
            Ok(b) => b,
            Err(e) => {
                self.err(at, format!("a style binding is {{\"sheet\", \"axes\"}}: {e}"));
                return String::new();
            }
        };
        if !self.def.sheets.contains_key(&b.sheet) {
            self.err(at, format!("binds `{}`, which is not one of this definition's sheets; a binding names its own component's sheets", b.sheet));
            return String::new();
        }
        let all = axes(self.def);
        let mut s = format!("{}Styles::{}()", self.def.name, b.sheet);
        for (axis, e) in &b.axes {
            if !all.iter().any(|(a, _, _)| a == axis) {
                self.err(at, format!("binds the axis `{axis}`, which no sheet has"));
                continue;
            }
            let ty = axis_type(self.def, axis);
            let v = self.expr(e, &Want::Choice(ty.clone()), sc, at);
            // `.set(v)` is `SlotStyle`'s setter; the lowering reads the axis
            // from `v`'s type, so it takes only a value of the axis type.
            // Any other value (a bool, a comparison) names the axis.
            if self.typed_as(e, &ty, sc) {
                s.push_str(&format!(".set({v})"));
            } else {
                s.push_str(&format!(".{axis}({v})"));
            }
        }
        s
    }

    // ---- handlers ---------------------------------------------------

    /// An event prop's value. `arity` is the event's argument count when
    /// known.
    fn handler(&mut self, v: &Json, arity: Option<usize>, sc: &Sc, at: &str) -> String {
        let list = match Action::parse_list(v) {
            Ok(l) => l,
            Err(e) => {
                self.err(at, e);
                return String::new();
            }
        };
        if list.len() > 1 {
            self.err(at, "more than one action: a handler is one call, so split the work into a registered action or a hand-written fn");
            return String::new();
        }
        let used = list.first().map(max_arg).unwrap_or(0);
        let n = match arity {
            Some(a) if used > a => {
                self.err(at, format!("reads argument {} of an event that has {a}", used - 1));
                return String::new();
            }
            Some(a) => a,
            None => used,
        };
        let Some(action) = list.first() else {
            return format!("{} {{}}", params(n, 0));
        };
        // An event passed straight through: `on_click = on_remove`.
        if let Action::Emit { event, args } = action {
            if let Some(PropType::Event(own)) = self.decl(event).map(|d| &d.ty) {
                let through = args.len() == own.len() && args.iter().enumerate().all(|(i, a)| *a == Expr::Arg(i));
                if through && arity.is_none_or(|a| a == own.len()) {
                    return event.clone();
                }
            }
        }
        let inner = Sc { args: n, ..sc.clone() };
        let call = match action {
            Action::Emit { event, args } => {
                if !matches!(self.decl(event).map(|d| &d.ty), Some(PropType::Event(_))) {
                    self.err(at, format!("emits `{event}`, which is not an event prop of `{}`", self.def.name));
                    return String::new();
                }
                format!("{event}({})", self.args(args, &inner, at))
            }
            Action::Navigate(route) => {
                self.slot_fns.insert("navigate".into(), vec!["&str".into()]);
                format!("navigate({})", names::string(route))
            }
            Action::OpenUrl(e) => {
                self.import_surface("open_url");
                format!("open_url({})", self.expr(e, &Want::Any, &inner, at))
            }
            Action::Registered { name, args } => {
                let segs: Vec<&str> = name.split('.').collect();
                if segs.len() < 2 || !segs.iter().all(|s| names::is_ident(s)) {
                    self.err(at, format!("the action `{name}`: an action's name is `<area>.<name>`, identifiers joined by `.`"));
                    return String::new();
                }
                self.used_actions.insert(name.clone());
                self.imports.add("crate::action");
                format!("action::{}({})", segs.join("::"), self.args(args, &inner, at))
            }
            Action::SlotFn { name, args } => {
                let reserved = ["navigate", "open_url", "action"];
                if !names::is_ident(name) || reserved.contains(&name.as_str()) || self.decl(name).is_some() {
                    self.err(at, format!("the hand-written fn `{name}` must be an identifier that isn't a prop, `navigate`, `open_url` or `action`"));
                    return String::new();
                }
                let mut tys = Vec::new();
                for (i, a) in args.iter().enumerate() {
                    match self.rust_type(a, &inner) {
                        Some(t) => tys.push(t),
                        None => self.err(at, format!("can't tell the Rust type of `{name}`'s argument {i}, for its stub")),
                    }
                }
                if let Some(prev) = self.slot_fns.get(name) {
                    if *prev != tys {
                        self.err(at, format!("`{name}` is called with different argument types in two places"));
                    }
                }
                self.slot_fns.insert(name.clone(), tys);
                format!("{name}({})", self.args(args, &inner, at))
            }
            Action::Reserved { form, .. } => {
                self.err(at, format!("the `{form}` action is pass 2 (declarative signals)"));
                return String::new();
            }
        };
        format!("{} {call}", params(n, used))
    }

    fn args(&mut self, args: &[Expr], sc: &Sc, at: &str) -> String {
        args.iter().map(|a| self.expr(a, &Want::Any, sc, at)).collect::<Vec<_>>().join(", ")
    }

    // ---- expressions ------------------------------------------------

    /// The choice type and keys `e` has, when it's a choice.
    fn choice_of(&self, e: &Expr, sc: &Sc) -> Option<(String, Vec<String>)> {
        match e {
            Expr::Prop(p) if sc.item(p).is_none() => match &self.decl(p)?.ty {
                PropType::Choice(keys) => Some((choice_type(self.def, p), keys.clone())),
                _ => None,
            },
            Expr::Item { name, field } => match (sc.item(name)?, field) {
                (ItemTy::Choice(ty), None) => {
                    let prop = self.def.props.iter().find(|p| format!("{}{}Item", self.def.name, names::pascal_case(&p.name)) == *ty)?;
                    match &prop.ty {
                        PropType::List(inner) => match &**inner {
                            PropType::Choice(keys) => Some((ty.clone(), keys.clone())),
                            _ => None,
                        },
                        _ => None,
                    }
                }
                (ItemTy::Record(prop), Some(f)) => match &self.decl(prop)?.ty {
                    PropType::List(inner) => match &**inner {
                        PropType::Record(fields) => match fields.get(f)? {
                            PropType::Choice(keys) => Some((
                                format!("{}{}Item{}", self.def.name, names::pascal_case(prop), names::pascal_case(f)),
                                keys.clone(),
                            )),
                            _ => None,
                        },
                        _ => None,
                    },
                    _ => None,
                },
                _ => None,
            },
            Expr::Select(_, a, b) => self.choice_of(a, sc).or_else(|| self.choice_of(b, sc)),
            _ => None,
        }
    }

    /// Whether `e` has the Rust type `ty` as the lowering can tell (a
    /// choice literal, a prop declared with it, a select of those).
    fn typed_as(&self, e: &Expr, ty: &str, sc: &Sc) -> bool {
        match e {
            Expr::Lit(Literal::Choice(_)) => true,
            Expr::Prop(p) => {
                sc.item(p).is_none() && self.props.get(p).map(String::as_str) == Some(ty) && !self.decl(p).is_some_and(|d| d.optional)
            }
            Expr::Select(_, a, b) => self.typed_as(a, ty, sc) && self.typed_as(b, ty, sc),
            _ => false,
        }
    }

    /// `e`'s Rust type, for a hand-written fn's stub.
    fn rust_type(&self, e: &Expr, sc: &Sc) -> Option<String> {
        Some(match e {
            Expr::Lit(Literal::Text(_)) | Expr::Template(_) => "String".into(),
            Expr::Lit(Literal::Number(_)) => "f32".into(),
            Expr::Lit(Literal::Bool(_)) => "bool".into(),
            Expr::Prop(p) => {
                let t = self.props.get(p)?.clone();
                if self.decl(p)?.optional {
                    format!("Option<{t}>")
                } else {
                    t
                }
            }
            Expr::Item { name, field } => match (sc.item(name)?, field) {
                (ItemTy::Choice(t), None) | (ItemTy::Plain(t), None) => t.clone(),
                (ItemTy::Record(prop), None) => format!("{}{}Item", self.def.name, names::pascal_case(prop)),
                (ItemTy::Record(prop), Some(f)) => match &self.decl(prop)?.ty {
                    PropType::List(inner) => match &**inner {
                        PropType::Record(fields) => match fields.get(f)? {
                            PropType::Text => "String".into(),
                            PropType::Bool => "bool".into(),
                            PropType::Number => "f32".into(),
                            PropType::Choice(_) => format!("{}{}Item{}", self.def.name, names::pascal_case(prop), names::pascal_case(f)),
                            _ => return None,
                        },
                        _ => return None,
                    },
                    _ => return None,
                },
                _ => return None,
            },
            Expr::Not(_) | Expr::And(_) | Expr::Or(_) | Expr::Eq(..) | Expr::Ne(..) | Expr::IsSet(_) | Expr::IsEmpty(_) => "bool".into(),
            Expr::Select(_, a, _) => self.rust_type(a, sc)?,
            _ => return None,
        })
    }

    fn expr(&mut self, e: &Expr, want: &Want, sc: &Sc, at: &str) -> String {
        match e {
            Expr::Lit(l) => self.literal(l, want, at),
            Expr::Prop(p) => {
                if self.decl(p).is_none() {
                    self.err(at, format!("reads `{p}`, which is not a prop"));
                } else if sc.item(p).is_some() {
                    self.err(at, format!("reads the prop `{p}` inside a loop whose item has that name"));
                }
                p.clone()
            }
            Expr::Item { name, field } => {
                if sc.item(name).is_none() {
                    self.err(at, format!("reads the loop item `{name}` outside its loop"));
                }
                match field {
                    Some(f) if names::is_ident(f) => format!("{name}.{f}"),
                    Some(f) => {
                        self.err(at, format!("the field `{f}` is not an identifier"));
                        name.clone()
                    }
                    None => name.clone(),
                }
            }
            Expr::Arg(i) => {
                if *i >= sc.args {
                    self.err(at, format!("reads argument {i} outside a handler that has it"));
                }
                format!("arg{i}")
            }
            Expr::Template(_) => {
                self.err(at, "a template outside `text`: f-strings are `text` content only");
                String::new()
            }
            Expr::Not(inner) => match &**inner {
                Expr::IsSet(x) => format!("{}.is_none()", self.atom(x, &Want::Any, sc, at)),
                other => format!("!{}", self.atom(other, &Want::Any, sc, at)),
            },
            Expr::And(xs) | Expr::Or(xs) => {
                let op = if matches!(e, Expr::And(_)) { " && " } else { " || " };
                if xs.len() < 2 {
                    self.err(at, "an `and`/`or` of fewer than two values");
                }
                xs.iter().map(|x| self.atom(x, &Want::Any, sc, at)).collect::<Vec<_>>().join(op)
            }
            Expr::Eq(a, b) | Expr::Ne(a, b) => {
                let op = if matches!(e, Expr::Eq(..)) { " == " } else { " != " };
                let ty = self.choice_of(a, sc).or_else(|| self.choice_of(b, sc)).map(|(t, _)| t);
                let want = match ty {
                    Some(t) => Want::Choice(t),
                    None => Want::Any,
                };
                format!("{}{op}{}", self.atom(a, &want, sc, at), self.atom(b, &want, sc, at))
            }
            Expr::IsSet(x) => format!("{}.is_some()", self.atom(x, &Want::Any, sc, at)),
            Expr::IsEmpty(x) => format!("{}.is_empty()", self.atom(x, &Want::Any, sc, at)),
            Expr::Select(c, a, b) => {
                let want = match want {
                    Want::Any => self.choice_of(e, sc).map(|(t, _)| Want::Choice(t)).unwrap_or(Want::Any),
                    w => w.clone(),
                };
                format!(
                    "if {} {{ {} }} else {{ {} }}",
                    self.expr(c, &Want::Any, sc, at),
                    self.expr(a, &want, sc, at),
                    self.expr(b, &want, sc, at)
                )
            }
            Expr::State(_) | Expr::Derived(_) | Expr::Op { .. } => {
                self.err(at, format!("`{}` is pass 2 (declarative signals)", e.to_json()));
                String::new()
            }
        }
    }

    /// `e` where an operand goes: compound forms in parens.
    fn atom(&mut self, e: &Expr, want: &Want, sc: &Sc, at: &str) -> String {
        let s = self.expr(e, want, sc, at);
        match e {
            Expr::And(_) | Expr::Or(_) | Expr::Eq(..) | Expr::Ne(..) | Expr::Select(..) | Expr::Not(_) => format!("({s})"),
            _ => s,
        }
    }

    fn literal(&mut self, l: &Literal, want: &Want, at: &str) -> String {
        match l {
            Literal::Text(s) => names::string(s),
            Literal::Number(n) => number(n.as_f64().unwrap_or(0.0), matches!(want, Want::Int)),
            Literal::Bool(b) => b.to_string(),
            Literal::Choice(k) => match want {
                Want::Choice(ty) => self.choice(ty, k, at).unwrap_or_default(),
                Want::Variant(ty) => {
                    if !names::is_ident(k) || !k.starts_with(|c: char| c.is_ascii_uppercase()) {
                        self.err(at, format!("`{k}` is not a variant of `{ty}`"));
                    }
                    let ty = self.import_surface(ty);
                    format!("{ty}::{k}")
                }
                _ => {
                    self.err(at, format!("the choice `{k}` has no Rust type to spell it with here (a native component's prop, or a comparison with no choice prop)"));
                    String::new()
                }
            },
            Literal::Tone(t) => self.tone(t, at).unwrap_or_default(),
            Literal::Icon(n) => self.icon(n, at).unwrap_or_default(),
            other => {
                self.err(
                    at,
                    format!("the literal `{}` in the body: the lowering has no Rust spelling for it", serde_json::to_string(other).unwrap_or_default()),
                );
                String::new()
            }
        }
    }

    // ---- the slot module --------------------------------------------

    fn slots_file(&self) -> File {
        let mut out = format!(
            "//! Hand-written functions [`super::{m}`] calls. design-mcp writes this file once, as stubs, and never again: it's yours.\n\n#[allow(unused_imports)]\nuse super::{m}::*;\n",
            m = self.module
        );
        for (name, tys) in &self.slot_fns {
            let params: Vec<String> = tys.iter().enumerate().map(|(i, t)| format!("_arg{i}: {t}")).collect();
            let doc = if name == "navigate" {
                "/// Go to the app route with this id (`\"back\"` goes back).".to_string()
            } else {
                format!("/// Called by [`super::{}::{}`].", self.module, self.def.name)
            };
            out.push_str(&format!("\n{doc}\npub fn {name}({}) {{\n    todo!(\"{name}\")\n}}\n", params.join(", ")));
        }
        File { path: format!("{}_slots.rs", self.module), text: out }
    }
}

/// `move |arg0, _|`: `n` parameters, the first `used` read by name.
fn params(n: usize, used: usize) -> String {
    let ps: Vec<String> = (0..n).map(|i| if i < used { format!("arg{i}") } else { "_".into() }).collect();
    format!("move |{}|", ps.join(", "))
}

/// One more than the highest argument index `a` reads.
fn max_arg(a: &Action) -> usize {
    let mut max = 0;
    let mut see = |e: &Expr| {
        e.walk(&mut |x| {
            if let Expr::Arg(i) = x {
                max = max.max(i + 1);
            }
        })
    };
    match a {
        Action::Emit { args, .. } | Action::Registered { args, .. } | Action::SlotFn { args, .. } => args.iter().for_each(&mut see),
        Action::OpenUrl(e) => see(e),
        Action::Navigate(_) | Action::Reserved { .. } => {}
    }
    max
}

fn number(n: f64, integer: bool) -> String {
    if integer && n.fract() == 0.0 {
        format!("{}", n as i64)
    } else {
        names::float(n)
    }
}

fn doc_line(pad: &str, line: &str) -> String {
    if line.is_empty() {
        format!("{pad}///\n")
    } else {
        format!("{pad}/// {line}\n")
    }
}

fn type_name(t: &PropType) -> String {
    serde_json::to_string(t).unwrap_or_else(|_| format!("{t:?}"))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use design_model::v3::Definition;

    use super::super::{Options, Project};
    use super::generate_definition;

    fn generate(json: &str) -> Result<String, String> {
        let m = design_manifest::generate();
        let def = Definition::load(json).unwrap();
        let p = Project {
            manifest: &m,
            tokens: None,
            themes: &[],
            definitions: BTreeMap::from([(def.name.clone(), &def)]),
            options: Options::default(),
        };
        generate_definition(&def, &p, &["x.component.json"]).map(|f| f.module.text)
    }

    fn refused(json: &str, why: &str) {
        let e = generate(json).expect_err("refused");
        assert!(e.contains(why), "{e}");
    }

    /// G-3: a template hole that reads a loop item's field is written as
    /// `{item.field}` in the f-string, which the lowering reads back.
    #[test]
    fn g3_a_template_field_hole_is_written_in_the_f_string() {
        let text = generate(
            r#"{"format":3,"kind":"component","name":"A","props":[
                {"name":"tabs","type":{"list":{"record":{"id":"text","label":"text"}}},"default":{"list":[]}}],"body":[
                {"id":"e","for":{"prop":"tabs"},"as":"tab","key":{"item":"tab","field":"id"},"body":[
                  {"id":"t","c":"text","props":{"content":{"template":["Tab {", {"item":"tab","field":"label"}, "}"]}}}]}]}"#,
        )
        .unwrap();
        assert!(text.contains(r#"text { "Tab {{{tab.label}}}" }"#), "{text}");
    }

    /// What has no Rust spelling the lowering reads back is refused by
    /// name, never written in a form that comes back different.
    #[test]
    fn values_with_no_rust_spelling_are_refused() {
        refused(
            r#"{"format":3,"kind":"component","name":"A","props":[{"name":"c","type":{"token":"color"}}],"body":[]}"#,
            "no Rust type carries a token",
        );
        refused(
            r#"{"format":3,"kind":"component","name":"A","props":[{"name":"r","type":{"record":{"x":"text"}}}],"body":[]}"#,
            "a single record prop",
        );
        refused(
            r#"{"format":3,"kind":"component","name":"A","props":[{"name":"n","type":"number","min":0}],"body":[]}"#,
            "`min`/`max`",
        );
        refused(
            r#"{"format":3,"kind":"component","name":"A","props":[],"body":[
                {"id":"t","c":"text","props":{"content":{"template":[{"not":{"prop":"x"}}]}}}]}"#,
            "an f-string hole names a prop, a loop item or an item's field",
        );
        refused(
            r#"{"format":3,"kind":"component","name":"A","props":[],"body":[
                {"id":"b","c":"x::Button","native":true,"props":{"size":{"choice":"md"}}}]}"#,
            "has no Rust type to spell it with",
        );
        refused(
            r#"{"format":3,"kind":"component","name":"A","props":[],"body":[
                {"id":"p","c":"pressable","props":{"on_click":[{"navigate":"a"},{"navigate":"b"}]}}]}"#,
            "more than one action",
        );
    }

    /// A sheet that reads a `{tone}` template has no compilable
    /// `component_styles!` form yet, so it isn't generated.
    #[test]
    fn a_tone_template_in_a_sheet_is_refused() {
        refused(
            r#"{"format":3,"kind":"component","name":"A","props":[],
                "sheets":{"root":{"base":{"background":{"token":"intent-{tone}-solid-bg"}}}},
                "body":[{"id":"r","c":"view","props":{"style":{"sheet":"root"}}}]}"#,
            "tone templates need a sheet form",
        );
    }

    #[test]
    fn a_choice_prop_bound_to_an_axis_takes_the_axis_type() {
        let text = generate(
            r#"{"format":3,"kind":"component","name":"Chip","props":[
                {"name":"tone","type":{"choice":["plain","loud"]},"default":{"choice":"plain"}},
                {"name":"size","type":{"choice":["sm","md"]},"default":{"choice":"md"}}],
                "sheets":{"root":{"axes":{"tone":{"default":"plain","arms":{"plain":{},"loud":{"opacity":{"number":1}}}}}}},
                "body":[{"id":"r","c":"view","props":{"style":{"sheet":"root","axes":{"tone":{"prop":"tone"}}}}}]}"#,
        )
        .unwrap();
        assert!(text.contains("#[prop(default = ChipTone::Plain)] tone: ChipTone,"), "{text}");
        assert!(text.contains("#[prop(default = ChipSize::Md)] size: ChipSize,"), "{text}");
        assert!(text.contains("pub enum ChipSize {\n    Sm,\n    #[default]\n    Md,\n}"), "{text}");
        assert!(text.contains("axis tone { #[default] plain, loud }"), "{text}");
        assert!(text.contains("view(style = ChipStyles::root().set(tone))"), "{text}");
    }
}
