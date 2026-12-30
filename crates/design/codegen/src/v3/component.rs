//! A definition as one module: `#[component(declarative)]` in the §9.2
//! subset, its `component_styles!`, and the types its props name
//! (docs/specs/3868-design-primitives.md §9.3, §9.4).
//!
//! Every spelling is the one `runtime-macros-declarative` reads back:
//!
//! | Model | Rust |
//! |---|---|
//! | a prop | an inline prop: `#[prop(default = "Remove", label)] label: String`, `Option<T>` when optional, `///` docs; see "Handles" |
//! | `{"choice": [...]}` prop | the sheet axis type it binds (`BadgeTone`), or `#[derive(PropControl)] enum <Name><Prop>` |
//! | `{"list": {"record": …}}` prop | `#[prop(reactive)] items: Vec<<Name><Prop>Item>`, a `#[derive(IdealystSchema)]` struct |
//! | `on_change`, an `{"event": [...]}` prop | `change: Event<bool>` (`on_change: …` when `change` is taken), `Event<()>`, `#[prop(args(x, y))] Event<(f32, f32)>` |
//! | primitive / component node | `view(gap = …) { … }` / `Badge(tone = BadgeTone::Danger, header = ui! { … }) { … }` |
//! | `{"slot": "leading"}` | `leading` |
//! | `{"if": {"is_set": {"prop": "icon"}}}` | `if let Some(icon) = icon { … }` |
//! | `if` / `match` / `for` | `if c { … } else { … }`, `match size { Size::Sm => { … } _ => {} }`, `for tab in tabs, key = tab.id { … }` |
//! | `{"if": {"is_set": {"prop": "on_remove"}}}` | `if remove.is_set() { … }` |
//! | an expression over a prop | combinators: `checked.not()`, `a.and(b)`, `active.eq(tab.id.clone())`, `title.is_some().not()`, `compact.select(a, b)`, written inline where it's used |
//! | an expression over loop items | plain Rust: `!tab.on`, `tab.a == tab.b`, `if c { a } else { b }` |
//! | a loop item or its field | `tab.id.clone()`, or `tab.on` when the type is `Copy` |
//! | a template in `text` | an f-string: `text { "Hi {name}" }` |
//! | `{"sheet": "root", "axes": {"tone": e}}` | `style = BadgeStyles::root().set(e)` when `e` has the axis type, else `.tone(e)`; then `.overridden(styles.root.as_ref())` |
//! | the slots a caller may `restyle` (every one) | `#[prop(static)] styles: BadgeSlotStyles`, on a definition with sheets |
//! | `"test_id": {"prop": "test_id"}` on a primitive | `test_id = test_id`, the prop being `#[prop(static)] test_id: Option<String>` |
//! | `{"emit": "on_change"}`, with `"args"` | `on_click = change`, `change(checked.not())`; `remove()` where the event it answers carries something and `remove` nothing |
//! | `{"arg": 0}`, `{"arg": 1}`, `{"arg": 0, "field": "id"}` | `payload` (of one value) or `payload.0`, `payload.1`, `payload.id` |
//! | `{"call": "save"}`, `{"call": "app::actions::save"}` | `save(id)` from the slot module, `crate::actions::save(id)` |
//! | the other actions | `navigate("home")`, `open_url(url)`, `action::toast::show(m)` |
//! | a list of actions | `[save(id), close]`, and `[]` for none |
//!
//! # Handles
//!
//! A prop is a `Reactive` handle in the body, so expressions over one are
//! combinators and a caller's change redraws what reads it. To that end:
//! - a list prop is marked `#[prop(reactive)]` (the macro leaves a `Vec`
//!   static), so its `for` follows the caller's list;
//! - a prop with no default is `#[prop(required)]`, which makes it static,
//!   only when its type has nothing to start from (an icon, an image, a
//!   choice that isn't a sheet axis; also slots and events). Any other
//!   prop starts from its type's default instead: the design check is what
//!   reports a call that leaves it out;
//! - a prop bound to a primitive prop that is read once, at mount
//!   (`autofocus`, `test_id`), is `#[prop(static)]`: a handle there doesn't
//!   compile. A text prop is then a plain `String`, which one node may take,
//!   and none inside a node that changes.
//!
//! A live value given to a prop that isn't a handle is refused, as is an
//! `eq`, `ne`, `and` or `or` with a plain operand before a live one: a
//! combinator is called on the handle, so that order has no spelling.
//!
//! Refused, each with a message naming the node or prop: the pass-2 forms
//! (state, derived, ops, reserved actions), a token prop (no Rust type
//! carries a token yet), a number prop's `min`/`max` (`#[prop]` has no
//! range), a single record prop (the lowering reads only a list of
//! records), a non-empty list or a record default, a literal image,
//! colour or token in the body (the lowering has no Rust spelling for
//! them), a choice literal whose Rust type isn't known (a native
//! component's prop), a template outside `text` or with a hole other
//! than a prop or a loop item, a node's `restyle` (the generated component
//! takes `styles`, but the lowering can't read a caller's `styles = …`
//! back), a prop named `styles` beside sheets, a payload inside a larger
//! value, a payload passed on to an event that carries another Rust type
//! (`events.rs`), a binding to another component's sheet, and anything a
//! name can't spell as an identifier.
//!
//! `navigate` (by route id) and hand-written fns (a one-segment `call`) are imported
//! from the definition's slot module, `<module>_slots.rs`, written once as
//! a stub ([`DefinitionFiles::slots`]) and owned by the developer after
//! that; a longer path is called where it is, `app::` being the project's
//! crate. A function a handler calls carries `#[declarative_fn]`, which its
//! stub is written with. Registered actions are called as `action::<a>::<b>` from the
//! app's `crate::action` module.

use std::collections::{BTreeMap, BTreeSet};

use design_manifest::{Manifest, PropKind};
use design_model::v3::check::{literal_number, number_prop_type};
use design_model::v3::shared::{axes, bound_axis, fits_rust_type, rust_type_refusal};
use design_model::v3::{shared_types, Action, Definition, Expr, Literal, Node, NodeKind, OrderedMap, PropDecl, PropType, SharedTypes, StyleBinding, TemplatePart};
use serde_json::Value as Json;

use super::events::{own_type, param_name, payload, typed, Incoming, Loops, RustType};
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
    let others = project.definitions.values().copied().filter(|d| d.name != def.name);
    let shared = shared_types(others.chain([def]));
    let mut g = Gen {
        shared: &shared,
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
        rows: Rows::default(),
    };
    let text = g.run(sources);
    // A pass with no single Rust type; the design check refuses it too.
    for c in shared.conflicts_of(&def.name) {
        g.errs.push(format!("node `{}`.{}: {}", c.node, c.prop, c.message));
    }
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

/// How a prop reaches the generated body.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reach {
    /// A `Reactive` handle, by the macro's own rule.
    Handle,
    /// A list: a handle once it is marked `#[prop(reactive)]`.
    MarkedReactive,
    /// A plain value marked `#[prop(static)]`: a primitive reads it once.
    MarkedStatic,
    /// A plain value marked `#[prop(required)]`: its type has no default.
    Required,
    /// A slot, children or event, which no expression reads.
    Part,
}

impl Reach {
    fn is_handle(self) -> bool {
        matches!(self, Reach::Handle | Reach::MarkedReactive)
    }
}

/// How `p`, a prop of `def`, reaches the body. A function of the
/// definition alone, so a definition that places `def` agrees with the
/// module `def` generates.
fn reach(def: &Definition, p: &PropDecl, manifest: &Manifest) -> Reach {
    match &p.ty {
        PropType::Slot | PropType::Children | PropType::Event(_) => return Reach::Part,
        PropType::List(_) => return Reach::MarkedReactive,
        _ => {}
    }
    let has_default = p.default.is_some()
        || p.optional
        || match &p.ty {
            PropType::Choice(_) => bound_axis(def, &p.name).is_some(),
            PropType::Text | PropType::Bool | PropType::Number | PropType::Tone(_) => true,
            _ => false,
        };
    if !has_default {
        Reach::Required
    } else if feeds_set_once(def, &p.name, manifest) {
        Reach::MarkedStatic
    } else {
        Reach::Handle
    }
}

/// Whether `def`'s body gives a value read from the prop `prop` to a
/// primitive prop that is read once, at mount (D-38).
fn feeds_set_once(def: &Definition, prop: &str, manifest: &Manifest) -> bool {
    let mut found = false;
    walk(&def.body, &mut |n| {
        let Some(NodeKind::Primitive(tag)) = n.kind() else { return };
        let Some(prim) = manifest.primitive(tag) else { return };
        for (name, v) in &n.props {
            let decl = prim.prop(name).or_else(|| manifest.common_props.iter().find(|c| c.name == *name));
            if !decl.is_some_and(|d| d.set_once) {
                continue;
            }
            if let Ok(e) = Expr::parse(v) {
                e.walk(&mut |x| found |= *x == Expr::Prop(prop.to_string()));
            }
        }
    });
    found
}

/// `Badge` + `tone` → `BadgeTone`: the type `component_styles!` makes.
fn axis_type(def: &Definition, axis: &str) -> String {
    format!("{}{}", def.name, names::pascal_case(axis))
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

/// Whether `e`, a plain condition, calls a method: `.is_empty()`, or an
/// event's `.is_set()`. `ui!` takes any call for a possible signal read and
/// builds the `if` as a reactive one.
fn calls(e: &Expr, def: &Definition) -> bool {
    let event = |x: &Expr| matches!(x, Expr::Prop(p) if def.prop(p).is_some_and(|d| matches!(d.ty, PropType::Event(_))));
    let mut found = false;
    e.walk(&mut |x| found |= matches!(x, Expr::IsEmpty(_)) || matches!(x, Expr::IsSet(inner) if event(inner)));
    found
}

/// What a value is expected to be where it's written.
#[derive(Clone, Debug)]
enum Want {
    Any,
    /// A choice by its key, of this Rust type (`BadgeTone::Danger`).
    Choice(String),
    /// The same, of an enum this module imports from another crate or from
    /// hand-written code, by the name it has here.
    RustChoice(String),
    /// A primitive's enum prop: the model holds the variant name.
    Variant(String),
    Int,
    /// A number argument of a `#[declarative_fn]`, of this Rust type.
    Number(String),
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
    /// Optional props read inside `if let Some(p) = p`, where `p` is the
    /// value.
    set: Vec<String>,
    /// The loop items again, each with the list prop it comes from.
    loops: Loops,
    /// An operand of a plain comparison, which borrows an item it reads.
    in_place: bool,
    /// Inside a handler: what the event it answers carries.
    incoming: Option<Incoming>,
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
    /// The types passes connect across the project, declared once each.
    shared: &'a SharedTypes,
    imports: Imports,
    errs: Vec<String>,
    /// Enums and structs the props need, in order.
    items: Vec<String>,
    /// Hand-written fns the handlers call, with their parameter types.
    slot_fns: BTreeMap<String, Vec<RustType>>,
    /// `ui!` tag → the component path it names, so two can't share a tag.
    tags: BTreeMap<String, String>,
    /// Prop name → its Rust type, without the `Option`.
    props: BTreeMap<String, String>,
    used_actions: BTreeSet<String>,
    rows: Rows,
}

/// Which loop items the generated closures take.
///
/// `ui!` builds a branch or a row that follows a handle in a `move`
/// closure, which owns the items it reads. So a value that isn't `Copy`
/// can't be read after the closure that took it, nor from a closure inside
/// that one, and rustc's error would name generated code.
#[derive(Default)]
struct Rows {
    /// How many such closures the node being written is in.
    depth: usize,
    /// Each loop item in scope, with the depth it is bound at.
    bound: Vec<(String, usize)>,
    /// What an earlier closure took: an item, or one field of it.
    taken: Vec<(String, Option<String>)>,
    /// What the closure being written takes from outside it.
    reads: Vec<(String, Option<String>)>,
}

impl Gen<'_> {
    /// Write the inside of a `move` closure; gives what it takes with it.
    fn closure<R>(&mut self, f: impl FnOnce(&mut Self) -> R) -> (R, Vec<(String, Option<String>)>) {
        self.rows.depth += 1;
        let taken = self.rows.taken.clone();
        let outer = std::mem::take(&mut self.rows.reads);
        let r = f(self);
        let reads = std::mem::replace(&mut self.rows.reads, outer);
        self.rows.taken = taken;
        self.rows.depth -= 1;
        (r, reads)
    }

    /// [`Self::closure`], then mark what it took.
    fn taking<R>(&mut self, f: impl FnOnce(&mut Self) -> R) -> R {
        let (r, reads) = self.closure(f);
        self.rows.taken.extend(reads);
        r
    }

    /// Record a read of an item value that isn't `Copy`. `gives` is a read
    /// that uses the value up (a bare `{tag}` hole).
    fn item_read(&mut self, item: &str, field: Option<&str>, gives: bool, at: &str) {
        let Some(bound) = self.rows.bound.iter().rev().find(|(n, _)| n == item).map(|(_, d)| *d) else { return };
        let inside = self.rows.depth - bound;
        let read = (item.to_string(), field.map(str::to_string));
        let taken = self.rows.taken.iter().any(|(i, f)| *i == read.0 && (f.is_none() || field.is_none() || *f == read.1));
        if taken || inside > 1 || (gives && inside > 0) {
            if self.is_plain_text(item) {
                self.err(at, format!("reads the prop `{item}`, which is fixed because a primitive reads it once, when it mounts: only one node may read it, and none inside a node that changes"));
                return;
            }
            let what = field.map_or(item.to_string(), |f| format!("{item}.{f}"));
            let why = if taken { "an earlier node of the row that changes already took it" } else { "it is inside a node that changes, within another" };
            self.err(at, format!("reads the loop item `{what}` where {why}: read it in one place, or draw the row as a component of its own, whose props can be read anywhere"));
        }
        if inside > 0 {
            self.rows.reads.push(read);
        } else if gives {
            self.rows.taken.push(read);
        }
    }

    /// Whether the prop `p` is a `String` in the body rather than a handle
    /// on one, so that reading it gives it away.
    fn is_plain_text(&self, p: &str) -> bool {
        self.decl(p).is_some_and(|d| d.ty == PropType::Text && reach(self.def, d, self.p.manifest) == Reach::MarkedStatic)
    }

    /// Record a read of the prop `p` where it is a plain `String`.
    fn prop_read(&mut self, p: &str, at: &str) {
        if self.is_plain_text(p) {
            self.item_read(p, None, true, at);
        }
    }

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
            if self.is_plain_text(&p.name) {
                self.rows.bound.push((p.name.clone(), 0));
            }
        }
        if !def.sheets.is_empty() {
            if def.prop("styles").is_some() {
                self.err("prop `styles`", "a component with sheets takes its per-instance overrides as `styles`; rename the prop");
            }
            params.push(format!("    /// Per-instance overrides, one per slot.\n    #[prop(static)] styles: {}SlotStyles,\n", def.name));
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
        if !names::is_ident(&p.name) || p.name == "payload" {
            self.err(&at, "the name must be a snake_case identifier other than `payload` (what a handler is given)");
            return None;
        }
        if let PropType::Event(args) = &p.ty {
            return self.event(p, args, &at);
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
        } else if !p.optional && p.ty == PropType::Slot {
            attrs.push("required".into());
        }
        match reach(self.def, p, self.p.manifest) {
            Reach::Required => attrs.push("required".into()),
            Reach::MarkedReactive => attrs.push("reactive".into()),
            Reach::MarkedStatic => attrs.push("static".into()),
            Reach::Handle | Reach::Part => {}
        }
        if p.label {
            attrs.push("label".into());
        }
        if let PropType::Tone(group) = &p.ty {
            if group != "intent" {
                attrs.push(format!("tone_group = {}", names::string(group)));
            }
        }
        Some(param_line(p, &attrs, &p.name, &ty))
    }

    /// `#[prop(updates = checked)] change: Event<bool>`. An event whose name
    /// lacks `on_` keeps the callback type it was written with: `Event`
    /// would name the prop `on_<name>`.
    fn event(&mut self, p: &PropDecl, args: &[PropType], at: &str) -> Option<String> {
        let mut attrs: Vec<String> = Vec::new();
        if p.default.is_some() {
            self.err(at, "an event has no default; one nobody binds does nothing");
        }
        if !p.optional {
            attrs.push("required".into());
        }
        if let Some(u) = &p.updates {
            if !names::is_ident(u) {
                self.err(at, format!("`updates` names `{u}`, not an identifier"));
            }
            attrs.push(format!("updates = {u}"));
        }
        if !p.args.is_empty() {
            if let Some(bad) = p.args.iter().find(|a| !names::is_ident(a)) {
                self.err(at, format!("the argument name `{bad}` is not an identifier"));
            }
            attrs.push(format!("args({})", p.args.join(", ")));
        }
        let mut tys = Vec::new();
        for (i, a) in args.iter().enumerate() {
            tys.push(self.payload_type(p, a, i, at)?);
        }
        let ty = if p.name.starts_with("on_") {
            self.import_surface("Event");
            match tys.as_slice() {
                [one] => format!("Event<{one}>"),
                many => format!("Event<({})>", many.join(", ")),
            }
        } else {
            self.imports.add("std::rc::Rc");
            let callback = format!("Rc<dyn Fn({})>", tys.join(", "));
            if p.optional { format!("Option<{callback}>") } else { callback }
        };
        self.props.insert(p.name.clone(), ty.clone());
        Some(param_line(p, &attrs, &param_name(self.def, &p.name), &ty))
    }

    /// The Rust type of argument `i` of the event `p`, declaring it here when
    /// no value gives it one.
    fn payload_type(&mut self, p: &PropDecl, ty: &PropType, i: usize, at: &str) -> Option<String> {
        let own = own_type(self.def, &p.name, i);
        let Some(t) = payload(&self.p.definitions, self.def, &p.name, i).map(|t| self.resolved(t)) else {
            return match ty {
                PropType::List(item) => {
                    let of = format!("{own}Item");
                    if let PropType::Record(fields) = &**item {
                        self.record_struct(&of, fields, "One item of what", at)?;
                        return Some(format!("Vec<{of}>"));
                    }
                    Some(format!("Vec<{}>", self.value_type(item, &of, at)?))
                }
                other => self.value_type(other, &own, at),
            };
        };
        if t.name != own {
            return Some(self.type_name(&t));
        }
        match ty {
            PropType::Record(fields) => self.record_struct(&own, fields, "What", at)?,
            PropType::Choice(keys) => self.choice_enum(&own, keys, None, "", at)?,
            _ => {}
        }
        Some(own)
    }

    /// The Rust name of the type this definition would call `own` by
    /// itself, and whether this module declares it: a type a pass connects
    /// to another definition's is declared by one of them and imported by
    /// the rest ([`SharedTypes`]).
    fn named(&mut self, own: &str) -> (String, bool) {
        let shared = self.shared;
        let Some((owner, name)) = shared.get(own) else { return (own.to_string(), true) };
        if owner != self.def.name {
            self.imports.add(&format!("super::{}::{name}", names::snake_case(owner)));
            return (name.to_string(), false);
        }
        (name.to_string(), name == own)
    }

    /// `t` under the name and owner it has once shared.
    fn resolved(&self, t: RustType) -> RustType {
        match self.shared.get(&t.name) {
            Some((owner, name)) => RustType { owner: Some(owner.to_string()), name: name.to_string() },
            None => t,
        }
    }

    /// `t` as this module names it, imported when another declares it.
    fn type_name(&mut self, t: &RustType) -> String {
        if let Some(owner) = t.owner.as_ref().filter(|o| **o != self.def.name) {
            self.imports.add(&format!("super::{}::{}", names::snake_case(owner), t.name));
        }
        t.name.clone()
    }

    /// A prop's Rust type (without `Option`), generating the enum or
    /// struct it names.
    fn prop_type(&mut self, p: &PropDecl, at: &str) -> Option<String> {
        let owner = format!("{}{}", self.def.name, names::pascal_case(&p.name));
        Some(match &p.ty {
            PropType::Number if p.integer => number_prop_type(true).into(),
            PropType::Choice(keys) => {
                let (ty, declare) = self.named(&choice_type(self.def, &p.name));
                if declare && bound_axis(self.def, &p.name).is_none() {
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
                    let (ty, declare) = self.named(&format!("{owner}Item"));
                    if declare {
                        self.record_struct(&ty, fields, "One item of", at)?;
                    }
                    format!("Vec<{ty}>")
                }
                other => format!("Vec<{}>", self.value_type(other, &format!("{owner}Item"), at)?),
            },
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
            PropType::Number => number_prop_type(false).into(),
            PropType::Icon => self.import_surface("IconData"),
            PropType::Image => self.import_surface("ImageSource"),
            PropType::Tone(_) => {
                let t = self.p.options.tone_ref.clone();
                self.imports.add(&t);
                t.rsplit("::").next().unwrap_or(&t).to_string()
            }
            PropType::Choice(keys) => {
                let (ty, declare) = self.named(owner);
                if declare {
                    self.choice_enum(&ty, keys, None, "", at)?;
                }
                ty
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

    /// A struct for a record; `what` starts its doc line.
    fn record_struct(&mut self, ty: &str, fields: &OrderedMap<PropType>, what: &str, at: &str) -> Option<()> {
        let mut lines = Vec::new();
        for (name, fty) in fields.iter() {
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
            "/// {what} [`{}`]{}.\n#[derive(Clone, Debug, PartialEq, IdealystSchema)]\npub struct {ty} {{\n{}\n}}",
            self.def.name,
            if what == "One item of" { "'s list" } else { "'s event carries" },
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
        let (ty, _) = self.named(ty);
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
                let rust = !self.p.definitions.contains_key(name) && self.p.options.rust.get(c).is_some_and(|r| r.definition.is_some());
                if rust {
                    self.component(n, c.rsplit("::").next().unwrap_or(c), Some(c), ind, sc, &at)
                } else {
                    self.component(n, name, None, ind, sc, &at)
                }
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
                // `if let` on a slot is a plain one.
                let set = match cond {
                    Expr::IsSet(inner) => match &**inner {
                        // An `Event` says so itself: `remove.is_set()`.
                        Expr::Prop(p) if sc.item(p).is_none() && self.decl(p).is_some_and(|d| d.optional && !is_event(d)) => Some(p.clone()),
                        _ => None,
                    },
                    _ => None,
                };
                let live = self.live(cond, sc) || calls(cond, self.def);
                let mut then_sc = sc.clone();
                let head = match &set {
                    Some(p) => {
                        self.prop_read(p, &at);
                        if sc.set.contains(p) {
                            self.err(&at, format!("tests `{p}` again where it is already known to be set; drop the inner `if`"));
                        }
                        then_sc.set.push(p.clone());
                        format!("if let Some({p}) = {p}")
                    }
                    None if live => format!("if {}", self.taking(|g| g.expr(cond, &Want::Any, sc, &at))),
                    None => format!("if {}", self.expr(cond, &Want::Any, sc, &at)),
                };
                let (then, otherwise) = if live && set.is_some() {
                    // Both branches are in one closure, so either may read
                    // an item.
                    let (a, mut taken) = self.closure(|g| g.nodes(&n.then, ind + 1, &then_sc));
                    let (b, more) = self.closure(|g| g.nodes(&n.otherwise, ind + 1, sc));
                    taken.extend(more);
                    self.rows.taken.extend(taken);
                    (a, b)
                } else if live {
                    (self.taking(|g| g.nodes(&n.then, ind + 1, &then_sc)), self.taking(|g| g.nodes(&n.otherwise, ind + 1, sc)))
                } else {
                    (self.nodes(&n.then, ind + 1, &then_sc), self.nodes(&n.otherwise, ind + 1, sc))
                };
                let mut out = vec![format!("{pad}{head} {{")];
                out.extend(then);
                if n.otherwise.is_empty() {
                    out.push(format!("{pad}}}"));
                } else {
                    out.push(format!("{pad}}} else {{"));
                    out.extend(otherwise);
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
                let live = self.live(scrut, sc);
                let mut taken = Vec::new();
                let mut covered = 0;
                for (key, body) in n.arms.iter().filter(|(k, _)| *k != "_") {
                    if !keys.contains(key) {
                        self.err(&at, format!("the arm `{key}` is not one of the choice's keys"));
                        continue;
                    }
                    covered += 1;
                    let Some(pat) = self.choice(&ty, key, &at) else { continue };
                    out.push(format!("{pad}    {pat} => {{"));
                    out.extend(self.arm(body, ind + 2, sc, live, &mut taken));
                    out.push(format!("{pad}    }}"));
                }
                match n.arms.get("_") {
                    Some(body) => {
                        out.push(format!("{pad}    _ => {{"));
                        out.extend(self.arm(body, ind + 2, sc, live, &mut taken));
                        out.push(format!("{pad}    }}"));
                    }
                    // Rust wants every key; the lowering reads this back
                    // as an empty `_` arm, which is no arm.
                    None if covered < keys.len() => out.push(format!("{pad}    _ => {{}}")),
                    None => {}
                }
                self.rows.taken.extend(taken);
                out.push(format!("{pad}}}"));
                out
            }
            NodeKind::For => {
                let each = n.each.as_ref().expect("a for node");
                let Some(item) = n.item.clone() else {
                    self.err(&at, "a `for` names its item with `as`");
                    return Vec::new();
                };
                if !names::is_ident(&item) || self.decl(&item).is_some() || item == "payload" {
                    self.err(&at, format!("the item name `{item}` must be an identifier that isn't a prop or `payload`"));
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
                if let Expr::Prop(p) = each {
                    inner.loops.push((item.clone(), p.clone()));
                }
                let key = n.key.as_ref().map(|k| format!(", key = {}", self.expr(k, &Want::Any, &inner, &at))).unwrap_or_default();
                let mut out = vec![format!("{pad}for {item} in {each_s}{key} {{")];
                out.extend(self.taking(|g| {
                    let depth = g.rows.depth;
                    g.rows.bound.push((item.clone(), depth));
                    let body = g.nodes(&n.body, ind + 1, &inner);
                    g.rows.bound.pop();
                    body
                }));
                out.push(format!("{pad}}}"));
                out
            }
        }
    }

    /// One arm of a `match`. The arms of a live one share a closure, so
    /// each may read the same item; `taken` collects what they take.
    fn arm(&mut self, body: &[Node], ind: usize, sc: &Sc, live: bool, taken: &mut Vec<(String, Option<String>)>) -> Vec<String> {
        if !live {
            return self.nodes(body, ind, sc);
        }
        let (out, reads) = self.closure(|g| g.nodes(body, ind, sc));
        taken.extend(reads);
        out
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
                // Its setter takes the optional prop as it is.
                _ if name == "test_id" => self.test_id(v, sc, &pat),
                PropKind::Style => self.binding(v, sc, &pat),
                PropKind::Event { args } => self.handler(v, Incoming::primitive(args), sc, &pat),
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
                            // The prop's Rust type is the component's own.
                            if let (PropKind::Choice { of }, Some((ty, _))) = (kind, self.choice_of(&e, sc)) {
                                self.err(&pat, format!("a `{ty}` where `{tag}` takes a `{of}`; `match` on it and give each arm's `{tag}` a literal"));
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

    /// `test_id = test_id`: a definition may give a primitive the id its
    /// caller chose, and nothing else.
    fn test_id(&mut self, v: &Json, sc: &Sc, at: &str) -> String {
        match Expr::parse(v) {
            Ok(Expr::Prop(p)) if sc.item(&p).is_none() && self.decl(&p).is_some_and(|d| d.optional && d.ty == PropType::Text) => {
                self.prop_read(&p, at);
                p
            }
            _ => {
                self.err(at, "`test_id` is an optional text prop's value (`{\"prop\": \"test_id\"}`)");
                String::new()
            }
        }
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
            Expr::Lit(Literal::Text(s)) => names::text_literal(s).unwrap_or_else(|e| {
                self.err(at, e);
                String::new()
            }),
            Expr::Template(parts) => {
                let mut s = String::new();
                for part in parts {
                    match part {
                        TemplatePart::Text(t) => s.push_str(&t.replace('{', "{{").replace('}', "}}")),
                        TemplatePart::Expr(Expr::Prop(p)) if sc.item(p).is_none() => {
                            self.needs_value(p, sc, at);
                            s.push_str(&format!("{{{p}}}"))
                        }
                        TemplatePart::Expr(Expr::Item { name, field: None }) => {
                            if !self.is_copy(name, None, sc) {
                                self.item_read(name, None, true, at);
                            }
                            s.push_str(&format!("{{{name}}}"))
                        }
                        // `{tab.label}`: the lowering reads it as the field.
                        TemplatePart::Expr(Expr::Item { name, field: Some(f) }) if names::is_ident(f) => {
                            if !self.is_copy(name, Some(f), sc) {
                                self.item_read(name, Some(f), false, at);
                            }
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
            // An `if` value needs parens as a child; a `.select` doesn't.
            Expr::Select(c, ..) if !self.live(c, sc) => format!("({})", self.expr(&e, &Want::Any, sc, at)),
            other => self.expr(other, &Want::Any, sc, at),
        }
    }

    /// An instance of `name`: one of the project's definitions, or the
    /// component written in Rust at the model path `rust`.
    fn component(&mut self, n: &Node, name: &str, rust: Option<&str>, ind: usize, sc: &Sc, at: &str) -> Vec<String> {
        let pad = "    ".repeat(ind);
        let options = &self.p.options;
        let read = rust.and_then(|p| options.rust.get(p));
        let path = match rust {
            Some(p) => read.map(|r| &r.import).or_else(|| options.natives.get(p)).cloned().unwrap_or_else(|| p.to_string()),
            None => {
                if !self.p.definitions.contains_key(name) {
                    self.err(at, format!("places `{name}`, which is not one of the project's definitions"));
                    return Vec::new();
                }
                format!("super::{}::{name}", names::snake_case(name))
            }
        };
        let own = path == format!("super::{}::{}", self.module, self.def.name);
        let Some((tag, alias)) = self.tag(&path, own) else {
            self.err(at, format!("`{path}`: no free name for it in `ui!`"));
            return Vec::new();
        };
        if !own {
            match alias {
                false => self.imports.add(&path),
                true => self.imports.add(&format!("{path} as {tag}")),
            }
        }
        if !n.restyle.is_empty() {
            self.err(at, format!("restyles one use of `{name}`: the lowering doesn't read a caller's `styles = …` yet, so it wouldn't survive the trip through Rust; give `{name}` an axis for the look and select it here"));
        }
        let target: Option<&Definition> = match rust {
            None => self.p.definitions.get(name).copied(),
            Some(_) => read.and_then(|r| r.definition.as_ref()).filter(|_| !n.native),
        };
        let mut props = Vec::new();
        for (pname, v) in &n.props {
            let pat = format!("{at}.{pname}");
            let decl = target.and_then(|d| d.props.iter().find(|p| p.name == *pname));
            if target.is_some() && decl.is_none() {
                self.err(&pat, format!("`{name}` has no prop `{pname}`"));
                continue;
            }
            let s = match decl.map(|d| &d.ty) {
                Some(PropType::Event(_)) => {
                    if !pname.starts_with("on_") {
                        self.err(&pat, format!("a call can't bind the event `{pname}` of `{name}`: name it `on_{pname}`"));
                    }
                    let incoming = match (target, &decl.map(|d| &d.ty)) {
                        // Types of the component's own have no name here.
                        (Some(_), Some(PropType::Event(args))) if rust.is_some() => {
                            Incoming::native(&args.iter().cloned().map(Some).collect::<Vec<_>>())
                        }
                        (Some(d), _) => Incoming::of(&self.p.definitions, d, pname),
                        _ => Incoming::default(),
                    };
                    self.handler(v, incoming, sc, &pat)
                }
                None if pname.starts_with("on_") => {
                    let known = rust.and_then(|p| options.native_events.get(p)).and_then(|e| e.get(pname));
                    let incoming = known.map(|args| Incoming::native(args)).unwrap_or_default();
                    self.handler(v, incoming, sc, &pat)
                }
                ty => {
                    let e = match Expr::parse(v) {
                        Ok(e) => e,
                        Err(e) => {
                            self.err(&pat, e);
                            continue;
                        }
                    };
                    let choice = read.is_some_and(|r| r.choices.contains_key(pname));
                    let own = ty.cloned().or(choice.then(|| PropType::Choice(Vec::new()))).filter(|_| rust.is_some());
                    if own.is_some_and(|ty| !fits_rust_type(&e, &ty)) {
                        self.err(&pat, rust_type_refusal(name, pname));
                        continue;
                    }
                    let want = match (ty, target) {
                        _ if choice => {
                            let t = read.expect("checked").choices[pname].clone();
                            Want::RustChoice(self.rust_type_name(&t))
                        }
                        (Some(PropType::Choice(_)), Some(_)) if rust.is_some() => {
                            self.err(&pat, format!("the type of `{pname}` has no public name, so a choice for it can't be written"));
                            continue;
                        }
                        (Some(PropType::Choice(_)), Some(d)) => {
                            let t = choice_type(d, pname);
                            // A shared one is imported where it's written.
                            if d.name != self.def.name && self.shared.get(&t).is_none() {
                                self.imports.add(&format!("super::{}::{t}", names::snake_case(&d.name)));
                            }
                            Want::Choice(t)
                        }
                        (Some(PropType::Number), Some(d)) if d.props.iter().any(|p| p.name == *pname && p.integer) => Want::Int,
                        _ => Want::Any,
                    };
                    let to = target.zip(decl).map(|(d, decl)| {
                        let handle = match read {
                            Some(r) => r.reactive.contains(pname),
                            None => reach(d, decl, self.p.manifest).is_handle(),
                        };
                        (d, decl, handle)
                    });
                    self.passed(&e, &want, to, sc, &pat)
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

    /// The name this module uses for the Rust type at `path`, imported. One
    /// whose name is taken here is imported under its crate's name as well
    /// (`IdeaUiCardSize`).
    fn rust_type_name(&mut self, path: &str) -> String {
        let surface = self.surface().to_string();
        let path = match path.strip_prefix("runtime_core::") {
            Some(item) => format!("{surface}::{item}"),
            None => path.to_string(),
        };
        let (module, name) = path.rsplit_once("::").unwrap_or(("", &path));
        let imported = self.imports.by_module.iter().any(|(m, items)| m != module && items.contains(name));
        let own = self.props.values().any(|t| t == name) || axes(self.def).iter().any(|(a, _, _)| axis_type(self.def, a) == name);
        if !imported && !own {
            self.imports.add(&path);
            return name.to_string();
        }
        let namespace = match module.split("::").next() {
            Some("crate") | None => "app",
            Some(first) => first,
        };
        let alias = format!("{}{name}", names::pascal_case(namespace));
        self.imports.add(&format!("{path} as {alias}"));
        alias
    }

    /// The `ui!` tag for the component at `path`, and whether it is an
    /// import alias. Two namespaces may each have a `Card` (§5.5): one keeps
    /// the name, and each other is imported as its namespace's (`IdeaUiCard`,
    /// the project's `AppCard`). So is a crate's component named as this
    /// definition is.
    fn tag(&mut self, path: &str, own: bool) -> Option<(String, bool)> {
        let name = path.rsplit_once("::").map_or(path, |(_, name)| name);
        let namespace = match path.split("::").next() {
            Some("super" | "crate") | None => "app",
            Some(first) => first,
        };
        let free = |tag: &str| {
            (own || tag != self.def.name) && self.tags.get(tag).is_none_or(|other| other == path)
        };
        let aliased = format!("{}{name}", names::pascal_case(namespace));
        let found = if free(name) {
            (name.to_string(), false)
        } else if free(&aliased) {
            (aliased, true)
        } else {
            return None;
        };
        self.tags.insert(found.0.clone(), path.to_string());
        Some(found)
    }

    /// `style = BadgeStyles::root().set(tone)`, or `.active(active.eq(id))`.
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
            } else if !runtime_macros_declarative::sheet::has_axis_setter(axis) {
                self.err(at, format!("binds the axis `{axis}` to a value that isn't one of its keys: `SlotStyle` has a method of that name, so there is no `.{axis}(…)` setter; rename the axis"));
            } else {
                s.push_str(&format!(".{axis}({v})"));
            }
        }
        s.push_str(&format!(".overridden(styles.{}.as_ref())", b.sheet));
        s
    }

    // ---- handlers ---------------------------------------------------

    /// An event prop's value, as the data `#[component(declarative)]` wraps
    /// in `handler!`. `incoming` is what the event carries.
    fn handler(&mut self, v: &Json, incoming: Incoming, sc: &Sc, at: &str) -> String {
        let list = match Action::parse_list(v) {
            Ok(l) => l,
            Err(e) => {
                self.err(at, e);
                return String::new();
            }
        };
        let used = list.iter().map(max_arg).max().unwrap_or(0);
        match incoming.arity {
            Some(n) if used > n => {
                self.err(at, format!("reads argument {} of an event that has {n}", used - 1));
                return String::new();
            }
            Some(_) => {}
            // Nothing says how many it carries, so `payload` could be one
            // of them or all of them.
            None if used > 0 => {
                self.err(at, "reads the values of an event the catalog gives no type for, so what it carries isn't known");
                return String::new();
            }
            None => {}
        }
        let sc = Sc { incoming: Some(incoming), ..sc.clone() };
        let actions: Vec<String> = list.iter().map(|a| self.action(a, &sc, at)).collect();
        // One action in a list stays in one, as the design wrote it.
        if v.is_array() {
            format!("[{}]", actions.join(", "))
        } else {
            actions.join(", ")
        }
    }

    fn action(&mut self, action: &Action, sc: &Sc, at: &str) -> String {
        match action {
            Action::Emit { event, args } => self.emit(event, args, sc, at),
            Action::Navigate(route) => {
                self.callable("navigate", sc, at);
                self.slot_fns.insert("navigate".into(), vec![RustType::plain("&str")]);
                format!("navigate({})", names::string(route))
            }
            Action::OpenUrl(e) => {
                self.callable("open_url", sc, at);
                format!("open_url({})", self.argument(e, &Want::Any, sc, at))
            }
            Action::Registered { name, args } => {
                let segs: Vec<&str> = name.split('.').collect();
                if segs.len() < 2 || !segs.iter().all(|s| names::is_ident(s)) {
                    self.err(at, format!("the action `{name}`: an action's name is `<area>.<name>`, identifiers joined by `.`"));
                    return String::new();
                }
                self.used_actions.insert(name.clone());
                self.imports.add("crate::action");
                format!("action::{}({})", segs.join("::"), self.typed_args(name, args, sc, at))
            }
            Action::Call { path, args } => self.call(path, args, sc, at),
            Action::Reserved { form, .. } => {
                self.err(at, format!("the `{form}` action needs declarative signals (pass 2)"));
                String::new()
            }
        }
    }

    fn emit(&mut self, event: &str, args: &[Expr], sc: &Sc, at: &str) -> String {
        let Some(PropType::Event(own)) = self.decl(event).map(|d| d.ty.clone()) else {
            self.err(at, format!("emits `{event}`, which is not an event prop of `{}`", self.def.name));
            return String::new();
        };
        let name = param_name(self.def, event);
        if sc.item(&name).is_some() {
            self.err(at, format!("emits `{event}` inside a loop whose item is named `{name}`"));
        }
        let incoming = sc.incoming.clone().unwrap_or_default();
        // No arguments: the payload passes through as it is, or, when the
        // event carries nothing, is dropped.
        if args.is_empty() {
            if own.is_empty() {
                return if incoming.arity == Some(0) { name } else { format!("{name}()") };
            }
            if incoming.arity.is_none() {
                self.err(at, format!("passes on to `{event}` the values of an event the catalog gives no type for, so what it carries isn't known"));
            }
            if let Some(n) = incoming.arity.filter(|n| *n != own.len()) {
                self.err(at, format!("passes {n} value(s) on to `{event}`, which carries {}; give it `args`", own.len()));
            }
            for i in 0..own.len() {
                self.carries(event, i, &Expr::Arg { index: i, field: None }, sc, at);
            }
            return name;
        }
        if args.len() != own.len() {
            self.err(at, format!("gives `{event}` {} argument(s), and it carries {}", args.len(), own.len()));
            return String::new();
        }
        let mut out = Vec::new();
        for (i, a) in args.iter().enumerate() {
            let want = match self.carries(event, i, a, sc, at) {
                Some(t) if t.name == "i32" => Want::Int,
                Some(t) if t.owner.is_some() && matches!(own[i], PropType::Choice(_)) => {
                    // Named here only where a key is written out.
                    let mut keyed = false;
                    a.walk(&mut |x| keyed |= matches!(x, Expr::Lit(Literal::Choice(_))));
                    Want::Choice(if keyed { self.type_name(&t) } else { t.name })
                }
                _ => Want::Any,
            };
            out.push(self.argument(a, &want, sc, at));
        }
        format!("{name}({})", out.join(", "))
    }

    /// The type argument `i` of the own event `event` carries, reporting `e`
    /// when it is a value of another one: the format compares shapes and
    /// Rust compares names.
    fn carries(&mut self, event: &str, i: usize, e: &Expr, sc: &Sc, at: &str) -> Option<RustType> {
        let want = self.resolved(payload(&self.p.definitions, self.def, event, i)?);
        let got = typed(&self.p.definitions, self.def, e, &sc.loops, sc.incoming.as_ref()?).map(|(t, r)| (t, self.resolved(r)));
        if let Some((_, got)) = got.filter(|(_, got)| *got != want) {
            self.err(
                at,
                format!("gives a Rust `{}` to `{event}`, which carries a `{}`; use an event of its own for each", got.name, want.name),
            );
        }
        Some(want)
    }

    fn call(&mut self, path: &str, args: &[Expr], sc: &Sc, at: &str) -> String {
        let segs: Vec<&str> = path.split("::").collect();
        if let [name] = segs.as_slice() {
            if !names::is_ident(name) || ["navigate", "open_url", "action", "payload"].contains(name) {
                self.err(at, format!("the hand-written fn `{name}` must be an identifier other than `navigate`, `open_url`, `action` and `payload`"));
                return String::new();
            }
            self.callable(name, sc, at);
            let mut tys = Vec::new();
            for (i, a) in args.iter().enumerate() {
                match self.rust_type(a, sc) {
                    Some(t) => tys.push(t),
                    None => self.err(at, format!("can't tell the Rust type of `{name}`'s argument {i}, for its stub")),
                }
            }
            if self.slot_fns.get(*name).is_some_and(|prev| *prev != tys) {
                self.err(at, format!("`{name}` is called with different argument types in two places"));
            }
            self.slot_fns.insert(name.to_string(), tys);
            return format!("{name}({})", self.args(args, sc, at));
        }
        // `app::` is the project, whatever its crate is called.
        let (root, rest) = if segs[0] == "app" { ("crate", &segs[1..]) } else { (segs[0], &segs[1..]) };
        if root == "action" || !rest.iter().all(|s| names::is_ident(s)) || (root != "crate" && !names::is_ident(root)) {
            self.err(at, format!("`{path}` is not the path of a function: identifiers joined by `::`, the project's own under `app::`"));
            return String::new();
        }
        format!("{root}::{}({})", rest.join("::"), self.typed_args(path, args, sc, at))
    }

    /// Report a prop or a loop item that hides the function `name`.
    fn callable(&mut self, name: &str, sc: &Sc, at: &str) {
        if self.decl(name).is_some() || sc.item(name).is_some() {
            self.err(at, format!("calls `{name}` where a prop or a loop item has that name; rename one"));
        }
    }

    fn args(&mut self, args: &[Expr], sc: &Sc, at: &str) -> String {
        args.iter().map(|a| self.argument(a, &Want::Any, sc, at)).collect::<Vec<_>>().join(", ")
    }

    /// [`Self::args`] of a marked function or action, whose number
    /// arguments have a Rust type: a literal is written in it, and a value
    /// of another one is refused (there is no conversion to write).
    fn typed_args(&mut self, callee: &str, args: &[Expr], sc: &Sc, at: &str) -> String {
        let numbers = self.p.options.numbers.get(callee).cloned().unwrap_or_default();
        let mut out = Vec::new();
        for (i, a) in args.iter().enumerate() {
            let Some(ty) = numbers.get(i).filter(|t| !t.is_empty()) else {
                out.push(self.argument(a, &Want::Any, sc, at));
                continue;
            };
            let mut values = vec![a];
            while let Some(e) = values.pop() {
                match e {
                    Expr::Select(_, a, b) => values.extend([&**a, &**b]),
                    Expr::Lit(_) => {}
                    e => {
                        let Some(got) = self.rust_type(e, sc) else { continue };
                        let got = got.name.strip_prefix("Vec<").and_then(|g| g.strip_suffix('>')).unwrap_or(&got.name);
                        if got != ty {
                            self.err(at, format!("`{callee}` takes a `{ty}`, and `{}` is an `{got}` in Rust; change the function's argument to `{got}`", e.to_json()));
                        }
                    }
                }
            }
            out.push(self.argument(a, &Want::Number(ty.clone()), sc, at));
        }
        out.join(", ")
    }

    /// An argument of a handler's call: the payload, a field of it, or a
    /// value.
    fn argument(&mut self, e: &Expr, want: &Want, sc: &Sc, at: &str) -> String {
        let Expr::Arg { index, field } = e else { return self.expr(e, want, sc, at) };
        let several = sc.incoming.as_ref().is_some_and(|i| i.arity.unwrap_or(i.args.len()) > 1);
        match field {
            None if several => format!("payload.{index}"),
            None => "payload".into(),
            Some(f) if several || !names::is_ident(f) => {
                self.err(at, format!("reads the field `{f}` of one of several values; call a function with the value instead"));
                String::new()
            }
            Some(f) => format!("payload.{f}"),
        }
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
    fn rust_type(&self, e: &Expr, sc: &Sc) -> Option<RustType> {
        let incoming = sc.incoming.clone().unwrap_or_default();
        if let Some((_, t)) = typed(&self.p.definitions, self.def, e, &sc.loops, &incoming) {
            return Some(self.resolved(t));
        }
        Some(match e {
            Expr::Lit(Literal::Text(_)) => RustType::plain("String"),
            Expr::Lit(Literal::Number(_)) => RustType::plain("f32"),
            Expr::Lit(Literal::Bool(_)) => RustType::plain("bool"),
            Expr::Prop(p) => RustType::plain(self.props.get(p)?),
            Expr::Select(_, a, b) => self.rust_type(a, sc).or_else(|| self.rust_type(b, sc))?,
            _ => return None,
        })
    }

    /// Whether a loop item, or its `field`, has a `Copy` Rust type.
    fn is_copy(&self, item: &str, field: Option<&str>, sc: &Sc) -> bool {
        let list = |prop: &str| match self.decl(prop).map(|d| &d.ty) {
            Some(PropType::List(inner)) => Some(&**inner),
            _ => None,
        };
        let copy = |ty: &PropType| matches!(ty, PropType::Bool | PropType::Number | PropType::Icon | PropType::Choice(_));
        match (sc.item(item), field) {
            (Some(ItemTy::Choice(_)), _) => true,
            (Some(ItemTy::Plain(t)), _) => matches!(t.as_str(), "bool" | "f32" | "IconData"),
            (Some(ItemTy::Record(prop)), Some(f)) => {
                matches!(list(prop), Some(PropType::Record(fields)) if fields.get(f).is_some_and(copy))
            }
            _ => false,
        }
    }

    /// Whether `e` is a `Reactive` handle in the generated Rust. A valid
    /// `and`, `or`, `eq` or `ne` starts with its handle.
    fn live(&self, e: &Expr, sc: &Sc) -> bool {
        match e {
            Expr::Prop(p) => sc.item(p).is_none() && self.decl(p).is_some_and(|d| reach(self.def, d, self.p.manifest).is_handle()),
            Expr::Not(x) | Expr::IsSet(x) | Expr::IsEmpty(x) => self.live(x, sc),
            Expr::And(xs) | Expr::Or(xs) => xs.iter().any(|x| self.live(x, sc)),
            Expr::Eq(a, b) | Expr::Ne(a, b) => self.live(a, sc) || self.live(b, sc),
            Expr::Select(c, a, b) => self.live(c, sc) || self.live(a, sc) || self.live(b, sc),
            _ => false,
        }
    }

    /// Report the optional prop `p` read as a value where it may be unset.
    fn needs_value(&mut self, p: &str, sc: &Sc, at: &str) {
        if self.decl(p).is_some_and(|d| d.optional) && !sc.set.iter().any(|s| s == p) {
            self.err(at, format!("reads the optional prop `{p}` where it may be unset; put the node in an `if` on `is_set` of `{p}`"));
        }
    }

    /// A value given to the prop `decl` of the definition `d`, which takes
    /// one that changes when it is a `handle`; or to a native component's
    /// prop.
    fn passed(&mut self, e: &Expr, want: &Want, to: Option<(&Definition, &PropDecl, bool)>, sc: &Sc, at: &str) -> String {
        let live = self.live(e, sc);
        let Some((d, decl, handle)) = to else {
            return self.expr(e, want, sc, at);
        };
        if live && !handle {
            let why = if decl.default.is_some() || decl.optional {
                "it feeds a primitive prop that is read once, when it mounts"
            } else {
                "it has no default, and its type has none to start from; give it one"
            };
            self.err(at, format!("gives a value that changes to `{}` of `{}`, which is fixed: {why}", decl.name, d.name));
        }
        if !decl.optional {
            return self.expr(e, want, sc, at);
        }
        // An unset optional passes through as it is.
        if let Expr::Prop(p) = e {
            if self.decl(p).is_some_and(|d| d.optional) && !sc.set.contains(p) && sc.item(p).is_none() {
                self.prop_read(p, at);
                return p.clone();
            }
        }
        let v = self.expr(e, want, sc, at);
        // A fixed `Option<String>` converts from neither.
        if matches!(decl.ty, PropType::Text) && !live && !handle {
            return match e {
                Expr::Lit(_) => format!("Some({v}.into())"),
                Expr::Select(..) => format!("Some(({v}).into())"),
                _ => format!("Some({v})"),
            };
        }
        // `Reactive<Option<T>>` converts from a handle on a `T`, and from
        // text; any other plain value is wrapped.
        if live || matches!(decl.ty, PropType::Text) {
            v
        } else {
            format!("Some({v})")
        }
    }

    /// What the operands of a comparison with `a` and `b` are spelled as.
    fn compared(&self, a: &Expr, b: &Expr, sc: &Sc) -> Want {
        if let Some((t, _)) = self.choice_of(a, sc).or_else(|| self.choice_of(b, sc)) {
            return Want::Choice(t);
        }
        let integer = |e: &Expr| matches!(e, Expr::Prop(p) if sc.item(p).is_none() && self.decl(p).is_some_and(|d| d.integer));
        if integer(a) || integer(b) {
            Want::Int
        } else {
            Want::Any
        }
    }

    /// `a op b op …`, on a handle as `a.method(b)…`, on plain values with
    /// the operator.
    fn operands(&mut self, form: &str, method: &str, op: &str, xs: &[&Expr], want: &Want, sc: &Sc, at: &str) -> String {
        let first_live = xs.first().is_some_and(|x| self.live(x, sc));
        if !first_live {
            if let Some(x) = xs.iter().find(|x| self.live(x, sc)) {
                self.err(
                    at,
                    format!(
                        "`{form}` starts with a plain value, and `{}` after it changes: `.{method}(…)` is called on the prop, so put it first",
                        x.to_json()
                    ),
                );
            }
            // A comparison borrows both sides, so an item is read in place.
            // A call in it would also make the `if` around it a reactive
            // one, which moves what it reads.
            let sc = &Sc { in_place: true, ..sc.clone() };
            return xs.iter().map(|x| self.atom(x, want, sc, at)).collect::<Vec<_>>().join(op);
        }
        let mut out = self.atom(xs[0], want, sc, at);
        for x in &xs[1..] {
            let arg = self.expr(x, want, sc, at);
            out.push_str(&format!(".{method}({arg})"));
        }
        out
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
                self.needs_value(p, sc, at);
                self.prop_read(p, at);
                p.clone()
            }
            Expr::Item { name, field } => {
                if sc.item(name).is_none() {
                    self.err(at, format!("reads the loop item `{name}` outside its loop"));
                }
                let read = match field {
                    Some(f) if names::is_ident(f) => format!("{name}.{f}"),
                    Some(f) => {
                        self.err(at, format!("the field `{f}` is not an identifier"));
                        name.clone()
                    }
                    None => name.clone(),
                };
                // The row holds its item by value, so a second read of a
                // type that isn't `Copy` needs its own.
                let copy = self.is_copy(name, field.as_deref(), sc);
                if !copy {
                    self.item_read(name, field.as_deref(), false, at);
                }
                if sc.in_place || copy {
                    read
                } else {
                    format!("{read}.clone()")
                }
            }
            Expr::Arg { .. } => {
                self.err(at, "a payload inside a larger value: an argument is the payload, a field of it, or a value without it. Call a function with it instead");
                String::new()
            }
            Expr::Template(_) => {
                self.err(at, "a template outside `text`: f-strings are `text` content only");
                String::new()
            }
            Expr::Not(x) if self.live(x, sc) => format!("{}.not()", self.atom(x, &Want::Any, sc, at)),
            Expr::Not(x) => format!("!{}", self.atom(x, &Want::Any, sc, at)),
            Expr::And(xs) | Expr::Or(xs) => {
                let (form, op) = if matches!(e, Expr::And(_)) { ("and", " && ") } else { ("or", " || ") };
                if xs.len() < 2 {
                    self.err(at, "an `and`/`or` of fewer than two values");
                }
                let xs: Vec<&Expr> = xs.iter().collect();
                self.operands(form, form, op, &xs, &Want::Any, sc, at)
            }
            Expr::Eq(a, b) | Expr::Ne(a, b) => {
                let (form, op) = if matches!(e, Expr::Eq(..)) { ("eq", " == ") } else { ("ne", " != ") };
                let want = self.compared(a, b, sc);
                self.operands(form, form, op, &[a, b], &want, sc, at)
            }
            Expr::IsSet(x) => match &**x {
                Expr::Prop(p) if sc.item(p).is_none() => {
                    if self.decl(p).is_none() {
                        self.err(at, format!("reads `{p}`, which is not a prop"));
                    }
                    if sc.set.contains(p) {
                        self.err(at, format!("tests `{p}` again where it is already known to be set; drop the inner test"));
                    }
                    if self.decl(p).is_some_and(is_event) {
                        format!("{}.is_set()", param_name(self.def, p))
                    } else {
                        format!("{p}.is_some()")
                    }
                }
                x => format!("{}.is_some()", self.atom(x, &Want::Any, sc, at)),
            },
            Expr::IsEmpty(x) => format!("{}.is_empty()", self.atom(x, &Want::Any, sc, at)),
            Expr::Select(c, a, b) => {
                let want = match want {
                    Want::Any => self.choice_of(e, sc).map(|(t, _)| Want::Choice(t)).unwrap_or(Want::Any),
                    w => w.clone(),
                };
                // A branch gives its value away, comparison or not.
                let sc = &Sc { in_place: false, ..sc.clone() };
                if self.live(c, sc) {
                    let c = self.atom(c, &Want::Any, sc, at);
                    let (a, b) = (self.expr(a, &want, sc, at), self.expr(b, &want, sc, at));
                    return format!("{c}.select({a}, {b})");
                }
                if self.live(a, sc) != self.live(b, sc) {
                    self.err(at, "a `select` on a plain value picks between a value that changes and one that doesn't, which are different Rust types; use an `if` node");
                }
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

    /// `e` where an operand or a receiver goes. A chain of combinators
    /// needs no parens; one `and` or `or` inside another keeps them, so
    /// the nesting is written as it is.
    fn atom(&mut self, e: &Expr, want: &Want, sc: &Sc, at: &str) -> String {
        let s = self.expr(e, want, sc, at);
        let parens = match e {
            Expr::And(_) | Expr::Or(_) => true,
            Expr::Eq(..) | Expr::Ne(..) | Expr::Select(..) => !self.live(e, sc),
            _ => false,
        };
        if parens {
            format!("({s})")
        } else {
            s
        }
    }

    fn literal(&mut self, l: &Literal, want: &Want, at: &str) -> String {
        match l {
            Literal::Text(s) => names::string(s),
            Literal::Number(n) => {
                let n = n.as_f64().unwrap_or(0.0);
                let integer = match want {
                    Want::Int => true,
                    Want::Number(ty) => {
                        if let Err(why) = literal_number(ty, n) {
                            self.err(at, why);
                        }
                        !ty.starts_with('f')
                    }
                    _ => false,
                };
                number(n, integer)
            }
            Literal::Bool(b) => b.to_string(),
            Literal::Choice(k) => match want {
                Want::Choice(ty) => self.choice(ty, k, at).unwrap_or_default(),
                Want::RustChoice(ty) => match names::variant_of(k) {
                    Ok(v) => format!("{ty}::{v}"),
                    Err(e) => {
                        self.err(at, e);
                        String::new()
                    }
                },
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
        let mut imports = Imports::default();
        let surface = self.surface();
        if self.slot_fns.keys().any(|n| n != "navigate") {
            imports.add(&format!("{surface}::declarative_fn"));
        }
        for ty in self.slot_fns.values().flatten() {
            match (&ty.owner, ty.name.as_str()) {
                (Some(owner), name) if *owner != self.def.name => imports.add(&format!("super::{}::{name}", names::snake_case(owner))),
                (None, "IconData" | "ImageSource") => imports.add(&format!("{surface}::{}", ty.name)),
                (None, name) if self.p.options.tone_ref.ends_with(&format!("::{name}")) => imports.add(&self.p.options.tone_ref),
                _ => {}
            }
        }
        let mut out = format!(
            "//! Hand-written functions [`super::{m}`] calls. design-mcp writes this file once, as stubs, and never again: it's yours.\n\n",
            m = self.module
        );
        for line in imports.lines() {
            out.push_str(&format!("{line}\n"));
        }
        out.push_str(&format!("#[allow(unused_imports)]\nuse super::{}::*;\n", self.module));
        for (name, tys) in &self.slot_fns {
            let params: Vec<String> = tys.iter().enumerate().map(|(i, t)| format!("_arg{i}: {}", t.name)).collect();
            let doc = if name == "navigate" {
                "/// Go to the app route with this id (`\"back\"` goes back).".to_string()
            } else {
                format!("/// Called by [`super::{}::{}`].\n#[declarative_fn]", self.module, self.def.name)
            };
            out.push_str(&format!("\n{doc}\npub fn {name}({}) {{\n    todo!(\"{name}\")\n}}\n", params.join(", ")));
        }
        File { path: format!("{}_slots.rs", self.module), text: out }
    }
}

/// One parameter, with its docs.
fn param_line(p: &PropDecl, attrs: &[String], name: &str, ty: &str) -> String {
    let mut out = String::new();
    for line in p.doc.lines() {
        out.push_str(&doc_line("    ", line));
    }
    let attr = if attrs.is_empty() { String::new() } else { format!("#[prop({})] ", attrs.join(", ")) };
    out.push_str(&format!("    {attr}{name}: {ty},\n"));
    out
}

/// Whether `p` is an `Event` in the generated Rust.
fn is_event(p: &PropDecl) -> bool {
    matches!(p.ty, PropType::Event(_)) && p.name.starts_with("on_")
}

/// One more than the highest argument index `a` reads.
fn max_arg(a: &Action) -> usize {
    let mut max = 0;
    let mut see = |e: &Expr| {
        e.walk(&mut |x| {
            if let Expr::Arg { index: i, .. } = x {
                max = max.max(i + 1);
            }
        })
    };
    match a {
        Action::Emit { args, .. } | Action::Registered { args, .. } | Action::Call { args, .. } => args.iter().for_each(&mut see),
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

    use super::super::{Options, Project, RustComponent};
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

    /// `body` in a definition `Chart` with a choice prop and an event, that
    /// can place `idea_ui::Rule`, `idea_ui::Pad` (not declarative) and the
    /// project's own `app::Badge`.
    fn with_rust(body: &str) -> Result<String, String> {
        let m = design_manifest::generate();
        let load = |json: &str| Definition::load(json).unwrap();
        let def = load(&format!(
            r#"{{"format":3,"kind":"component","name":"Chart","props":[{{"name":"size","type":{{"choice":["sm","lg"]}},"default":{{"choice":"sm"}}}},
                {{"name":"on","type":"bool"}},{{"name":"label","type":"text"}},{{"name":"on_pick","type":{{"event":["text"]}}}}],"body":[{body}]}}"#
        ));
        let rule = load(
            r#"{"format":3,"kind":"component","name":"Rule","props":[{"name":"axis","type":{"choice":["horizontal","vertical"]}},
                {"name":"align","type":{"choice":["left","right"]},"optional":true},{"name":"size","type":{"choice":["sm","lg"]}},
                {"name":"text","type":"text","optional":true},{"name":"id","type":"text","optional":true},
                {"name":"on_pick","type":{"event":["text"]}}],"body":[]}"#,
        );
        let badge = load(r#"{"format":3,"kind":"component","name":"Badge","props":[{"name":"text","type":"text"}],"body":[]}"#);
        let map = |pairs: &[(&str, &str)]| pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect::<BTreeMap<_, _>>();
        let rust = BTreeMap::from([
            (
                "idea_ui::Rule".to_string(),
                RustComponent {
                    import: "idea_ui::Rule".into(),
                    definition: Some(rule),
                    choices: map(&[("axis", "idea_ui::RuleAxis"), ("align", "runtime_core::TextAlign"), ("size", "idea_ui::ChartSize")]),
                    reactive: ["text".to_string()].into(),
                },
            ),
            (
                "idea_ui::Pad".to_string(),
                RustComponent { import: "idea_ui::pad::Pad".into(), choices: map(&[("tone", "idea_ui::pad::PadTone")]), ..RustComponent::default() },
            ),
            (
                "app::Badge".to_string(),
                RustComponent { import: "crate::ui::badge::Badge".into(), definition: Some(badge), ..RustComponent::default() },
            ),
        ]);
        let p = Project {
            manifest: &m,
            tokens: None,
            themes: &[],
            definitions: BTreeMap::from([(def.name.clone(), &def)]),
            options: Options { rust, ..Options::default() },
        };
        generate_definition(&def, &p, &["x.component.json"]).map(|f| f.module.text)
    }

    #[test]
    fn a_library_component_is_placed_by_its_import_with_its_own_types() {
        let text = with_rust(
            r#"{"id":"r","c":"idea_ui::Rule","props":{"axis":{"choice":"vertical"},"align":{"choice":"left"},"size":{"choice":"lg"},
                    "text":{"prop":"label"},"id":{"text":"rule"},"on_pick":{"emit":"on_pick"}}},
               {"id":"p","c":"idea_ui::Pad","native":true,"props":{"tone":{"choice":"soft"}}},
               {"id":"b","c":"app::Badge","props":{"text":{"text":"New"}}}"#,
        )
        .unwrap();
        for line in [
            "use idea_ui::{ChartSize as IdeaUiChartSize, Rule, RuleAxis};",
            "use idea_ui::pad::{Pad, PadTone};",
            "use crate::ui::badge::Badge;",
            "axis = RuleAxis::Vertical",
            "align = Some(TextAlign::Left)",
            "size = IdeaUiChartSize::Lg",
            "text = label",
            r#"id = Some("rule".into())"#,
            "on_pick = pick",
            "Pad(tone = PadTone::Soft)",
            r#"Badge(text = "New")"#,
        ] {
            assert!(text.contains(line), "{line} in\n{text}");
        }
        assert!(text.contains("TextAlign, ") || text.contains("TextAlign}"), "from the surface: {text}");
    }

    #[test]
    fn a_value_a_library_type_cant_hold_is_refused() {
        let refused = |props: &str, why: &str| {
            let e = with_rust(&format!(r#"{{"id":"r","c":"idea_ui::Rule","props":{{{props}}}}}"#)).expect_err("refused");
            assert!(e.contains(why), "{e}");
        };
        refused(r#""size":{"prop":"size"}"#, "`Rule`'s `size` has a type of its own in Rust");
        refused(r#""id":{"prop":"label"}"#, "gives a value that changes to `id` of `Rule`");
        let e = with_rust(r#"{"id":"p","c":"idea_ui::Pad","native":true,"props":{"tone":{"prop":"size"}}}"#).expect_err("refused");
        assert!(e.contains("`Pad`'s `tone` has a type of its own in Rust"), "{e}");
    }

    /// A framework enum's prop takes the component's own choice in a
    /// drawing, and no Rust type is both.
    #[test]
    fn a_choice_prop_given_to_a_framework_enum_is_refused() {
        refused(
            r#"{"format":3,"kind":"component","name":"Go","props":[{"name":"target","type":{"choice":["auto","new_tab"]}}],"body":[
                {"id":"l","c":"link","props":{"external":{"text":"https://example.com"},"target":{"prop":"target"}}}]}"#,
            "a `GoTarget` where `link` takes a `LinkTarget`",
        );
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
        assert!(text.contains("view(style = ChipStyles::root().set(tone).overridden(styles.root.as_ref()))"), "{text}");
    }

    /// The short name of an event is used only where nothing else has it, and
    /// an event declared without `on_` stays a callback prop, whose name
    /// `Event` would change.
    #[test]
    fn an_event_takes_the_short_name_when_it_is_free() {
        let event = |name: &str| format!(r#"{{"name":"{name}","type":{{"event":["text"]}},"optional":true}}"#);
        let text = body_of(
            &[event("on_change"), event("on_open"), event("on_type"), event("on_save"), event("on_tag"), event("on_navigate"), event("pick"),
              r#"{"name":"open","type":"bool"},{"name":"tags","type":{"list":"text"}}"#.into()].join(","),
            r#"{"id":"a","c":"pressable","props":{"on_click":[{"call":"save"},{"emit":"pick","args":[{"text":"x"}]}]}},
               {"id":"f","for":{"prop":"tags"},"as":"tag","body":[]}"#,
        )
        .unwrap();
        for line in [
            "    change: Event<String>,",
            "    on_open: Event<String>,",
            "    on_type: Event<String>,",
            "    on_save: Event<String>,",
            "    on_tag: Event<String>,",
            "    on_navigate: Event<String>,",
            "    pick: Option<Rc<dyn Fn(String)>>,",
            "pressable(on_click = [save(), pick(\"x\")])",
        ] {
            assert!(text.contains(line), "{line} in\n{text}");
        }
    }

    /// What a handler can't be written as is refused by name, never written
    /// as code that doesn't compile.
    #[test]
    fn handlers_with_no_rust_spelling_are_refused() {
        let events = r#"{"name":"rows","type":{"list":{"record":{"id":"text"}}},"default":{"list":[]}},
            {"name":"count","type":"number","integer":true},{"name":"save","type":"text"},{"name":"nick","type":"text","optional":true},
            {"name":"on_pick","type":{"event":[{"record":{"id":"text"}}]}},{"name":"on_count","type":{"event":["number"]},"updates":"count"},
            {"name":"on_flag","type":{"event":["bool"]}},{"name":"on_text","type":{"event":["text"]}}"#;
        let refused = |control: &str, handler: &str, why: &str| {
            let e = body_of(events, &format!(r#"{{"id":"a","c":"{control}","props":{{{handler}}}}}"#)).expect_err(handler);
            assert!(e.contains(why), "{e}");
        };
        refused("toggle", r#""on_change":{"emit":"on_flag","args":[{"not":{"arg":0}}]}"#, "a payload inside a larger value");
        refused("slider", r#""on_change":{"emit":"on_count"}"#, "gives a Rust `f32` to `on_count`, which carries a `i32`");
        refused("pressable", r#""on_click":{"call":"save"}"#, "calls `save` where a prop or a loop item has that name");
        refused("pressable", r#""on_click":{"call":"action::x"}"#, "is not the path of a function");
        refused("pressable", r#""on_click":{"emit":"on_text","args":[{"prop":"nick"}]}"#, "reads the optional prop `nick`");
        refused("pressable", r#""on_click":{"toggle":{"state":"open"}}"#, "pass 2");
    }

    /// Two components that place each other and pass an event on still end
    /// with a type.
    #[test]
    fn events_passed_around_in_a_circle_have_a_type() {
        let text = body_of(
            r#"{"name":"on_pick","type":{"event":[{"record":{"id":"text"}}]},"optional":true}"#,
            r#"{"id":"a","c":"app::A","props":{"on_pick":{"emit":"on_pick"}}}"#,
        )
        .unwrap();
        assert!(text.contains("pick: Event<AOnPickArg0>,") && text.contains("A(on_pick = pick)"), "{text}");
    }

    /// A definition of `props` and `body`, generated.
    fn body_of(props: &str, body: &str) -> Result<String, String> {
        generate(&format!(r#"{{"format":3,"kind":"component","name":"A","props":[{props}],"body":[{body}]}}"#))
    }

    const FLAGS: &str = r#"{"name":"a","type":"bool"},{"name":"b","type":"bool"},{"name":"t","type":"text"},
        {"name":"u","type":"text","optional":true},
        {"name":"rows","type":{"list":{"record":{"id":"text","name":"text","on":"bool"}}},"default":{"list":[]}}"#;

    /// Each 5.6 form over a prop is its combinator (D-39), and over loop
    /// items the plain operator.
    #[test]
    fn expressions_over_props_are_combinators_and_over_items_plain() {
        let cond = |e: &str| {
            let text = body_of(FLAGS, &format!(r#"{{"id":"i","if":{e},"then":[]}}"#)).unwrap();
            let line = text.lines().find(|l| l.trim_start().starts_with("if ")).unwrap().trim();
            line.trim_start_matches("if ").trim_end_matches(" {").to_string()
        };
        for (e, rust) in [
            (r#"{"not":{"prop":"a"}}"#, "a.not()"),
            (r#"{"and":[{"prop":"a"},{"prop":"b"},{"is_set":{"prop":"u"}}]}"#, "a.and(b).and(u.is_some())"),
            (r#"{"or":[{"not":{"is_empty":{"prop":"t"}}},{"and":[{"prop":"a"},{"prop":"b"}]}]}"#, "t.is_empty().not().or(a.and(b))"),
            (r#"{"eq":[{"prop":"t"},{"text":"x"}]}"#, r#"t.eq("x")"#),
            (r#"{"ne":[{"prop":"a"},{"prop":"b"}]}"#, "a.ne(b)"),
            (r#"{"not":{"or":[{"prop":"a"},{"prop":"b"}]}}"#, "(a.or(b)).not()"),
        ] {
            assert_eq!(cond(e), rust);
        }
        let text = body_of(
            FLAGS,
            r#"{"id":"f","for":{"prop":"rows"},"as":"r","key":{"item":"r","field":"id"},"body":[
                {"id":"i","if":{"and":[{"not":{"item":"r","field":"on"}},{"eq":[{"item":"r","field":"id"},{"item":"r","field":"name"}]}]},"then":[
                    {"id":"t","c":"text","props":{"content":{"item":"r","field":"name"}}}]},
                {"id":"u","c":"text","props":{"content":{"select":[{"item":"r","field":"on"},{"item":"r","field":"id"},{"item":"r","field":"name"}]}}}]}"#,
        )
        .unwrap();
        for line in [
            "#[prop(default = vec![], reactive)] rows: Vec<ARowsItem>,",
            "for r in rows, key = r.id.clone() {",
            "if !r.on && (r.id == r.name) {",
            "text { r.name.clone() }",
            "text { (if r.on { r.id.clone() } else { r.name.clone() }) }",
        ] {
            assert!(text.contains(line), "{line} in\n{text}");
        }
    }

    /// A prop is static only when it has to be: its type has no default, or
    /// a primitive reads it once.
    #[test]
    fn a_prop_is_a_handle_unless_its_type_has_no_default_or_it_is_read_once() {
        let text = body_of(
            r#"{"name":"label","type":"text"},{"name":"glyph","type":"icon"},{"name":"mode","type":{"choice":["one","two"]}},
               {"name":"focus","type":"bool"},{"name":"tags","type":{"list":"text"}}"#,
            r#"{"id":"i","c":"text_input","props":{"autofocus":{"prop":"focus"}}}"#,
        )
        .unwrap();
        for line in [
            "    label: String,",
            "#[prop(required)] glyph: IconData,",
            "#[prop(required)] mode: AMode,",
            "#[prop(static)] focus: bool,",
            "#[prop(reactive)] tags: Vec<String>,",
        ] {
            assert!(text.contains(line), "{line} in\n{text}");
        }
    }

    #[test]
    fn a_live_value_with_no_place_to_go_is_refused() {
        let refused = |body: &str, why: &str| {
            let e = body_of(FLAGS, body).expect_err("refused");
            assert!(e.contains(why), "{e}");
        };
        // A plain value first: `.eq` is called on the handle.
        refused(r#"{"id":"i","if":{"eq":[{"text":"x"},{"prop":"t"}]},"then":[]}"#, "`.eq(…)` is called on the prop, so put it first");
        refused(r#"{"id":"t","c":"text","props":{"content":{"prop":"u"}}}"#, "put the node in an `if` on `is_set` of `u`");
        refused(
            r#"{"id":"i","if":{"is_set":{"prop":"u"}},"then":[{"id":"j","if":{"is_set":{"prop":"u"}},"then":[]}]}"#,
            "already known to be set",
        );
        // Into a prop that is fixed per use.
        let m = design_manifest::generate();
        let icon = Definition::load(
            r#"{"format":3,"kind":"component","name":"Icon","props":[{"name":"mode","type":{"choice":["one","two"]}}],"body":[]}"#,
        )
        .unwrap();
        let def = Definition::load(
            r#"{"format":3,"kind":"component","name":"A","props":[{"name":"a","type":"bool"}],"body":[
                {"id":"i","c":"app::Icon","props":{"mode":{"select":[{"prop":"a"},{"choice":"one"},{"choice":"two"}]}}}]}"#,
        )
        .unwrap();
        let p = Project {
            manifest: &m,
            tokens: None,
            themes: &[],
            definitions: BTreeMap::from([("Icon".to_string(), &icon), ("A".to_string(), &def)]),
            options: Options::default(),
        };
        let e = generate_definition(&def, &p, &["a"]).expect_err("refused");
        assert!(e.contains("`mode` of `Icon`, which is fixed: it has no default, and its type has none to start from; give it one"), "{e}");
    }

    /// `ui!` builds a branch that follows a handle in a `move` closure, so
    /// an item value it reads is gone afterwards: codegen says so rather
    /// than write a module that doesn't compile.
    #[test]
    fn an_item_value_read_again_after_a_live_branch_is_refused() {
        let row = |body: &str| {
            body_of(FLAGS, &format!(r#"{{"id":"f","for":{{"prop":"rows"}},"as":"r","key":{{"item":"r","field":"id"}},"body":[{body}]}}"#))
        };
        let name = |id: &str| format!(r#"{{"id":"{id}","c":"text","props":{{"content":{{"item":"r","field":"name"}}}}}}"#);
        let when = |c: &str, a: &str, b: &str| format!(r#"{{"id":"w","if":{c},"then":[{a}],"else":[{b}]}}"#);
        let a = r#"{"prop":"a"}"#;
        let set = r#"{"is_set":{"prop":"u"}}"#;

        row(&format!("{},{}", name("x"), when(a, &name("y"), ""))).expect("read before the branch");
        row(&when(set, &name("x"), &name("y"))).expect("an `if let`'s branches share a closure");
        row(&format!("{},{}", when(r#"{"item":"r","field":"on"}"#, &name("x"), &name("y")), name("z"))).expect("a plain `if`");

        let taken = "already took it";
        for body in [
            format!("{},{}", when(a, &name("x"), ""), name("y")),
            when(a, &name("x"), &name("y")),
            format!("{},{}", when(set, &name("x"), ""), name("y")),
            when(r#"{"eq":[{"prop":"t"},{"item":"r","field":"name"}]}"#, &name("x"), ""),
        ] {
            let e = row(&body).expect_err("refused");
            assert!(e.contains("reads the loop item `r.name`") && e.contains(taken), "{e}");
        }
        let nested = when(a, &when(r#"{"prop":"b"}"#, &name("x"), "").replace("\"w\"", "\"v\""), "");
        let e = row(&nested).expect_err("refused");
        assert!(e.contains("inside a node that changes, within another"), "{e}");
    }

    const PILL: &str = r#"{"format":3,"kind":"component","name":"Pill",
        "props":[{"name":"on","type":"bool","default":{"bool":false}},{"name":"test_id","type":"text","optional":true}],
        "sheets":{"root":{"base":{"opacity":{"number":1}}},"dot":{"base":{"opacity":{"number":1}}}},
        "body":[{"id":"r","c":"view","props":{"style":{"sheet":"root"},"test_id":{"prop":"test_id"}},"children":[
          {"id":"i","if":{"prop":"on"},"then":[{"id":"d","c":"view","props":{"style":{"sheet":"dot"}}}]}]}]}"#;

    /// Any slot of a definition can be restyled per use, so its component
    /// takes `styles` and every binding applies it. A definition without
    /// sheets has nothing to restyle.
    #[test]
    fn a_component_with_sheets_takes_styles_and_applies_it_everywhere() {
        let text = generate(PILL).unwrap();
        for s in [
            "#[prop(static)] styles: PillSlotStyles,",
            "#[prop(static)] test_id: Option<String>,",
            "view(style = PillStyles::root().overridden(styles.root.as_ref()), test_id = test_id)",
            "view(style = PillStyles::dot().overridden(styles.dot.as_ref()))",
        ] {
            assert!(text.contains(s), "`{s}` in {text}");
        }
        let bare = generate(r#"{"format":3,"kind":"component","name":"A","props":[],"body":[{"id":"v","c":"view"}]}"#).unwrap();
        assert!(!bare.contains("styles"), "{bare}");

        refused(&PILL.replace(r#""name":"on""#, r#""name":"styles""#).replace(r#"{"prop":"on"}"#, r#"{"prop":"styles"}"#), "rename the prop");
        refused(&PILL.replace(r#""test_id":{"prop":"test_id"}"#, r#""test_id":{"text":"pill"}"#), "optional text prop's value");
    }

    /// A fixed text prop is a `String` the body can give away once, which
    /// rustc would report in the generated file.
    #[test]
    fn a_fixed_text_prop_read_twice_or_inside_a_changing_node_is_refused() {
        let twice = PILL.replace(r#""props":{"style":{"sheet":"dot"}}"#, r#""props":{"style":{"sheet":"dot"},"test_id":{"prop":"test_id"}}"#);
        refused(&twice, "only one node may read it");
        let inside = twice.replace(r#"{"sheet":"root"},"test_id":{"prop":"test_id"}"#, r#"{"sheet":"root"}"#);
        assert_ne!(inside, twice);
        refused(&inside, "none inside a node that changes");
    }
}
