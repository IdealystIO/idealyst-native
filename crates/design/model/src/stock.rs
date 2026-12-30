//! Release contract shared by the web player and the stock MCP.
use crate::{Model, Node, NodeKind, Tier, Value, Vocabulary, app::App, vocab::KIT_CRATES};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// The idea-ui release the stock kit is: the version new designs pin and the
/// one a pinned design is checked against. It is written by hand because this
/// crate is data only and published on its own, so it can neither depend on
/// idea-ui nor read its manifest at build time. design-preview's
/// `tests/stock.rs` holds it to idea-ui's version, and the release skill moves
/// it when idea-ui is released.
pub const KIT: &str = "35.0.1";
pub const MAX_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_NODES: usize = 2000;
pub const MAX_DEPTH: usize = 64;
const MAX_EXPANDED: usize = 10000;

#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Theme {
    #[serde(default)]
    pub base: Base,
    #[serde(default)]
    pub tokens: BTreeMap<String, Token>,
}
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Base {
    #[default]
    Light,
    Dark,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Token {
    Color(String),
    Px(f32),
    Number(f32),
}

impl Theme {
    pub fn check(&self, v: &Vocabulary) -> Result<(), String> {
        for (path, value) in &self.tokens {
            let spec = v
                .token(path)
                .ok_or_else(|| format!("unknown theme token {path}"))?;
            let valid = match (spec.value_type.as_str(), value) {
                ("Color", Token::Color(s)) => {
                    matches!(s.len(), 7 | 9)
                        && s.starts_with('#')
                        && s[1..].bytes().all(|x| x.is_ascii_hexdigit())
                }
                ("Length", Token::Px(n)) => (0.0..=10000.).contains(n),
                ("Number", Token::Number(n)) => n.is_finite(),
                _ => false,
            };
            if !valid {
                return Err(format!(
                    "theme.tokens.{path}: expected {} (color #RRGGBB or #RRGGBBAA, px 0–10000, or number)",
                    spec.value_type
                ));
            }
        }
        Ok(())
    }
}

/// Whether a design pinned to kit `request` opens in the `installed` kit
/// without a retarget: the same major, at the same or an earlier minor and
/// patch. A minor release only adds to the kit (props, components,
/// tokens), so what a design names in an earlier minor still exists.
fn compatible(request: &str, installed: &str) -> bool {
    fn version(s: &str) -> Option<[u32; 3]> {
        let mut parts = s.split('.');
        let mut v = [0; 3];
        for n in &mut v {
            let part = parts.next()?;
            *n = part.parse().ok()?;
            if part != n.to_string() {
                return None;
            }
        }
        parts.next().is_none().then_some(v)
    }
    matches!((version(request), version(installed)), (Some(a), Some(b)) if a[0] == b[0] && a[1..] <= b[1..])
}

pub fn target(format: u32, kit: Option<&str>, allow_legacy: bool) -> Result<(), String> {
    match (format, kit) {
        (1, None) if allow_legacy => Ok(()),
        (1, None) => Err(format!(
            "Untargeted format 1. Try kit {KIT} with try_legacy: true to label unknown project components for this preview only."
        )),
        (1 | 2, Some(id)) if compatible(id, KIT) => Ok(()),
        (1 | 2, Some(id)) => Err(format!(
            "requested kit {id}, installed {KIT}. Open the matching previewer or explicitly upgrade and recheck the design."
        )),
        (2, None) => Err(format!("format 2 needs a kit, installed {KIT}")),
        _ => Err(format!("unsupported design format {format}")),
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum Sample {
    Failure {
        error: String,
    },
    Success {
        ok: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rows: Option<Vec<String>>,
    },
}

pub struct Checked {
    pub model: Model,
    pub notes: Vec<String>,
    pub placeholders: BTreeSet<String>,
}

pub fn app_theme(
    app: &App,
    screens: &[Model],
    v: &Vocabulary,
    allow_legacy: bool,
) -> Result<Theme, String> {
    target(app.format, app.kit.as_deref(), allow_legacy)?;
    let theme = app.theme.clone().unwrap_or_default();
    theme.check(v)?;
    for (route, m) in app.routes.iter().zip(screens) {
        if m.kit != app.kit {
            return Err(format!(
                "{}: screen kit {:?} differs from app kit {:?}",
                route.id, m.kit, app.kit
            ));
        }
        if m.theme.as_ref().is_some_and(|t| t != &theme) {
            return Err(format!(
                "{}: screen theme conflicts with app theme",
                route.id
            ));
        }
    }
    Ok(theme)
}

pub fn check(
    model: &Model,
    v: &Vocabulary,
    legacy: bool,
    forced: &BTreeMap<String, Value>,
) -> Result<Checked, String> {
    target(model.format, model.kit.as_deref(), legacy)?;
    if let Some(t) = &model.theme {
        t.check(v)?
    }
    for (id, value) in forced {
        let ty = model
            .state(id)
            .map(|s| &s.ty)
            .or_else(|| model.derived.iter().find(|d| &d.id == id).map(|d| &d.ty))
            .ok_or_else(|| format!("unknown forced state {id}"))?;
        crate::check::literal_fits(value, ty).map_err(|e| format!("state {id}: {e}"))?;
    }
    let mut notes = Vec::new();
    if model.kit.is_none() {
        notes.push(format!("Untargeted file, trying {KIT} without saving"))
    }
    let mut lengths = BTreeMap::new();
    let mut count = |id: &str, n: usize| {
        let max = lengths.entry(id.to_owned()).or_insert(0usize);
        *max = (*max).max(n);
    };
    for s in &model.state {
        if let Value::List(items) = &s.init {
            count(&s.id, items.len())
        }
    }
    for (id, value) in forced {
        if let Value::List(items) = value {
            count(id, items.len())
        }
    }
    for r in &model.resources {
        notes.push(format!(
            "{}: sample data only, fetch {} deferred",
            r.id, r.fetch
        ));
        if let crate::model::ResourcePreview::Rows(rows) = &r.preview {
            count(&r.id, rows.len())
        }
    }
    for d in &model.derived {
        notes.push(format!(
            "{}: derived slot {} uses forced value or default",
            d.id, d.slot
        ))
    }
    for h in &model.handlers {
        if let Some(slot) = &h.slot {
            notes.push(format!("{}: handler slot {slot}", h.id))
        }
        for a in &h.actions {
            match a {
                crate::Action::Call {
                    call,
                    preview,
                    refresh,
                    ..
                } => {
                    notes.push(format!(
                        "{call}: server signature deferred, {}",
                        if preview.is_some() {
                            "sample only"
                        } else {
                            "no sample, call unplayed"
                        }
                    ));
                    if let Some(Sample::Success {
                        rows: Some(rows), ..
                    }) = preview
                    {
                        if let Some(id) = refresh {
                            count(id, rows.len())
                        }
                    }
                }
                crate::Action::Set {
                    set,
                    to: Value::List(items),
                } => count(set, items.len()),
                _ => {}
            }
        }
    }
    fn bound(
        n: &Node,
        depth: usize,
        scale: usize,
        lengths: &BTreeMap<String, usize>,
        budget: &mut usize,
    ) -> Result<(), String> {
        if depth > MAX_DEPTH {
            return Err(format!("{}: exceeds {MAX_DEPTH} levels", n.id));
        }
        *budget = budget
            .checked_sub(scale)
            .ok_or_else(|| format!("{}: exceeds {MAX_EXPANDED} expanded nodes", n.id))?;
        let times = n
            .each
            .as_ref()
            .and_then(|id| lengths.get(id))
            .copied()
            .unwrap_or(1)
            .max(1);
        let next = scale.saturating_mul(times);
        if next > MAX_EXPANDED {
            return Err(format!("{}: too many expanded rows", n.id));
        }
        for child in n.regions.values().chain(&n.children).chain(&n.otherwise) {
            bound(child, depth + 1, next, lengths, budget)?
        }
        Ok(())
    }
    let mut budget = MAX_EXPANDED;
    bound(&model.tree, 1, 1, &lengths, &mut budget)?;
    if model.tree.walk().len() > MAX_NODES {
        return Err(format!("exceeds {MAX_NODES} nodes"));
    }
    let diagnostics = crate::check::stock(model, v);
    let lines = diagnostics
        .iter()
        .map(|d| {
            format!(
                "{}: {}",
                d.node.as_deref().or(d.at.as_deref()).unwrap_or(&model.name),
                d.message
            )
        })
        .collect::<Vec<_>>();
    if crate::has_errors(&diagnostics) {
        return Err(lines.join("\n"));
    }
    notes.extend(lines);
    let mut copy = model.clone();
    let mut placeholders = BTreeSet::new();
    fn substitute(
        n: &mut Node,
        v: &Vocabulary,
        notes: &mut Vec<String>,
        placeholders: &mut BTreeSet<String>,
    ) {
        let id = &n.id;
        if !n.restyle.is_empty() {
            notes.push(format!("{id}: restyle unavailable, showing theme defaults"))
        }
        for (prop, value) in &n.props {
            if let Value::Slot(s) = value {
                notes.push(format!("{id}.{prop}: slot {s} uses default"))
            }
        }
        let label = match n.kind() {
            Some(NodeKind::Component(path)) if v.component(path).is_none() => {
                Some(format!("Project component {path}"))
            }
            Some(NodeKind::Code(slot)) => Some(format!("Code slot {slot}")),
            // The stock page loads project images (`/assets/…`, served by
            // the live preview and design_preview) and `https://` addresses
            // (its policy allows both); any other source has nothing to load
            // from there, so it keeps the labelled placeholder.
            Some(NodeKind::Primitive("image")) if !n.props.get("src").is_some_and(drawable_src) => Some(format!(
                "Image unavailable ({})",
                match n.props.get("alt") {
                    Some(Value::Text(t)) => t,
                    _ => "",
                }
            )),
            _ => None,
        };
        if let Some(label) = label {
            let text = format!("{id} · {label}");
            notes.push(text.clone());
            placeholders.insert(id.clone());
            *n = Node::component(id, "idea_ui::Typography").with_prop("content", Value::Text(text));
            return;
        }
        if matches!(n.props.get("style"), Some(Value::Sheet(_))) {
            if let Some(Value::Sheet(s)) = n.props.remove("style") {
                notes.push(format!("{id}: omitted project sheet {s}"))
            }
        }
        for child in n
            .regions
            .values_mut()
            .chain(&mut n.children)
            .chain(&mut n.otherwise)
        {
            substitute(child, v, notes, placeholders)
        }
    }
    substitute(&mut copy.tree, v, &mut notes, &mut placeholders);
    if !placeholders.is_empty() && !copy.allows(Tier::Kit) {
        copy.palette.push(Tier::Kit)
    }
    Ok(Checked {
        model: copy,
        notes,
        placeholders,
    })
}

/// Whether the stock page can load an `image` primitive's `src`: a project
/// image (`/assets/<name>`) or an `https://` address.
fn drawable_src(src: &Value) -> bool {
    matches!(src, Value::Text(t) if t.starts_with("/assets/") || t.starts_with("https://"))
}

pub fn is_project_path(path: &str) -> bool {
    let mut parts = path.split("::");
    let first = parts.next().unwrap_or("");
    !KIT_CRATES.contains(&first)
        && parts.next().is_some()
        && path
            .split("::")
            .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
}
pub(crate) fn custom(model: &Model, path: &str) -> bool {
    is_project_path(path)
        && model.allows(Tier::Project)
        && (model.format == 1 || model.project_components.iter().any(|p| p == path))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn earlier_patch_opens_silently() {
        assert!(compatible("32.0.0", "32.0.2"));
        for id in ["32.0.3", "31.0.1", "32.1.0", "32.0", "bad"] {
            assert!(!compatible(id, "32.0.2"))
        }
    }

    /// The kit moved to 32.2.0 and every file pinned to 32.0.0 (the
    /// fixtures, people's designs) would have needed a retarget: an
    /// earlier minor of the same major opens silently.
    #[test]
    fn regression_an_earlier_minor_of_the_same_major_opens_silently() {
        assert!(compatible("32.0.0", "32.2.0"));
        assert!(compatible("32.1.9", "32.2.0"));
        for id in ["32.3.0", "32.2.1", "33.0.0", "31.9.0"] {
            assert!(!compatible(id, "32.2.0"), "{id}");
        }
    }
}

/// Resolve only entries from this upload, never the filesystem or a URL.
pub fn open(source: &str) -> Result<(Option<App>, Vec<Model>), String> {
    if source.len() > MAX_BYTES {
        return Err("design exceeds 4 MiB".into());
    }
    let mut value: serde_json::Value =
        serde_json::from_str(source).map_err(|e| format!("invalid JSON: {e}"))?;
    if value.get("app").is_none() {
        if value["kind"] == "app" {
            return Err("upload an object with app and screens keyed by route screen path".into());
        }
        return Ok((None, vec![Model::load(source)?]));
    }
    let app: App = serde_json::from_value(value["app"].take()).map_err(|e| format!("app: {e}"))?;
    let screens = app.resolve(|path| {
        let r = app.routes.iter().find(|r| r.screen == path).unwrap();
        let entry = value["screens"]
            .get(path)
            .ok_or_else(|| format!("missing screen for route {}", r.id))?;
        Model::load(&entry.to_string())
    })?;
    Ok((Some(app), screens))
}
