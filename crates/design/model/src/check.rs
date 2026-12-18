//! Validation layers 1–3: facts about the framework and the theme. An error
//! here means the model can't generate; opinions (the kit's and the house
//! rules) live in `design-rules` and only warn.
//!
//! 1. Schema: known components inside the file's palette, known props and
//!    regions, values of the prop's kind, choice keys from its list, unique
//!    ids.
//! 2. Bindings: `bind` only to a two-way prop and a state of its type,
//!    `read` only where the prop follows state, handlers and slots that
//!    exist, a keyed `for` over a list state.
//! 3. Theme: a `restyle` names real slots and properties, with tokens of
//!    the property's kind.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::lower::{describe, to_control_value};
use crate::model::{Action, Model, Node, NodeKind};
use crate::value::Value;
use crate::vocab::{normalize_type, Binding, ComponentSpec, Control, FieldSpec, Tier, Vocabulary};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    /// Won't generate.
    Error,
    /// A house or kit rule; generates anyway.
    Warning,
}

/// One finding about a model.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Diagnostic {
    pub severity: Severity,
    /// A stable slug (`unknown-prop`, `header-actions`).
    pub code: String,
    /// The node it is about.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node: Option<String>,
    /// The prop, region or entry it is about.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    pub message: String,
}

impl Diagnostic {
    pub fn error(code: &str, node: Option<&str>, at: Option<&str>, message: impl Into<String>) -> Self {
        Diagnostic {
            severity: Severity::Error,
            code: code.into(),
            node: node.map(str::to_string),
            at: at.map(str::to_string),
            message: message.into(),
        }
    }

    pub fn warning(code: &str, node: Option<&str>, at: Option<&str>, message: impl Into<String>) -> Self {
        Diagnostic { severity: Severity::Warning, ..Diagnostic::error(code, node, at, message) }
    }
}

/// Every layer 1–3 finding. Empty means the model generates.
pub fn check(model: &Model, vocab: &Vocabulary) -> Vec<Diagnostic> {
    run(model, vocab, false)
}

pub(crate) fn stock(model: &Model, vocab: &Vocabulary) -> Vec<Diagnostic> {
    run(model, vocab, true)
}

fn run(model: &Model, vocab: &Vocabulary, stock: bool) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    let mut cx = Cx { model, vocab, stock, out: &mut out, items: BTreeMap::new() };
    cx.declarations();
    cx.node(&model.tree);
    out
}

/// Whether `diagnostics` hold an error.
pub fn has_errors(diagnostics: &[Diagnostic]) -> bool {
    diagnostics.iter().any(|d| d.severity == Severity::Error)
}

/// The nodes outside the kit tier, with their tier: what `design_check`
/// lists so a reviewer sees every escape.
pub fn outside_kit(model: &Model, vocab: &Vocabulary) -> Vec<(String, Tier)> {
    model
        .tree
        .walk()
        .into_iter()
        .filter_map(|n| match n.kind()? {
            NodeKind::Component(path) => {
                let tier = vocab.component(path)?.tier;
                (tier != Tier::Kit).then(|| (n.id.clone(), tier))
            }
            NodeKind::Primitive(_) => Some((n.id.clone(), Tier::Primitives)),
            NodeKind::Code(_) => Some((n.id.clone(), Tier::Code)),
            NodeKind::If | NodeKind::For => None,
        })
        .collect()
}

/// Whether an action's value fits a state of the given type.
type TypeCheck<'a> = Box<dyn Fn(&str) -> Result<(), String> + 'a>;

struct Cx<'a> {
    stock: bool,
    model: &'a Model,
    vocab: &'a Vocabulary,
    out: &'a mut Vec<Diagnostic>,
    /// `for` items in scope: name → entry type.
    items: BTreeMap<String, String>,
}

impl Cx<'_> {
    fn declarations(&mut self) {
        let m = self.model;
        if !m.name.chars().next().is_some_and(|c| c.is_ascii_uppercase())
            || !m.name.chars().all(|c| c.is_ascii_alphanumeric())
        {
            self.out.push(Diagnostic::error("bad-name", None, None, format!("`{}` must be a PascalCase identifier", m.name)));
        }
        let mut seen = BTreeSet::new();
        for id in m.state.iter().map(|s| &s.id).chain(m.derived.iter().map(|d| &d.id)).chain(m.resources.iter().map(|r| &r.id)) {
            if !is_ident(id) {
                self.out.push(Diagnostic::error("bad-id", None, Some(id), format!("state id `{id}` must be a snake_case identifier")));
            }
            if !seen.insert(id.clone()) {
                self.out.push(Diagnostic::error("duplicate-id", None, Some(id), format!("`{id}` is declared twice")));
            }
        }
        for s in &m.state {
            if let Err(e) = literal_fits(&s.init, &s.ty) {
                self.out.push(Diagnostic::error("bad-init", None, Some(&s.id), format!("state `{}`: {e}", s.id)));
            }
        }
        for r in &m.resources {
            let error = |msg| Diagnostic::error("resource", None, Some(&r.id), msg);
            let valid_fetch = if r.fetch.starts_with("crate::") {
                if self.stock {
                    server_path(&r.fetch)
                } else {
                    self.vocab.server_fns.get(&r.fetch).is_some_and(|f| f.collection && matches!(f.args.as_slice(), [(_,ty)] if ty=="String"))
                }
            } else {
                is_ident(&r.fetch)
            };
            if !valid_fetch || m.state(&r.query).is_none_or(|s| normalize_type(&s.ty) != "String") {
                self.out
                    .push(error("expected a fetch slot or catalogued String → string list server function and String query state"));
            }
            if [&r.blank, &r.failed_title, &r.retry_label, &r.no_match].iter().any(|s| s.trim().is_empty()) {
                self.out.push(error("supply blank, failed_title, retry_label and no_match text"));
            }
            if let crate::model::ResourcePreview::Rows(rows) = &r.preview {
                if rows.iter().collect::<BTreeSet<_>>().len() != rows.len() {
                    self.out.push(error("preview rows must have unique keys"));
                }
            }
            let lists: Vec<_> = m.tree.walk().into_iter().filter(|n| n.resource.as_ref() == Some(&r.id)).collect();
            if lists.is_empty()
                || m.tree.walk().iter().any(|n| {
                    n.each.as_ref() == Some(&r.id)
                        && !lists.iter().any(|l| l.regions.get("rows").is_some_and(|rows| rows.find(&n.id).is_some()))
                })
            {
                self.out.push(Diagnostic::warning(
                    "list-states",
                    None,
                    Some(&r.id),
                    "show the resource in ListStates.rows so loading, failure and empty states are visible",
                ));
            }
        }
        let mut handlers = BTreeSet::new();
        for h in &m.handlers {
            if !is_ident(&h.id) {
                self.out.push(Diagnostic::error("bad-id", None, Some(&h.id), format!("handler id `{}` must be a snake_case identifier", h.id)));
            }
            if seen.contains(&h.id) || !handlers.insert(h.id.clone()) {
                self.out.push(Diagnostic::error("duplicate-id", None, Some(&h.id), format!("handler `{}` is declared twice", h.id)));
            }
            match (&h.slot, h.actions.is_empty()) {
                (Some(_), false) => self.out.push(Diagnostic::error(
                    "handler-shape",
                    None,
                    Some(&h.id),
                    format!("handler `{}` has both actions and a slot; pick one", h.id),
                )),
                (None, true) => self.out.push(Diagnostic::error(
                    "handler-shape",
                    None,
                    Some(&h.id),
                    format!("handler `{}` does nothing: give it `do` actions or a `slot`", h.id),
                )),
                _ => {}
            }
            for a in &h.actions {
                self.action(&h.id, a);
            }
        }
        let slots: Vec<&str> = m
            .derived
            .iter()
            .map(|d| d.slot.as_str())
            .chain(m.handlers.iter().filter_map(|h| h.slot.as_deref()))
            .collect();
        for s in &slots {
            if !is_ident(s) {
                self.out.push(Diagnostic::error("bad-id", None, Some(s), format!("slot `{s}` must be a snake_case identifier")));
            }
        }
        let mut ids = BTreeSet::new();
        for n in m.tree.walk() {
            if n.id.is_empty() {
                self.out.push(Diagnostic::error("missing-id", None, None, "every node needs an `id`"));
            } else if !ids.insert(n.id.clone()) {
                self.out.push(Diagnostic::error("duplicate-id", Some(&n.id), None, format!("node id `{}` is used twice", n.id)));
            }
        }
    }

    fn action(&mut self, handler: &str, action: &Action) {
        let (target, check): (&str, TypeCheck<'_>) = match action {
            Action::Call { call, args, busy, error, refresh, preview } => {
                let bad = |msg| Diagnostic::error("server-call", None, Some(handler), msg);
                let state_is = |id: &str, ty: &str| self.model.state(id).is_some_and(|s| normalize_type(&s.ty) == ty);
                if self.stock {
                    if !server_path(call)
                        || !args.iter().all(|(name, v)| {
                            is_ident(name)
                                && match v {
                                    Value::Read(id) => self.model.state(id).is_some(),
                                    Value::Text(_) | Value::Bool(_) | Value::Number(_) => true,
                                    _ => false,
                                }
                        })
                    {
                        self.out.push(bad("expected a crate:: server path and named literals or declared state reads"));
                    }
                } else if let Some(f) = self.vocab.server_fns.get(call) {
                    if f.args.len() != args.len()
                        || !f.args.iter().all(|(name, ty)| match args.get(name) {
                            Some(Value::Read(id)) => state_is(id, ty),
                            Some(v) => literal_fits(v, ty).is_ok(),
                            None => false,
                        })
                    {
                        self.out.push(bad("supply each server argument by name with a matching literal or state read"));
                    }
                } else {
                    self.out.push(bad("unknown server function, check vocabulary server_fn"));
                }
                if let Some(crate::stock::Sample::Success { ok, rows }) = preview {
                    if !ok || rows.as_ref().is_some_and(|r| refresh.is_none() || r.iter().collect::<BTreeSet<_>>().len() != r.len()) {
                        self.out.push(bad("sample success needs ok: true and unique rows with a refresh target"));
                    }
                }
                if !state_is(busy, "bool") || !state_is(error, "String") || refresh.as_ref().is_some_and(|id| self.model.resource(id).is_none())
                {
                    self.out.push(bad("expected bool busy and String error states and an optional resource to refresh"));
                }
                return;
            }
            Action::Navigate { navigate } => {
                if navigate.is_empty() || !navigate.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                    self.out.push(Diagnostic::error(
                        "bad-action",
                        None,
                        Some(handler),
                        "navigate needs a route id or back",
                    ));
                }
                return;
            }
            Action::Toast { toast } => {
                if toast.trim().is_empty() {
                    self.out.push(Diagnostic::error("bad-action", None, Some(handler), format!("handler `{handler}`: `toast` needs a message")));
                }
                return;
            }
            Action::Set { set, to } => (set, Box::new(move |ty: &str| literal_fits(to, ty))),
            Action::Toggle { toggle } => (
                toggle,
                Box::new(|ty: &str| if normalize_type(ty) == "bool" { Ok(()) } else { Err(format!("`toggle` needs a bool, it is {ty}")) }),
            ),
        };
        match self.model.state(target) {
            None => self.out.push(Diagnostic::error(
                "unknown-state",
                None,
                Some(handler),
                format!("handler `{handler}` changes `{target}`, which is not a state"),
            )),
            Some(s) => {
                if let Err(e) = check(&s.ty) {
                    self.out.push(Diagnostic::error("bad-action", None, Some(handler), format!("handler `{handler}`: {e}")));
                }
            }
        }
    }

    fn node(&mut self, node: &Node) {
        let id = node.id.as_str();
        let Some(kind) = node.kind() else {
            self.out.push(Diagnostic::error(
                "node-kind",
                Some(id),
                None,
                "a node sets exactly one of `c` (a component), `if`, `for` or `code`",
            ));
            return;
        };
        if let Some(r) = &node.resource {
            if node.c.as_deref() != Some("idea_ui_layout::ListStates")
                || self.model.resource(r).is_none()
                // `loading_mode` is the one prop a screen picks itself: how
                // the first load shows (rule `loading-state`).
                || node.props.keys().any(|k| k != "loading_mode")
                || node.regions.keys().any(|k| k != "rows" && k != "loading")
                || !node.regions.get("rows").is_some_and(|rows| rows.walk().iter().any(|n| n.each.as_ref() == Some(r)))
            {
                self.out.push(Diagnostic::error(
                    "list-states", Some(id), None,
                    "bind a declared resource to ListStates with a matching for in regions.rows, optional loading, and no props but loading_mode",
                ));
            }
        }
        match kind {
            NodeKind::Primitive(path) => self.primitive(node,path),
            NodeKind::Component(path) => self.component(node, path),
            NodeKind::Code(slot) => {
                if !self.model.allows(Tier::Code) {
                    self.out.push(Diagnostic::error(
                        "palette",
                        Some(id),
                        None,
                        "`code` nodes are off for this file: add \"code\" to its `palette`",
                    ));
                }
                if !is_ident(slot) {
                    self.out.push(Diagnostic::error("bad-id", Some(id), None, format!("slot `{slot}` must be a snake_case identifier")));
                }
                self.no_props_or_regions(node);
            }
            NodeKind::If => {
                self.no_props_or_regions(node);
                match &node.cond {
                    Some(Value::Read(r)) => match self.ref_type(r) {
                        Some(ty) if normalize_type(&ty) == "bool" || normalize_type(&ty).starts_with("Option<") => {}
                        Some(ty) => self.out.push(Diagnostic::error(
                            "bad-condition",
                            Some(id),
                            Some("if"),
                            format!("`if` reads `{r}`, a {ty}; it needs a bool or an Option"),
                        )),
                        None => self.unknown_ref(id, "if", r),
                    },
                    _ => self.out.push(Diagnostic::error("bad-condition", Some(id), Some("if"), "`if` takes {\"read\": <state>}")),
                }
                for c in node.children.iter().chain(&node.otherwise) {
                    self.node(c);
                }
            }
            NodeKind::For => {
                self.no_props_or_regions(node);
                let each = node.each.as_deref().unwrap_or_default();
                let entry = match self.model.state(each).map(|s| normalize_type(&s.ty)) {
                    None if self.model.resource(each).is_some() => {
                        if node.key.as_deref() != Some("self") {
                            self.out.push(Diagnostic::error("bad-for", Some(id), None, "resource rows use key self"));
                        }
                        Some("String".into())
                    }
                    Some(ty) => match ty.strip_prefix("Vec<").and_then(|t| t.strip_suffix('>')) {
                        Some(entry) => Some(entry.to_string()),
                        None => {
                            self.out.push(Diagnostic::error("bad-for", Some(id), Some("for"), format!("`for` needs a Vec state; `{each}` is {ty}")));
                            None
                        }
                    },
                    None => {
                        self.out.push(Diagnostic::error("unknown-state", Some(id), Some("for"), format!("`for` iterates `{each}`, which is not a state")));
                        None
                    }
                };
                if node.key.as_deref().is_none_or(str::is_empty) {
                    self.out.push(Diagnostic::error(
                        "unkeyed-for",
                        Some(id),
                        Some("key"),
                        "a `for` over state needs a `key` (an entry field, or \"self\") so rows keep their identity",
                    ));
                }
                let item = node.item.clone().unwrap_or_default();
                if !is_ident(&item) {
                    self.out.push(Diagnostic::error("bad-for", Some(id), Some("as"), "`for` names its entry with `as`, a snake_case identifier"));
                }
                if !node.otherwise.is_empty() {
                    self.out.push(Diagnostic::error("bad-for", Some(id), Some("else"), "`for` has no `else`"));
                }
                let previous = self.items.insert(item.clone(), entry.unwrap_or_default());
                for c in &node.children {
                    self.node(c);
                }
                match previous {
                    Some(p) => self.items.insert(item, p),
                    None => self.items.remove(&item),
                };
            }
        }
    }

    fn primitive(&mut self, node: &Node, path: &str) {
        let mut error = |code, at, message: String| self.out.push(Diagnostic::error(code, Some(&node.id), at, message));
        if !self.model.allows(Tier::Primitives) {
            error("palette", None, "add primitives to the palette".into());
        }
        if !node.regions.is_empty()
            || !node.restyle.is_empty()
            || !node.otherwise.is_empty()
            || (!node.children.is_empty() && !matches!(path, "view" | "scroll_view"))
        {
            error(
                "primitive",
                None,
                format!("{path} takes no regions, restyle or else. Only view and scroll_view take children"),
            );
        }
        let required: &[&str] = match path {
            "text" => &["content"],
            "image" => &["src", "alt"],
            "icon" => &["data"],
            _ => &[],
        };
        for name in required {
            match (path, node.props.get(*name)) {
                ("icon", Some(Value::Icon(id))) if self.vocab.icons.iter().any(|i| &i.path == id) => {}
                ("icon", _) => error("primitive", Some(name), "expected a catalog icon".into()),
                (_, Some(Value::Text(_))) => {}
                _ => error("primitive", Some(name), format!("{path} needs {name} as text")),
            }
        }
        for (key, value) in &node.props {
            if key == "style" {
                match value {
                    Value::Sheet(id) => match self.vocab.sheets.get(id) {
                        None if self.stock
                            && id.starts_with("crate::")
                            && id.split("::").all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')) => {}
                        None => error("unknown-sheet", Some(key), format!("unknown project sheet {id}")),
                        Some(s) if !self.vocab.tokens.iter().any(|t| t.vocabulary == s.vocabulary) => {
                            error("sheet-vocabulary", Some(key), format!("{id} uses unregistered vocabulary {}", s.vocabulary))
                        }
                        _ => {}
                    },
                    _ => error("sheet", Some(key), "style accepts only a sheet reference".into()),
                }
            } else if !required.contains(&key.as_str()) {
                error("unknown-prop", Some(key), format!("{path} has no {key}"));
            }
        }
        for child in &node.children {
            self.node(child)
        }
    }

    fn no_props_or_regions(&mut self, node: &Node) {
        if !node.props.is_empty() || !node.regions.is_empty() || !node.restyle.is_empty() {
            self.out.push(Diagnostic::error(
                "node-kind",
                Some(&node.id),
                None,
                "only a component node takes `props`, `regions` or `restyle`",
            ));
        }
    }

    fn component(&mut self, node: &Node, path: &str) {
        let id = node.id.as_str();
        let Some(spec) = self.vocab.component(path) else {
            if self.stock && crate::stock::custom(self.model, path) {
                for (key, value) in &node.props {
                    let mut refs = Vec::new();
                    value.refs(&mut refs);
                    for name in refs {
                        if self.ref_type(&name).is_none() {
                            self.unknown_ref(id, key, &name);
                        }
                    }
                    let mut handlers = Vec::new();
                    value.handlers(&mut handlers);
                    for name in handlers {
                        if self.model.handler(&name).is_none() {
                            self.out.push(Diagnostic::error("unknown-handler", Some(id), Some(key), format!("unknown handler {name}")));
                        }
                    }
                }
                for child in node.children.iter().chain(node.regions.values()) {
                    self.node(child);
                }
                return;
            }
            let near = self.vocab.suggest(path);
            let hint = if near.is_empty() { String::new() } else { format!("; did you mean {}?", near.join(" or ")) };
            self.out.push(Diagnostic::error("unknown-component", Some(id), None, format!("no component `{path}` in the catalog{hint}")));
            return;
        };
        if !self.model.allows(spec.tier) {
            self.out.push(Diagnostic::error(
                "palette",
                Some(id),
                None,
                format!("`{path}` is a {} component, off for this file: add \"{}\" to its `palette`", spec.tier.as_str(), spec.tier.as_str()),
            ));
        }
        if !node.otherwise.is_empty() {
            self.out.push(Diagnostic::error("node-kind", Some(id), Some("else"), "only an `if` node has `else`"));
        }
        for (name, value) in &node.props {
            match spec.field(name) {
                None => self.unknown_prop(id, spec, name),
                Some(f) if f.children => self.out.push(Diagnostic::error(
                    "children-as-prop",
                    Some(id),
                    Some(name),
                    format!("`{name}` is {}'s children: put nodes under `children`", spec.name),
                )),
                Some(f) if f.control.is_region() => self.out.push(Diagnostic::error(
                    "region-as-prop",
                    Some(id),
                    Some(name),
                    format!("`{name}` is a region: give it a node under `regions`"),
                )),
                Some(f) => self.value(id, f, value),
            }
        }
        for (name, child) in &node.regions {
            match spec.field(name) {
                Some(f) if f.control.is_region() && !f.children => {}
                Some(_) => self.out.push(Diagnostic::error(
                    "not-a-region",
                    Some(id),
                    Some(name),
                    format!("`{name}` is not a region of {}; set it under `props`", spec.name),
                )),
                None => self.unknown_prop(id, spec, name),
            }
            self.node(child);
        }
        if !node.children.is_empty() && spec.children_field().is_none() {
            self.out.push(Diagnostic::error("no-children", Some(id), Some("children"), format!("{} takes no children", spec.name)));
        }
        for c in &node.children {
            self.node(c);
        }
        self.restyle(node, spec);
    }

    fn unknown_prop(&mut self, id: &str, spec: &ComponentSpec, name: &str) {
        let names: Vec<&str> = spec.fields.iter().filter(|f| !f.children).map(|f| f.name.as_str()).collect();
        self.out.push(Diagnostic::error(
            "unknown-prop",
            Some(id),
            Some(name),
            format!("{} has no prop `{name}` (props: {})", spec.name, names.join(", ")),
        ));
    }

    fn unknown_ref(&mut self, node: &str, at: &str, r: &str) {
        self.out.push(Diagnostic::error(
            "unknown-state",
            Some(node),
            Some(at),
            format!("`{r}` is not a state, derived value or `for` entry"),
        ));
    }

    /// The type of a state, derived value or `for` entry in scope.
    fn ref_type(&self, r: &str) -> Option<String> {
        self.items.get(r).cloned().or_else(|| self.model.value_type(r).map(str::to_string))
    }

    fn value(&mut self, id: &str, field: &FieldSpec, value: &Value) {
        let at = Some(field.name.as_str());
        let (binding, carried) = field.binding();
        match value {
            Value::Bind(r) => {
                if binding != Binding::TwoWay {
                    self.out.push(Diagnostic::error(
                        "bad-binding",
                        Some(id),
                        at,
                        format!("`{}` is not two-way ({}); use {{\"read\": \"{r}\"}}", field.name, field.type_name),
                    ));
                    return;
                }
                match self.model.state(r) {
                    None if self.model.derived(r).is_some() || self.items.contains_key(r) => self.out.push(Diagnostic::error(
                        "bad-binding",
                        Some(id),
                        at,
                        format!("`{r}` is read-only; only a state can be bound two-way"),
                    )),
                    None => self.unknown_ref(id, &field.name, r),
                    Some(s) if normalize_type(&s.ty) != carried => self.out.push(Diagnostic::error(
                        "type-mismatch",
                        Some(id),
                        at,
                        format!("`{}` binds a {carried}; state `{r}` is a {}", field.name, s.ty),
                    )),
                    Some(_) => {}
                }
            }
            Value::Read(r) => {
                if !matches!(binding, Binding::Reactive | Binding::Read) {
                    let why = match binding {
                        Binding::TwoWay => format!("`{}` is two-way: use {{\"bind\": \"{r}\"}}", field.name),
                        _ => format!("`{}` is fixed when the component is built ({}), so it can't follow state", field.name, field.type_name),
                    };
                    self.out.push(Diagnostic::error("bad-binding", Some(id), at, why));
                    return;
                }
                match self.ref_type(r) {
                    None => self.unknown_ref(id, &field.name, r),
                    Some(ty) if normalize_type(&ty) != carried => self.out.push(Diagnostic::error(
                        "type-mismatch",
                        Some(id),
                        at,
                        format!("`{}` reads a {carried}; `{r}` is a {ty}", field.name),
                    )),
                    Some(_) => {}
                }
            }
            Value::Slot(s) => {
                if !is_ident(s) {
                    self.out.push(Diagnostic::error("bad-id", Some(id), at, format!("slot `{s}` must be a snake_case identifier")));
                }
            }
            other => {
                if let Err(e) = to_control_value(other, &field.control, self.vocab) {
                    self.out.push(Diagnostic::error(
                        "bad-value",
                        Some(id),
                        at,
                        format!("`{}` ({}): {e}", field.name, describe(&field.control)),
                    ));
                    return;
                }
                let mut handlers = Vec::new();
                other.handlers(&mut handlers);
                for h in handlers {
                    if self.model.handler(&h).is_none() {
                        self.out.push(Diagnostic::error("unknown-handler", Some(id), at, format!("no handler `{h}`")));
                    }
                }
                let mut refs = Vec::new();
                other.refs(&mut refs);
                if !refs.is_empty() {
                    self.out.push(Diagnostic::error(
                        "nested-binding",
                        Some(id),
                        at,
                        "a binding goes on the prop itself, not inside a list or record",
                    ));
                }
                if let (Value::Handler(_), Binding::Plain | Binding::Reactive) = (other, binding) {
                    if !field.control.is_handler() {
                        self.out.push(Diagnostic::error("bad-value", Some(id), at, format!("`{}` is not a handler", field.name)));
                    }
                }
            }
        }
    }

    fn restyle(&mut self, node: &Node, spec: &ComponentSpec) {
        if node.restyle.is_empty() {
            return;
        }
        let id = node.id.as_str();
        let Some(styles) = &spec.styles else {
            self.out.push(Diagnostic::error("restyle", Some(id), Some("restyle"), format!("{} has no restyle slots", spec.name)));
            return;
        };
        for (slot, props) in &node.restyle {
            if !styles.slots.iter().any(|s| &s.name == slot) {
                let names: Vec<&str> = styles.slots.iter().map(|s| s.name.as_str()).collect();
                self.out.push(Diagnostic::error(
                    "restyle",
                    Some(id),
                    Some(slot),
                    format!("{} has no slot `{slot}` (slots: {})", spec.name, names.join(", ")),
                ));
                continue;
            }
            for (property, value) in props {
                let at = format!("{slot}.{property}");
                let Some(kind) = self.vocab.style_properties.get(property) else {
                    self.out.push(Diagnostic::error("restyle", Some(id), Some(&at), format!("`{property}` is not a style property")));
                    continue;
                };
                let Value::Token(path) = value else {
                    self.out.push(Diagnostic::error(
                        "restyle",
                        Some(id),
                        Some(&at),
                        format!("a restyle takes tokens only ({{\"token\": \"…\"}}), got `{}`", value.kind()),
                    ));
                    continue;
                };
                match self.vocab.token(path) {
                    None => self.out.push(Diagnostic::error("unknown-token", Some(id), Some(&at), format!("no token `{path}`"))),
                    Some(t) if &t.value_type != kind => self.out.push(Diagnostic::error(
                        "token-kind",
                        Some(id),
                        Some(&at),
                        format!("`{property}` takes a {kind}; `{path}` is a {}", t.value_type),
                    )),
                    Some(_) => {}
                }
            }
        }
    }
}

/// Whether a literal value can initialise a state of type `ty`.
pub(crate) fn literal_fits(value: &Value, ty: &str) -> Result<(), String> {
    let ty = normalize_type(ty);
    let ok = match (ty.as_str(), value) {
        ("String", Value::Text(_)) | ("bool", Value::Bool(_)) => true,
        ("f32" | "f64", Value::Number(_)) => true,
        ("i32", Value::Number(n)) => n.fract() == 0.0 && (i32::MIN as f64..=i32::MAX as f64).contains(n),
        ("u32", Value::Number(n)) => n.fract() == 0.0 && (0.0..=u32::MAX as f64).contains(n),
        ("i8" | "i16" | "i64" | "isize" | "u8" | "u16" | "u64" | "usize", Value::Number(n)) => n.fract() == 0.0,
        (t, Value::None) => t.starts_with("Option<"),
        (t, Value::Some(inner)) => match t.strip_prefix("Option<").and_then(|t| t.strip_suffix('>')) {
            Some(inner_ty) => return literal_fits(inner, inner_ty),
            None => false,
        },
        (t, Value::List(items)) => match t.strip_prefix("Vec<").and_then(|t| t.strip_suffix('>')) {
            Some(entry) => return items.iter().try_for_each(|v| literal_fits(v, entry)),
            None => false,
        },
        _ => false,
    };
    if ok {
        Ok(())
    } else {
        Err(format!("a `{}` value can't initialise a {ty}", value.kind()))
    }
}

fn server_path(path: &str) -> bool {
    path.strip_prefix("crate::").is_some_and(|s| s.split("::").all(is_ident))
}

fn is_ident(s: &str) -> bool {
    let mut chars = s.chars();
    chars.next().is_some_and(|c| c == '_' || c.is_ascii_lowercase())
        && chars.all(|c| c == '_' || c.is_ascii_lowercase() || c.is_ascii_digit())
}

/// Whether `control` takes the given value kind at all (for `vocabulary`'s
/// "accepts" list).
pub fn accepts(field: &FieldSpec) -> Vec<&'static str> {
    let mut out = Vec::new();
    let (binding, _) = field.binding();
    let literal = |c: &Control, out: &mut Vec<&'static str>| match c {
        Control::Text => out.push("text"),
        Control::Bool => out.push("bool"),
        Control::Number { .. } => out.push("number"),
        Control::Choice(_) => out.push("choice"),
        Control::Group(_) => out.extend(["record", "group"]),
        Control::List { .. } => out.push("list"),
        Control::Handler => out.push("handler"),
        Control::Element { .. } => out.push("region"),
        _ => {}
    };
    match &field.control {
        Control::Optional { inner, .. } => {
            literal(inner, &mut out);
            out.extend(["some", "none"]);
        }
        c => literal(c, &mut out),
    }
    match binding {
        Binding::TwoWay => out.push("bind"),
        Binding::Reactive | Binding::Read => out.push("read"),
        Binding::Plain => {}
    }
    if !field.control.is_region() {
        out.push("slot");
    }
    out
}
