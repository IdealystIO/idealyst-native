//! New models, scaffolded on a kit layout (`idea-ui-layout/RULES.md`,
//! "Choosing a layout"): the layout is picked, not drawn, so a new screen
//! starts with its page, header and body in place.

use std::collections::BTreeMap;

use crate::model::{Model, ModelKind, Node, FORMAT};
use crate::value::Value;
use crate::vocab::Tier;

/// The layouts a model can start from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    /// A scrolling page of sections and forms.
    Content,
    /// A bounded page whose body is one scrolling table or list.
    Table,
    /// A bounded page whose body draws its own scrolling.
    Blank,
}

impl Layout {
    pub fn parse(s: &str) -> Result<Layout, String> {
        match s {
            "content" => Ok(Layout::Content),
            "table" => Ok(Layout::Table),
            "blank" => Ok(Layout::Blank),
            "split_nav" | "split_detail" | "inspector" | "flow" => {
                Err(format!("`{s}` layouts (SplitView, Flow) arrive in phase 2; use content, table or blank"))
            }
            other => Err(format!("unknown layout `{other}`: content, table or blank")),
        }
    }

    /// The `PageVariant` key it maps to.
    fn variant(self) -> &'static str {
        match self {
            Layout::Content => "Content",
            Layout::Table => "Table",
            Layout::Blank => "Blank",
        }
    }
}

/// A new model named `name` on `layout`: a `Page` of that variant, a
/// `PageHeader` titled from the name, and an empty `Stack` body.
pub fn scaffold(kind: ModelKind, name: &str, layout: Layout) -> Result<Model, String> {
    if !name.chars().next().is_some_and(|c| c.is_ascii_uppercase()) || !name.chars().all(|c| c.is_ascii_alphanumeric()) {
        return Err(format!("`{name}` must be a PascalCase identifier"));
    }
    let title = words(name.strip_suffix("Screen").filter(|s| !s.is_empty()).unwrap_or(name));
    let header = Node::component("header", "idea_ui_layout::PageHeader").with_prop("title", Value::Text(title));
    let body = Node::component("body", "idea_ui::Stack").with_prop("gap", Value::Choice("lg".into()));
    let tree = Node::component("page", "idea_ui_layout::Page")
        .with_prop("variant", Value::Choice(layout.variant().into()))
        .with_region("header", header)
        .with_region("body", body);
    Ok(Model {
        format: FORMAT,
        kind,
        name: name.to_string(),
        doc: String::new(),
        palette: vec![Tier::Kit],
        catalog: BTreeMap::new(),
        strict_theme: false,
        output: None,
        state: Vec::new(),
        derived: Vec::new(),
        handlers: Vec::new(),
        tree,
    })
}

/// `NotificationSettings` → `Notification settings`.
fn words(name: &str) -> String {
    let mut out = String::new();
    for (i, c) in name.chars().enumerate() {
        if c.is_uppercase() && i > 0 {
            out.push(' ');
            out.extend(c.to_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}
