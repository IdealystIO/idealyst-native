//! The format-3 definition file (docs/specs/3868-design-primitives.md §5):
//! a component or screen as typed props, sheets and a body.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value as Json;

use super::expr::Expr;
use super::omap::OrderedMap;

/// The format number of a declarative definition.
pub const FORMAT_3: u32 = 3;

/// One declarative component or screen.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Definition {
    pub format: u32,
    pub kind: DefKind,
    /// The component's name (PascalCase).
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub doc: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub props: Vec<PropDecl>,
    /// Sheet slots by name, in declaration order.
    #[serde(default, skip_serializing_if = "OrderedMap::is_empty")]
    pub sheets: OrderedMap<Sheet>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub body: Vec<Node>,
    /// Reserved for pass 2's declarative signals; must be empty (§5.9).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub state: Vec<Json>,
    /// Reserved for pass 2; must be empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub derived: Vec<Json>,
    /// The registered actions (and later SDK capabilities) the body calls.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub uses: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DefKind {
    Component,
    /// A definition with no props that a route mounts.
    Screen,
}

impl Definition {
    /// Parse a definition and expand style shorthands (§3.5).
    pub fn load(json: &str) -> Result<Definition, String> {
        let mut def: Definition = serde_json::from_str(json).map_err(|e| format!("definition: {e}"))?;
        def.normalize();
        Ok(def)
    }

    /// The file's text: pretty JSON with a trailing newline.
    pub fn save(&self) -> String {
        let mut s = serde_json::to_string_pretty(self).expect("a definition serializes");
        s.push('\n');
        s
    }

    pub fn prop(&self, name: &str) -> Option<&PropDecl> {
        self.props.iter().find(|p| p.name == name)
    }

    /// Expand every sheet's shorthand properties into the per-side fields
    /// `StyleRules` has, as `stylesheet!` does, and rename the `slot_fn`
    /// actions of files written before `call`, so a save writes `call`.
    pub fn normalize(&mut self) {
        for (_, sheet) in self.sheets.iter_mut() {
            sheet.normalize();
        }
        for node in &mut self.body {
            node.visit_mut(&mut |n| {
                n.props.values_mut().for_each(rename_slot_fn);
                for layer in n.restyle.values_mut() {
                    expand(&mut layer.base);
                    for arms in layer.axes.values_mut() {
                        arms.values_mut().for_each(expand);
                    }
                }
            });
        }
    }

    /// Every node, depth first, in body order.
    pub fn nodes(&self) -> Vec<&Node> {
        let mut out = Vec::new();
        for n in &self.body {
            n.walk_into(&mut out);
        }
        out
    }

    pub fn find(&self, id: &str) -> Option<&Node> {
        self.nodes().into_iter().find(|n| n.id == id)
    }

    pub fn find_mut(&mut self, id: &str) -> Option<&mut Node> {
        self.body.iter_mut().find_map(|n| n.find_mut(id))
    }

    /// A node id not yet used in the file, from `base`.
    pub fn fresh_id(&self, base: &str) -> String {
        let used: Vec<&str> = self.nodes().iter().map(|n| n.id.as_str()).collect();
        if !used.contains(&base) {
            return base.to_string();
        }
        (2..).map(|i| format!("{base}-{i}")).find(|c| !used.contains(&c.as_str())).expect("an unused id")
    }
}

/// One prop declaration (§5.2).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PropDecl {
    pub name: String,
    #[serde(rename = "type")]
    pub ty: PropType,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<Literal>,
    /// `Option<T>`: unset reads as unset.
    #[serde(default, skip_serializing_if = "is_false")]
    pub optional: bool,
    /// On a `number`: the lowest value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    /// On a `number`: the highest value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
    /// On a `number`: whole numbers only (an integer Rust type).
    #[serde(default, skip_serializing_if = "is_false")]
    pub integer: bool,
    /// On an event: the names of its arguments, one each, for the catalog
    /// and design tools.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    /// On an event: the prop it reports a new value for (§5.2, D-15).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updates: Option<String>,
    /// Visible or accessibility text the caller can replace (AGENTS.md §9).
    #[serde(default, skip_serializing_if = "is_false")]
    pub label: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub doc: String,
}

impl PropDecl {
    /// No default and not optional: the caller must pass it. Children,
    /// slots and events are never required to have a default.
    pub fn required(&self) -> bool {
        self.default.is_none() && !self.optional && !matches!(self.ty, PropType::Children | PropType::Slot)
    }
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// A prop's type (§5.2).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PropType {
    Text,
    Bool,
    Number,
    Icon,
    Image,
    Slot,
    Children,
    /// One of these keys.
    Choice(Vec<String>),
    /// Any member of this theme tone group (§4.3).
    Tone(String),
    /// A token of this kind (`color`, `length`, `number`).
    Token(String),
    List(Box<PropType>),
    /// Fields by name, in the order declared: the studio's controls and the
    /// generated struct follow it.
    Record(OrderedMap<PropType>),
    /// An event called with these argument types.
    Event(Vec<PropType>),
}

/// A literal value: a prop default, or a literal in the body (§5.6).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Literal {
    Text(String),
    /// Kept as written (`14` stays `14`, not `14.0`), so a definition
    /// saves back byte-stable.
    Number(serde_json::Number),
    Bool(bool),
    Choice(String),
    Tone(String),
    Icon(String),
    Image(String),
    Token(String),
    /// A raw colour (D-11): `#RRGGBB`, `#RRGGBBAA`, `rgba(…)` or a name.
    Color(String),
    List(Vec<Literal>),
    Record(BTreeMap<String, Literal>),
}

/// A sheet: the data form of a `component_styles!` slot (§3.5, §5.4).
/// Rule values stay JSON here; the check validates each against the
/// manifest's shape for its property.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sheet {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub base: Rules,
    /// Breakpoint name → rules, applied mobile-first.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub breakpoints: BTreeMap<String, Rules>,
    /// Container min width (px) → rules.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub containers: BTreeMap<String, Rules>,
    /// Variant axes, kept in declaration order for a stable file. They
    /// layer as `StyleSheet` merges axes: alphabetically by axis name, so
    /// the later name wins a property two axes both set.
    #[serde(default, skip_serializing_if = "OrderedMap::is_empty")]
    pub axes: OrderedMap<Axis>,
    /// `hovered`, `focused`, `pressed`, `disabled`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub states: BTreeMap<String, Rules>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub compounds: Vec<Compound>,
    /// Property → its transition.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub transitions: BTreeMap<String, Json>,
}

/// Property name → model value (§3.5).
pub type Rules = BTreeMap<String, Json>;

impl Sheet {
    pub fn normalize(&mut self) {
        expand(&mut self.base);
        self.breakpoints.values_mut().for_each(expand);
        self.containers.values_mut().for_each(expand);
        self.states.values_mut().for_each(expand);
        for c in &mut self.compounds {
            expand(&mut c.rules);
        }
        for (_, axis) in self.axes.iter_mut() {
            for (_, arm) in axis.arms.iter_mut() {
                expand(&mut arm.rules);
                arm.breakpoints.values_mut().for_each(expand);
            }
        }
    }
}

/// A variant axis.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Axis {
    pub default: String,
    pub arms: OrderedMap<Arm>,
}

/// One arm: its rules, and (#3861) breakpoint blocks that apply inside
/// the arm's place in the layer order.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Arm {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub breakpoints: BTreeMap<String, Rules>,
    #[serde(flatten)]
    pub rules: Rules,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Compound {
    /// Axis → arm; all must hold.
    pub when: BTreeMap<String, String>,
    pub rules: Rules,
}

/// The shorthands `stylesheet!` accepts, and the fields each sets.
pub const SHORTHANDS: &[(&str, &[&str])] = &[
    ("padding", &["padding_top", "padding_right", "padding_bottom", "padding_left"]),
    ("padding_horizontal", &["padding_right", "padding_left"]),
    ("padding_vertical", &["padding_top", "padding_bottom"]),
    ("margin", &["margin_top", "margin_right", "margin_bottom", "margin_left"]),
    ("margin_horizontal", &["margin_right", "margin_left"]),
    ("margin_vertical", &["margin_top", "margin_bottom"]),
    (
        "border_radius",
        &["border_top_left_radius", "border_top_right_radius", "border_bottom_left_radius", "border_bottom_right_radius"],
    ),
    ("border_width", &["border_top_width", "border_right_width", "border_bottom_width", "border_left_width"]),
    ("border_color", &["border_top_color", "border_right_color", "border_bottom_color", "border_left_color"]),
    ("hit_slop", &["hit_slop_top", "hit_slop_right", "hit_slop_bottom", "hit_slop_left"]),
    ("hit_slop_horizontal", &["hit_slop_right", "hit_slop_left"]),
    ("hit_slop_vertical", &["hit_slop_top", "hit_slop_bottom"]),
];

/// `slot_fn` → `call` in a prop's action, its list of actions, or its named
/// actions (`a11y_actions`).
fn rename_slot_fn(value: &mut Json) {
    fn action(v: &mut Json) {
        if let Json::Object(o) = v {
            // An action names its function; a named action called `slot_fn`
            // holds one.
            if o.get("slot_fn").is_some_and(Json::is_string) {
                let name = o.remove("slot_fn").expect("just read");
                o.insert("call".into(), name);
            }
        }
    }
    action(value);
    match value {
        Json::Array(items) => items.iter_mut().for_each(action),
        Json::Object(o) => o.values_mut().for_each(|v| match v {
            Json::Array(items) => items.iter_mut().for_each(action),
            v => action(v),
        }),
        _ => {}
    }
}

/// Replace each shorthand in `rules` by the fields it sets. A field set
/// directly wins over a shorthand that would set it.
pub fn expand(rules: &mut Rules) {
    for (short, fields) in SHORTHANDS {
        if let Some(value) = rules.remove(*short) {
            for f in *fields {
                rules.entry((*f).to_string()).or_insert_with(|| value.clone());
            }
        }
    }
}

/// A node's use of a sheet: `{"sheet": "root", "axes": {"tone": expr}}`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StyleBinding {
    /// A sheet of this definition, or `path.slot` of an exported one.
    pub sheet: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub axes: BTreeMap<String, Expr>,
}

/// A caller's per-instance restyle of one sheet slot of a component: the
/// data form of `SlotOverride` (base and arms).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Restyle {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub base: Rules,
    /// Axis → arm → rules.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub axes: BTreeMap<String, BTreeMap<String, Rules>>,
}

/// One body node (§5.5). Exactly one of `c`, `slot`, `if`, `match` and
/// `for` is set.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Node {
    /// Stable within the file, never reused.
    pub id: String,
    /// A primitive (lowercase tag) or a component path, whose first segment
    /// is its namespace (§5.5). A bare component name is the project's own
    /// and is read as `app::<Name>`, so every lookup sees a full path.
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "component_path")]
    pub c: Option<String>,
    /// A catalogued Rust component placed as an opaque box (D-16).
    #[serde(default, skip_serializing_if = "is_false")]
    pub native: bool,
    /// Prop values: literals and expressions, an action (or a list of
    /// them) for an event, a [`StyleBinding`] for `style`. Kept as JSON
    /// and read against the prop's kind by the check.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub props: BTreeMap<String, Json>,
    /// A component's named slot fills: slot prop → nodes.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub slots: BTreeMap<String, Vec<Node>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<Node>,
    /// Sheet slot of the placed component → restyle.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub restyle: BTreeMap<String, Restyle>,
    /// Place this definition's slot prop (or `children`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slot: Option<String>,
    #[serde(rename = "if", default, skip_serializing_if = "Option::is_none")]
    pub cond: Option<Expr>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub then: Vec<Node>,
    #[serde(rename = "else", default, skip_serializing_if = "Vec::is_empty")]
    pub otherwise: Vec<Node>,
    #[serde(rename = "match", default, skip_serializing_if = "Option::is_none")]
    pub scrutinee: Option<Expr>,
    /// Choice key (or `_`) → nodes.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub arms: BTreeMap<String, Vec<Node>>,
    #[serde(rename = "for", default, skip_serializing_if = "Option::is_none")]
    pub each: Option<Expr>,
    /// The name the loop item is read as.
    #[serde(rename = "as", default, skip_serializing_if = "Option::is_none")]
    pub item: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<Expr>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub body: Vec<Node>,
}

/// What a node is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NodeKind<'a> {
    Primitive(&'a str),
    Component(&'a str),
    Native(&'a str),
    Slot(&'a str),
    If,
    Match,
    For,
}

impl Node {
    /// What this node is, or `None` when it sets none or several of `c`,
    /// `slot`, `if`, `match`, `for` (a check error).
    pub fn kind(&self) -> Option<NodeKind<'_>> {
        let set =
            [self.c.is_some(), self.slot.is_some(), self.cond.is_some(), self.scrutinee.is_some(), self.each.is_some()];
        if set.iter().filter(|s| **s).count() != 1 {
            return None;
        }
        Some(if let Some(c) = &self.c {
            if self.native {
                NodeKind::Native(c)
            } else if is_primitive_name(c) {
                NodeKind::Primitive(c)
            } else {
                NodeKind::Component(c)
            }
        } else if let Some(s) = &self.slot {
            NodeKind::Slot(s)
        } else if self.cond.is_some() {
            NodeKind::If
        } else if self.scrutinee.is_some() {
            NodeKind::Match
        } else {
            NodeKind::For
        })
    }

    /// Every list of child nodes this node holds, in document order.
    pub fn child_lists(&self) -> Vec<&Vec<Node>> {
        let mut out: Vec<&Vec<Node>> = vec![&self.children];
        out.extend(self.slots.values());
        out.extend([&self.then, &self.otherwise]);
        out.extend(self.arms.values());
        out.push(&self.body);
        out
    }

    pub fn child_lists_mut(&mut self) -> Vec<&mut Vec<Node>> {
        let mut out: Vec<&mut Vec<Node>> = vec![&mut self.children];
        out.extend(self.slots.values_mut());
        out.push(&mut self.then);
        out.push(&mut self.otherwise);
        out.extend(self.arms.values_mut());
        out.push(&mut self.body);
        out
    }

    pub(crate) fn walk_into<'a>(&'a self, out: &mut Vec<&'a Node>) {
        out.push(self);
        for list in self.child_lists() {
            for c in list {
                c.walk_into(out);
            }
        }
    }

    pub fn find_mut(&mut self, id: &str) -> Option<&mut Node> {
        if self.id == id {
            return Some(self);
        }
        self.child_lists_mut().into_iter().flat_map(|l| l.iter_mut()).find_map(|c| c.find_mut(id))
    }

    pub fn visit_mut(&mut self, f: &mut dyn FnMut(&mut Node)) {
        f(self);
        for list in self.child_lists_mut() {
            for c in list.iter_mut() {
                c.visit_mut(f);
            }
        }
    }
}

/// A bare component name names the project's component (§5.5).
fn component_path<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    let c = Option::<String>::deserialize(d)?;
    Ok(c.map(|c| if !c.contains("::") && c.starts_with(|ch: char| ch.is_ascii_uppercase()) { format!("app::{c}") } else { c }))
}

/// Whether a node's `c` names a builtin primitive: a bare lowercase tag.
pub fn is_primitive_name(c: &str) -> bool {
    !c.contains("::") && c.chars().next().is_some_and(|ch| ch.is_ascii_lowercase())
}
