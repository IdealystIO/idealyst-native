//! The vocabulary a model is checked against: what the project's catalog
//! offers, in model terms.
//!
//! The preview host builds it from the catalog of the build it runs (so it
//! always matches the components the previews render) and serves it as
//! JSON. [`Control`] and [`ControlValue`] mirror
//! `runtime_core::previews::{Control, ControlValue}` field for field and
//! share their serde shape, so a component's `"controls"` in the catalog
//! parse here unchanged; the host's tests pin the two together.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// How a prop is edited (the preview layer's `Control`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "of", rename_all = "snake_case")]
pub enum Control {
    Text,
    Bool,
    Number { min: Option<f64>, max: Option<f64>, step: f64, integer: bool },
    Choice(Vec<String>),
    Optional { inner: Box<Control>, example: Option<Box<ControlValue>> },
    Group(Vec<(String, Control)>),
    Handler,
    Element { lazy: bool },
    List { item: Box<Control> },
    Anchor,
}

/// The value a [`Control`] holds (the preview layer's `ControlValue`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "of", rename_all = "snake_case")]
pub enum ControlValue {
    Text(String),
    Bool(bool),
    Number(f64),
    Choice(String),
    Optional(Option<Box<ControlValue>>),
    Group(Vec<ControlValue>),
    Handler,
    /// A handler the model names by id: a live render runs its actions.
    HandlerId(String),
    List(Vec<ControlValue>),
    Anchor,
}

impl Control {
    /// Whether this is a region (an `Element`, `Slot`, or an optional one).
    pub fn is_region(&self) -> bool {
        match self {
            Control::Element { .. } => true,
            Control::Optional { inner, .. } => matches!(**inner, Control::Element { .. }),
            _ => false,
        }
    }

    /// Whether this is a callback (or an optional one).
    pub fn is_handler(&self) -> bool {
        match self {
            Control::Handler => true,
            Control::Optional { inner, .. } => matches!(**inner, Control::Handler),
            _ => false,
        }
    }

    /// The value this control holds when nothing sets it: what a record
    /// part the model leaves out is built from.
    pub fn zero(&self) -> ControlValue {
        match self {
            Control::Text => ControlValue::Text(String::new()),
            Control::Bool => ControlValue::Bool(false),
            Control::Number { min, .. } => ControlValue::Number(min.unwrap_or(0.0).max(0.0)),
            Control::Choice(keys) => ControlValue::Choice(keys.first().cloned().unwrap_or_default()),
            Control::Optional { .. } => ControlValue::Optional(None),
            Control::Group(parts) => ControlValue::Group(parts.iter().map(|(_, c)| c.zero()).collect()),
            Control::Handler => ControlValue::Handler,
            Control::Element { .. } => ControlValue::Text(String::new()),
            Control::List { .. } => ControlValue::List(Vec::new()),
            Control::Anchor => ControlValue::Anchor,
        }
    }
}

/// Which palette tier a component belongs to (§2.2 of the proposal).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tier {
    /// idea-ui and the layout kit: the design system.
    Kit,
    /// The app's own `#[component]`s.
    Project,
    /// Lowercase primitives styled with project sheets.
    Primitives,
    /// Hand-written element slots.
    Code,
}

impl Tier {
    pub fn as_str(self) -> &'static str {
        match self {
            Tier::Kit => "kit",
            Tier::Project => "project",
            Tier::Primitives => "primitives",
            Tier::Code => "code",
        }
    }
}

/// The crates whose components are the kit tier.
pub const KIT_CRATES: &[&str] = &["idea_ui", "idea_ui_layout", "idea_ui_nav"];

/// Client arguments in declaration order, excluding request extractors.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ServerFn {
    pub args: Vec<(String,String)>,
    pub collection: bool,
}

/// What a model can use, served by the preview host.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Vocabulary {
    /// The schema version of this document.
    pub format: u32,
    /// The project crate the vocabulary was built for (its components are
    /// the `project` tier and are imported through `crate::`).
    #[serde(default)]
    pub project: String,
    /// The crate the project's code takes the framework's author surface
    /// from (`component`, `ui`, `signal`, `Element`…): `idealyst` for an
    /// app made by `idealyst new`, which depends on nothing else, or
    /// `runtime_core`. The host can't see the project's manifest, so the
    /// MCP sets it; empty means `runtime_core`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub surface: String,
    /// Version of each component crate, by crate name.
    #[serde(default)]
    pub crates: BTreeMap<String, String>,
    pub components: Vec<ComponentSpec>,
    #[serde(default)]
    pub server_fns: BTreeMap<String, ServerFn>,
    #[serde(default)]
    pub tokens: Vec<TokenSpec>,
    #[serde(default)]
    pub sheets: BTreeMap<String, SheetSpec>,
    #[serde(default)]
    pub icons: Vec<IconSpec>,
    /// Each `#[declarative_fn]`: what a format-3 handler may call.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub functions: Vec<FnSpec>,
    /// Each `StyleRules` property and the kind of value it takes
    /// (`Color`, `Length`, `Number`, …).
    #[serde(default)]
    pub style_properties: BTreeMap<String, String>,
    /// Each component crate's public names: defining path → the path a
    /// caller imports (`idea_ui::components::button::Button` →
    /// `idea_ui::Button`), by crate name. Filled by the MCP from the
    /// crates' sources; a path missing here is imported as defined.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub exports: BTreeMap<String, BTreeMap<String, String>>,
}

/// A function marked `#[declarative_fn]`, which a format-3 definition's
/// handler calls as `{"call": path}` or `{"action": action}`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FnSpec {
    /// Its defining path (`my_app::actions::save`).
    pub path: String,
    /// The dotted action name (`toast.show`), or empty.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub action: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub doc: String,
    /// Each argument's name and type, in order.
    #[serde(default)]
    pub args: Vec<(String, crate::v3::PropType)>,
    /// Each argument's Rust number type (`u32`), or empty; `args` says only
    /// "number" ([`crate::v3::check::Scope::number_types`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub numbers: Vec<String>,
}

/// A project sheet with a native preview factory.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SheetSpec {
    pub module_path: String,
    pub name: String,
    pub vocabulary: String,
    pub file: String,
}

/// The vocabulary format this crate reads and the host writes.
pub const VOCABULARY_FORMAT: u32 = 1;

/// A component a model can place.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ComponentSpec {
    /// `<crate>::<Name>`: what a node's `c` names.
    pub path: String,
    pub name: String,
    /// `module_path!()` where it is declared.
    pub module_path: String,
    /// The source file it is declared in (`file!()`).
    #[serde(default)]
    pub file: String,
    pub tier: Tier,
    #[serde(default)]
    pub doc: String,
    /// Its controlled props, in declaration order.
    pub fields: Vec<FieldSpec>,
    /// Its restyle slots, when it has a `component_styles!`.
    #[serde(default)]
    pub styles: Option<StylesSpec>,
}

impl ComponentSpec {
    pub fn field(&self, name: &str) -> Option<&FieldSpec> {
        self.fields.iter().find(|f| f.name == name)
    }

    /// The field that takes the component's children.
    pub fn children_field(&self) -> Option<&FieldSpec> {
        self.fields.iter().find(|f| f.children)
    }

    /// The handler a controlled component reports edits of its two-way
    /// prop `bound` through: `on_change: Fn(T)` beside the component's one
    /// `Signal<T>` prop. The kit's controls (`Field`, `Switch`, `Select`,
    /// `Checkbox`, …) read `value` and never write it; each edit comes
    /// back through `on_change`, whose default does nothing. So a `bind`
    /// writes its state from here, or the control ignores input. `None`
    /// when the component has no such pair (its `Signal` is written by the
    /// component itself, or two props carry the same type).
    pub fn edits_through(&self, bound: &str) -> Option<&FieldSpec> {
        let (Binding::TwoWay, carried) = self.field(bound)?.binding() else { return None };
        let same_type = self.fields.iter().filter(|f| f.binding() == (Binding::TwoWay, carried.clone())).count();
        let on_change = self.field("on_change")?;
        let plain = normalize_type(&on_change.type_name);
        let is_fn = plain.starts_with("Rc<dynFn(") || plain.starts_with("Handler<dynFn(");
        (same_type == 1 && is_fn && fn_args(&on_change.type_name) == [carried]).then_some(on_change)
    }
}

/// A value-type record a prop takes (`idea_ui_layout::Action`), as
/// [`Vocabulary::record`] finds it.
#[derive(Clone, Debug, PartialEq)]
pub struct RecordSpec {
    /// What a model's `{"record": …}` names.
    pub path: String,
    /// Its parts, in order, each with its control.
    pub parts: Vec<(String, Control)>,
    /// The props that take it (`idea_ui_layout::PageHeader.actions`).
    pub used_by: Vec<String>,
}

/// A record control's parts: a group, or the group a list, an optional
/// or a list of optionals holds.
fn record_parts(control: &Control) -> Option<&Vec<(String, Control)>> {
    match control {
        Control::Group(parts) => Some(parts),
        Control::List { item } => record_parts(item),
        Control::Optional { inner, .. } => record_parts(inner),
        _ => None,
    }
}

/// The record type a prop type carries: `Vec<idea_ui_layout::Action>` →
/// `Action`, `Option<Crumb>` → `Crumb`.
pub fn record_name(type_name: &str) -> Option<String> {
    let mut t = normalize_type(type_name);
    for wrapper in ["Reactive<", "LiveValue<", "Vec<", "Option<"] {
        while let Some(inner) = t.strip_prefix(wrapper).and_then(|r| r.strip_suffix('>')) {
            t = inner.to_string();
        }
    }
    (!t.is_empty() && t.chars().all(|c| c.is_alphanumeric() || c == '_')).then_some(t)
}

/// One controlled prop (the preview layer's `FieldSpec`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FieldSpec {
    pub name: String,
    /// The field's type as written (`Reactive<String>`, `Signal<bool>`).
    #[serde(rename = "type")]
    pub type_name: String,
    pub control: Control,
    /// The value the preview starts from.
    pub initial: ControlValue,
    /// The value the component gets when the prop is left out.
    pub default: ControlValue,
    #[serde(default)]
    pub children: bool,
}

impl FieldSpec {
    /// How this prop takes state, and the type it carries.
    pub fn binding(&self) -> (Binding, String) {
        binding_of(&self.type_name)
    }
}

/// A component's restyle slots.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StylesSpec {
    /// The per-instance override type (`ButtonSlotStyles`).
    pub slot_styles: String,
    /// Where it is declared, for its import.
    pub module_path: String,
    pub slots: Vec<SlotSpec>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SlotSpec {
    pub name: String,
    /// The properties the component's own sheet sets in this slot.
    #[serde(default)]
    pub properties: Vec<String>,
}

/// A style token.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TokenSpec {
    /// Dotted path (`spacing.md`): what `{"token": …}` names.
    pub path: String,
    /// Registry key (`spacing-md`).
    pub name: String,
    /// `Color`, `Length` or `Number`.
    pub value_type: String,
    /// The token vocabulary it belongs to (`IdeaThemeRef`).
    #[serde(default)]
    pub vocabulary: String,
}

/// An icon from a registered set.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct IconSpec {
    /// `<set>::<name>` (`lucide::pencil`): what `{"icon": …}` names.
    pub path: String,
    /// The Rust constant (`icons_lucide::PENCIL`).
    pub ident: String,
    /// The key the preview's icon choice uses for it.
    pub choice: String,
}

impl Vocabulary {
    pub fn parse(json: &str) -> Result<Vocabulary, String> {
        let v: Vocabulary = serde_json::from_str(json).map_err(|e| format!("vocabulary: {e}"))?;
        if v.format != VOCABULARY_FORMAT {
            return Err(format!(
                "vocabulary format {} is not {VOCABULARY_FORMAT}: the host and this server are different versions",
                v.format
            ));
        }
        Ok(v)
    }

    /// The path a caller imports `defining` by: its crate's public name
    /// for it, or the defining path.
    ///
    /// The defining crate's own name for it wins; otherwise a crate that
    /// re-exports it (idea-ui re-exports idea-theme's `tone`), kit crates
    /// first.
    /// The crate generated code imports the author surface from.
    pub fn surface(&self) -> &str {
        if self.surface.is_empty() {
            "runtime_core"
        } else {
            &self.surface
        }
    }

    pub fn public_path(&self, defining: &str) -> String {
        let krate = defining.split("::").next().unwrap_or(defining);
        let own = self.exports.get(krate).and_then(|e| e.get(defining));
        let kit = KIT_CRATES.iter().filter_map(|k| self.exports.get(*k)).find_map(|e| e.get(defining));
        let any = || self.exports.values().find_map(|e| e.get(defining));
        own.or(kit).or_else(any).cloned().unwrap_or_else(|| defining.to_string())
    }

    pub fn component(&self, path: &str) -> Option<&ComponentSpec> {
        self.components.iter().find(|c| c.path == path)
    }

    pub fn token(&self, path: &str) -> Option<&TokenSpec> {
        self.tokens.iter().find(|t| t.path == path)
    }

    pub fn icon(&self, path: &str) -> Option<&IconSpec> {
        self.icons.iter().find(|i| i.path == path)
    }

    /// The value-type record `path` names (`idea_ui_layout::Action`, or
    /// just `Action`): a type a model writes as `{"record": path, part:
    /// value…}`. Records aren't components; they are known by the props
    /// that take them, a group control or a list of one, so the parts come
    /// from the first such prop and the path from its component's crate.
    pub fn record(&self, path: &str) -> Option<RecordSpec> {
        // A path names its crate first (`idea_ui_layout::action::Action`
        // too): another crate's record of the same name is not this one. A
        // bare name is the project's own record, or else the only crate's
        // that has one.
        let (asked, name) = match path.split_once("::") {
            Some((krate, rest)) => (Some(krate), rest.rsplit_once("::").map_or(rest, |(_, n)| n)),
            None => (None, path),
        };
        let mut found: BTreeMap<&str, RecordSpec> = BTreeMap::new();
        for c in &self.components {
            let krate = c.path.split("::").next().unwrap_or_default();
            if asked.is_some_and(|a| a != krate) {
                continue;
            }
            for f in &c.fields {
                let Some(parts) = record_parts(&f.control) else { continue };
                if record_name(&f.type_name).as_deref() != Some(name) {
                    continue;
                }
                let spec = found.entry(krate).or_insert_with(|| RecordSpec {
                    path: format!("{krate}::{name}"),
                    parts: parts.clone(),
                    used_by: Vec::new(),
                });
                spec.used_by.push(format!("{}.{}", c.path, f.name));
            }
        }
        match found.remove(self.project.as_str()) {
            Some(own) => Some(own),
            None if found.len() == 1 => found.into_values().next(),
            None => None,
        }
    }

    /// Rename each crate namespace in the component and function paths, from
    /// the name the crate has to the name the app's `Cargo.toml` gives it
    /// (`renames`: crate → the app's name). `module_path` keeps the crate's
    /// own name: it is what the compiled previews are registered under.
    pub fn rename_crates(&mut self, renames: &BTreeMap<String, String>) {
        let rename = |path: &mut String| {
            if let Some((krate, rest)) = path.split_once("::") {
                if let Some(new) = renames.get(krate) {
                    *path = format!("{new}::{rest}");
                }
            }
        };
        self.components.iter_mut().for_each(|c| rename(&mut c.path));
        self.functions.iter_mut().for_each(|f| rename(&mut f.path));
        self.components.sort_by(|a, b| (a.tier, &a.path).cmp(&(b.tier, &b.path)));
    }

    /// Component paths close to `path` (same name in another crate, or a
    /// near spelling): what an "unknown component" error suggests.
    pub fn suggest(&self, path: &str) -> Vec<String> {
        let name = path.rsplit("::").next().unwrap_or(path).to_ascii_lowercase();
        let mut out: Vec<String> = self
            .components
            .iter()
            .filter(|c| {
                let n = c.name.to_ascii_lowercase();
                n == name || n.contains(&name) || (name.len() > 3 && name.contains(&n)) || edit_distance(&n, &name) <= 2
            })
            .map(|c| c.path.clone())
            .collect();
        out.truncate(5);
        out
    }
}

/// Levenshtein distance, for "did you mean" suggestions.
fn edit_distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut prev = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let cur = row[j + 1];
            row[j + 1] = (prev + usize::from(ca != *cb)).min(row[j] + 1).min(cur + 1);
            prev = cur;
        }
    }
    row[b.len()]
}

/// How a prop takes state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Binding {
    /// A plain value, fixed when the component is built.
    Plain,
    /// `Reactive<T>` (a record field's `LiveValue<T>` too): a value or a
    /// reader that it follows.
    Reactive,
    /// `ReadSignal<T>`: it only reads state.
    Read,
    /// `Signal<T>`: it reads and writes state (`Field.value`).
    TwoWay,
}

/// The binding kind and carried type of a prop type as written.
pub fn binding_of(type_name: &str) -> (Binding, String) {
    let t = normalize_type(type_name);
    for (prefix, binding) in
        [("ReadSignal<", Binding::Read), ("Signal<", Binding::TwoWay), ("Reactive<", Binding::Reactive), ("LiveValue<", Binding::Reactive)]
    {
        if let Some(inner) = t.strip_prefix(prefix).and_then(|r| r.strip_suffix('>')) {
            return (binding, inner.to_string());
        }
    }
    (Binding::Plain, t)
}

/// A handler type's argument types: `Rc<dyn Fn(String, bool)>` →
/// `["String", "bool"]`, each [`normalize_type`]d.
pub fn fn_args(type_name: &str) -> Vec<String> {
    let t: String = type_name.chars().filter(|c| !c.is_whitespace()).collect();
    let Some(start) = t.find("Fn(") else { return Vec::new() };
    let rest = &t[start + 3..];
    let mut depth = 0;
    let mut end = rest.len();
    for (i, c) in rest.char_indices() {
        match c {
            '(' | '<' => depth += 1,
            ')' if depth == 0 => {
                end = i;
                break;
            }
            ')' | '>' => depth -= 1,
            _ => {}
        }
    }
    let inner = &rest[..end];
    if inner.is_empty() {
        return Vec::new();
    }
    let mut args = Vec::new();
    let mut cur = String::new();
    let mut depth = 0;
    for c in inner.chars() {
        match c {
            '<' | '(' => depth += 1,
            '>' | ')' => depth -= 1,
            ',' if depth == 0 => {
                args.push(std::mem::take(&mut cur));
                continue;
            }
            _ => {}
        }
        cur.push(c);
    }
    args.push(cur);
    args.into_iter().map(|a| normalize_type(&a)).collect()
}

/// A Rust type with whitespace removed and every path cut to its last
/// segment (`::std::option::Option < String >` → `Option<String>`), so two
/// spellings of one type compare equal.
pub fn normalize_type(ty: &str) -> String {
    let squashed: String = ty.chars().filter(|c| !c.is_whitespace()).collect();
    let mut out = String::with_capacity(squashed.len());
    let mut segment = String::new();
    let flush = |segment: &mut String, out: &mut String| {
        let last = segment.rsplit("::").next().unwrap_or("").to_string();
        out.push_str(&last);
        segment.clear();
    };
    for c in squashed.chars() {
        if c.is_alphanumeric() || c == '_' || c == ':' {
            segment.push(c);
        } else {
            flush(&mut segment, &mut out);
            out.push(c);
        }
    }
    flush(&mut segment, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prop_types_classify_by_how_they_take_state() {
        assert_eq!(binding_of("Signal < String >"), (Binding::TwoWay, "String".into()));
        assert_eq!(binding_of("runtime_core::ReadSignal<bool>"), (Binding::Read, "bool".into()));
        assert_eq!(binding_of("Reactive<Option<String>>"), (Binding::Reactive, "Option<String>".into()));
        assert_eq!(binding_of("usize"), (Binding::Plain, "usize".into()));
        assert_eq!(normalize_type("::std::option::Option < ::std::string::String >"), "Option<String>");
    }

    fn spec(fields: &[(&str, &str)]) -> ComponentSpec {
        let field = |(name, ty): &(&str, &str)| FieldSpec {
            name: name.to_string(),
            type_name: ty.to_string(),
            control: Control::Text,
            initial: ControlValue::Text(String::new()),
            default: ControlValue::Text(String::new()),
            children: false,
        };
        ComponentSpec {
            path: "kit::C".into(),
            name: "C".into(),
            module_path: "kit".into(),
            file: String::new(),
            tier: Tier::Kit,
            doc: String::new(),
            fields: fields.iter().map(field).collect(),
            styles: None,
        }
    }

    #[test]
    fn a_controlled_prop_reports_its_edits_through_on_change() {
        let field = spec(&[("value", "Signal<String>"), ("on_change", "Rc<dyn Fn(String)>")]);
        assert_eq!(field.edits_through("value").map(|f| f.name.as_str()), Some("on_change"));
        // A `Calendar` takes `Option<CivilDate>` and reports a `CivilDate`:
        // not a writer for the bound state.
        let calendar = spec(&[("value", "Signal<Option<CivilDate>>"), ("on_change", "Rc<dyn Fn(CivilDate)>")]);
        assert_eq!(calendar.edits_through("value"), None);
        // Two props of one type: which one `on_change` reports is unknown.
        let two = spec(&[("value", "Signal<bool>"), ("open", "Signal<bool>"), ("on_change", "Rc<dyn Fn(bool)>")]);
        assert_eq!(two.edits_through("value"), None);
        assert_eq!(field.edits_through("on_change"), None, "only a two-way prop has a writer");
    }

    /// The design arena's agent asked `vocabulary` for
    /// `idea_ui_layout::Action`, the record `PageHeader.actions` takes,
    /// and got "no component": a record had no description of its own.
    #[test]
    fn regression_a_record_type_is_found_by_the_props_that_take_it() {
        let parts = vec![("label".to_string(), Control::Text), ("primary".to_string(), Control::Bool)];
        let mut header = spec(&[("title", "Reactive<String>")]);
        header.path = "idea_ui_layout::PageHeader".into();
        header.fields.push(FieldSpec {
            name: "actions".into(),
            type_name: "Vec<idea_ui_layout::action::Action>".into(),
            control: Control::List { item: Box::new(Control::Group(parts.clone())) },
            initial: ControlValue::List(Vec::new()),
            default: ControlValue::List(Vec::new()),
            children: false,
        });
        let vocab = Vocabulary { components: vec![header], ..Default::default() };
        for name in ["idea_ui_layout::Action", "Action"] {
            let record = vocab.record(name).unwrap_or_else(|| panic!("{name} not found"));
            assert_eq!(record.path, "idea_ui_layout::Action");
            assert_eq!(record.parts, parts);
            assert_eq!(record.used_by, ["idea_ui_layout::PageHeader.actions"]);
        }
        assert_eq!(vocab.record("other_crate::Action"), None, "another crate's Action is not this one");
        assert_eq!(vocab.record("PageHeader"), None, "a component is not a record");
    }

    #[test]
    fn a_renamed_dependencys_components_are_listed_under_the_apps_name_for_it() {
        let mut button = spec(&[]);
        button.path = "idea_ui::Button".into();
        button.module_path = "idea_ui::components::button".into();
        let mut vocab = Vocabulary { components: vec![button], ..Default::default() };
        vocab.rename_crates(&BTreeMap::from([("idea_ui".to_string(), "ui".to_string())]));
        assert!(vocab.component("ui::Button").is_some());
        assert_eq!(vocab.component("idea_ui::Button"), None, "the old name names nothing");
        assert_eq!(vocab.components[0].module_path, "idea_ui::components::button", "the registry keeps the crate's own");
    }

    #[test]
    fn controls_parse_in_the_preview_layers_shape() {
        let json = r#"[{"kind":"text"},{"kind":"optional","of":{"inner":{"kind":"element","of":{"lazy":true}},"example":null}},
            {"kind":"group","of":[["label",{"kind":"text"}],["primary",{"kind":"bool"}]]},
            {"kind":"number","of":{"min":null,"max":null,"step":1.0,"integer":true}},{"kind":"choice","of":["sm","md"]}]"#;
        let controls: Vec<Control> = serde_json::from_str(json).unwrap();
        assert!(controls[1].is_region());
        assert_eq!(controls[2].zero(), ControlValue::Group(vec![ControlValue::Text(String::new()), ControlValue::Bool(false)]));
        let value: ControlValue = serde_json::from_str(r#"{"kind":"optional","of":{"kind":"text","of":"x"}}"#).unwrap();
        assert_eq!(value, ControlValue::Optional(Some(Box::new(ControlValue::Text("x".into())))));
    }
}
