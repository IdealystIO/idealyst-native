//! A model file: one screen or component as data.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::value::Value;
use crate::vocab::Tier;

/// The schema version this crate writes. [`crate::migrate`] brings older
/// files up to it on load.
pub const FORMAT: u32 = 2;

/// One screen or component.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Model {
    pub format: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theme: Option<crate::stock::Theme>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub project_components: Vec<String>,
    pub kind: ModelKind,
    /// The `#[component]` fn name (PascalCase).
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub doc: String,
    /// The tiers this file may use; the kit alone by default.
    #[serde(default = "default_palette")]
    pub palette: Vec<Tier>,
    /// The component crates' versions this file was last checked against.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub catalog: BTreeMap<String, String>,
    /// Hard-coded colours or sizes in escape code refuse generation
    /// instead of warning.
    #[serde(default, skip_serializing_if = "is_false")]
    pub strict_theme: bool,
    /// Where the generated module goes, relative to the crate root
    /// (default `src/design/<snake name>.rs`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub state: Vec<StateDecl>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub derived: Vec<Derived>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub resources: Vec<ResourceDecl>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub handlers: Vec<HandlerDecl>,
    pub tree: Node,
}

/// A keyed collection of unique strings. The query drives refetch and
/// distinguishes first use from a search with no matches.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResourceDecl {
    pub id: String,
    pub query: String,
    pub fetch: String,
    pub preview: ResourcePreview,
    pub blank: String,
    pub failed_title: String,
    pub retry_label: String,
    pub no_match: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResourcePreview {
    Loading,
    Failed(String),
    Rows(Vec<String>),
}

fn default_palette() -> Vec<Tier> {
    vec![Tier::Kit]
}

fn is_false(b: &bool) -> bool {
    !*b
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelKind {
    /// A reusable piece.
    Component,
    /// A component a route mounts.
    Screen,
}

/// A piece of state: a `signal(init)` local.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StateDecl {
    pub id: String,
    /// Its Rust type (`String`, `bool`, `Vec<String>`).
    #[serde(rename = "type")]
    pub ty: String,
    pub init: Value,
}

/// A derived value: an `rx!` over a hand-written slot function.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Derived {
    pub id: String,
    #[serde(rename = "type")]
    pub ty: String,
    pub slot: String,
}

/// A handler: closed actions, or a hand-written slot.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HandlerDecl {
    pub id: String,
    #[serde(rename = "do", default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<Action>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slot: Option<String>,
}

/// One closed action.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Action {
    /// Start a scoped mutation and optionally refresh a collection on success.
    Call {
        call: String,
        args: BTreeMap<String, Value>,
        busy: String,
        error: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        refresh: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        preview: Option<crate::stock::Sample>,
    },
    /// An app route id or "back".
    Navigate { navigate: String },
    /// Set a state to a literal.
    Set { set: String, to: Value },
    /// Flip a `bool` state.
    Toggle { toggle: String },
    /// Show a toast with this message, in the kit's neutral tone
    /// (idea-ui's `push_toast`).
    Toast { toast: String },
}

/// What a node is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NodeKind<'a> {
    /// A catalog component, by path.
    Component(&'a str),
    Primitive(&'a str),
    /// Shown while a state or derived value is true (or `Some`).
    If,
    /// One copy of its children per entry of a list state.
    For,
    /// A hand-written element slot.
    Code(&'a str),
}

/// A node of the tree. Exactly one of `c`, `if`, `for`, `code` is set.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Node {
    /// Stable within the file, never reused.
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub c: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resource: Option<String>,
    /// `if`: the condition, a `{"read": id}` of a `bool` or `Option`.
    #[serde(rename = "if", default, skip_serializing_if = "Option::is_none")]
    pub cond: Option<Value>,
    /// `for`: the list state iterated.
    #[serde(rename = "for", default, skip_serializing_if = "Option::is_none")]
    pub each: Option<String>,
    /// `for`: the name each entry is read as (`{"read": <as>}`).
    #[serde(rename = "as", default, skip_serializing_if = "Option::is_none")]
    pub item: Option<String>,
    /// `for`: the entry field (or `"self"`) that keys each copy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// `code`: the slot function's name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub props: BTreeMap<String, Value>,
    /// Named content props (`header`, `body`, `footer`), each a subtree.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub regions: BTreeMap<String, Node>,
    /// The component's children; an `if`'s then-branch; a `for`'s body.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<Node>,
    /// An `if`'s else-branch.
    #[serde(rename = "else", default, skip_serializing_if = "Vec::is_empty")]
    pub otherwise: Vec<Node>,
    /// A one-instance restyle: slot → property → `{"token": …}`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub restyle: BTreeMap<String, BTreeMap<String, Value>>,
}

impl Node {
    /// A component node.
    pub fn component(id: &str, path: &str) -> Node {
        Node { id: id.into(), c: Some(path.into()), ..Node::default() }
    }

    pub fn with_prop(mut self, name: &str, value: Value) -> Node {
        self.props.insert(name.into(), value);
        self
    }

    pub fn with_region(mut self, name: &str, node: Node) -> Node {
        self.regions.insert(name.into(), node);
        self
    }

    pub fn with_child(mut self, node: Node) -> Node {
        self.children.push(node);
        self
    }

    /// What this node is, or `None` when it sets none or several of `c`,
    /// `if`, `for`, `code` (a check error).
    pub fn kind(&self) -> Option<NodeKind<'_>> {
        let set = [self.c.is_some(), self.cond.is_some(), self.each.is_some(), self.code.is_some()];
        if set.iter().filter(|s| **s).count() != 1 {
            return None;
        }
        Some(match (&self.c, &self.code) {
            (Some(c), _) if crate::PRIMITIVES.contains(&c.as_str()) => NodeKind::Primitive(c),
            (Some(c), _) => NodeKind::Component(c),
            (_, Some(code)) => NodeKind::Code(code),
            _ if self.cond.is_some() => NodeKind::If,
            _ => NodeKind::For,
        })
    }

    /// Every node in this subtree, depth first, this one first.
    pub fn walk(&self) -> Vec<&Node> {
        let mut out = Vec::new();
        self.walk_into(&mut out);
        out
    }

    fn walk_into<'a>(&'a self, out: &mut Vec<&'a Node>) {
        out.push(self);
        for r in self.regions.values() {
            r.walk_into(out);
        }
        for c in self.children.iter().chain(&self.otherwise) {
            c.walk_into(out);
        }
    }

    pub fn find(&self, id: &str) -> Option<&Node> {
        self.walk().into_iter().find(|n| n.id == id)
    }

    pub fn find_mut(&mut self, id: &str) -> Option<&mut Node> {
        if self.id == id {
            return Some(self);
        }
        for r in self.regions.values_mut() {
            if let Some(n) = r.find_mut(id) {
                return Some(n);
            }
        }
        for c in self.children.iter_mut().chain(self.otherwise.iter_mut()) {
            if let Some(n) = c.find_mut(id) {
                return Some(n);
            }
        }
        None
    }

    /// Remove the descendant `id` and return it (never this node itself).
    pub fn take(&mut self, id: &str) -> Option<Node> {
        if let Some(name) = self.regions.iter().find(|(_, n)| n.id == id).map(|(k, _)| k.clone()) {
            return self.regions.remove(&name);
        }
        for list in [&mut self.children, &mut self.otherwise] {
            if let Some(i) = list.iter().position(|n| n.id == id) {
                return Some(list.remove(i));
            }
        }
        for r in self.regions.values_mut() {
            if let Some(n) = r.take(id) {
                return Some(n);
            }
        }
        for c in self.children.iter_mut().chain(self.otherwise.iter_mut()) {
            if let Some(n) = c.take(id) {
                return Some(n);
            }
        }
        None
    }

    /// The id of the node holding `id` (as region, child or else-child).
    pub fn parent_of(&self, id: &str) -> Option<&Node> {
        self.walk().into_iter().find(|n| {
            n.regions.values().any(|r| r.id == id) || n.children.iter().chain(&n.otherwise).any(|c| c.id == id)
        })
    }
}

impl Model {
    /// Parse a model file, migrating an older format first.
    pub fn load(json: &str) -> Result<Model, String> {
        let raw: serde_json::Value = serde_json::from_str(json).map_err(|e| format!("not JSON: {e}"))?;
        let raw = crate::migrate::migrate(raw)?;
        serde_json::from_value(raw).map_err(|e| format!("model: {e}"))
    }

    /// The file's text: pretty JSON, preserving untargeted legacy files, with a trailing newline.
    pub fn save(&self) -> String {
        let mut s = serde_json::to_string_pretty(self).expect("a model serializes");
        s.push('\n');
        s
    }

    pub fn resource(&self, id: &str) -> Option<&ResourceDecl> {
        self.resources.iter().find(|r| r.id == id)
    }

    pub fn state(&self, id: &str) -> Option<&StateDecl> {
        self.state.iter().find(|s| s.id == id)
    }

    pub fn derived(&self, id: &str) -> Option<&Derived> {
        self.derived.iter().find(|d| d.id == id)
    }

    pub fn handler(&self, id: &str) -> Option<&HandlerDecl> {
        self.handlers.iter().find(|h| h.id == id)
    }

    /// The type of a state or derived value.
    pub fn value_type(&self, id: &str) -> Option<&str> {
        self.state(id).map(|s| s.ty.as_str()).or_else(|| self.derived(id).map(|d| d.ty.as_str()))
    }

    pub fn allows(&self, tier: Tier) -> bool {
        tier == Tier::Kit || self.palette.contains(&tier)
    }

    /// The generated module's path, relative to the crate root.
    pub fn output_path(&self) -> String {
        self.output.clone().unwrap_or_else(|| format!("src/design/{}.rs", snake_case(&self.name)))
    }

    /// The slot module's path, beside the generated one.
    pub fn slots_path(&self) -> String {
        let out = self.output_path();
        match out.strip_suffix(".rs") {
            Some(stem) => format!("{stem}_slots.rs"),
            None => format!("{out}_slots.rs"),
        }
    }

    /// A node id not yet used in the file, from `base`.
    pub fn fresh_id(&self, base: &str) -> String {
        let used: Vec<&str> = self.tree.walk().iter().map(|n| n.id.as_str()).collect();
        if !used.contains(&base) {
            return base.to_string();
        }
        (2..).map(|i| format!("{base}-{i}")).find(|c| !used.contains(&c.as_str())).expect("an unused id")
    }
}

/// `SettingsScreen` → `settings_screen`.
pub fn snake_case(name: &str) -> String {
    let mut out = String::new();
    for (i, c) in name.chars().enumerate() {
        if c.is_uppercase() {
            if i > 0 {
                out.push('_');
            }
            out.extend(c.to_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}
