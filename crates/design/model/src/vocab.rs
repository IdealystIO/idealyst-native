//! What a project's catalog offers to a design: its components with their
//! props, its `#[declarative_fn]` functions and its icons.
//!
//! The preview host builds it from the catalog of the build it runs (so it
//! always matches the components the previews render) and serves it as
//! JSON. [`Control`] and [`ControlValue`] mirror
//! `runtime_core::previews::{Control, ControlValue}` field for field and
//! share their serde shape, so a component's `"controls"` in the catalog
//! parse here unchanged; the preview layer owns the shape.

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
    /// A handler named by id.
    HandlerId(String),
    List(Vec<ControlValue>),
    Anchor,
}

/// Which palette tier a component belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tier {
    /// idea-ui and the layout kit: the design system.
    Kit,
    /// The app's own `#[component]`s.
    Project,
}

/// The crates whose components are the kit tier.
pub const KIT_CRATES: &[&str] = &["idea_ui", "idea_ui_layout", "idea_ui_nav"];

/// What a design can use from compiled Rust, served by the preview host.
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
    pub icons: Vec<IconSpec>,
    /// Each `#[declarative_fn]`: what a format-3 handler may call.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub functions: Vec<FnSpec>,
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

/// The vocabulary format this crate reads and the host writes.
pub const VOCABULARY_FORMAT: u32 = 1;

/// A component a design can place.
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

    /// The crate generated code imports the author surface from.
    pub fn surface(&self) -> &str {
        if self.surface.is_empty() {
            "runtime_core"
        } else {
            &self.surface
        }
    }

    /// The path a caller imports `defining` by: its crate's public name
    /// for it, or the defining path. The defining crate's own name for it
    /// wins; otherwise a crate that re-exports it (idea-ui re-exports
    /// idea-theme's `tone`), kit crates first.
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

    pub fn icon(&self, path: &str) -> Option<&IconSpec> {
        self.icons.iter().find(|i| i.path == path)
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_renamed_dependencys_components_are_listed_under_the_apps_name_for_it() {
        let button = ComponentSpec {
            path: "idea_ui::Button".into(),
            name: "Button".into(),
            module_path: "idea_ui::components::button".into(),
            file: String::new(),
            tier: Tier::Kit,
            doc: String::new(),
            fields: Vec::new(),
        };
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
        assert!(matches!(controls[1], Control::Optional { .. }));
        let value: ControlValue = serde_json::from_str(r#"{"kind":"optional","of":{"kind":"text","of":"x"}}"#).unwrap();
        assert_eq!(value, ControlValue::Optional(Some(Box::new(ControlValue::Text("x".into())))));
    }
}
