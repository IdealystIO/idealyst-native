//! New models, scaffolded on a kit layout (`idea-ui-layout/RULES.md`,
//! "Choosing a layout"): the layout is picked, not drawn, so a new screen
//! starts with its page, header and body in place.

use std::collections::BTreeMap;

use crate::model::{FORMAT, Model, ModelKind, Node};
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
    SplitNav,
    SplitDetail,
    Inspector,
    Flow,
}

impl Layout {
    pub fn parse(s: &str) -> Result<Layout, String> {
        match s {
            "content" => Ok(Layout::Content),
            "table" => Ok(Layout::Table),
            "blank" => Ok(Layout::Blank),
            "split_nav" => Ok(Layout::SplitNav),
            "split_detail" => Ok(Layout::SplitDetail),
            "inspector" => Ok(Layout::Inspector),
            "flow" => Ok(Layout::Flow),
            other => Err(format!(
                "unknown layout `{other}`: content, table, blank, split_nav, split_detail, inspector or flow"
            )),
        }
    }

    /// The page and body share one scrolling decision. A split or flow
    /// needs the bounded space remaining below the page header.
    fn body(self) -> (&'static str, Node) {
        let stack = |id: &str| {
            Node::component(id, "idea_ui::Stack").with_prop("gap", Value::Choice("lg".into()))
        };
        let mode = match self {
            Self::Content => return ("Content", stack("body")),
            Self::Table => return ("Table", stack("body")),
            Self::Blank => return ("Blank", stack("body")),
            Self::Flow => {
                let step = Value::Record {
                    ty: "idea_ui_layout::FlowStep".into(),
                    fields: BTreeMap::from([("title".into(), Value::Text("Details".into()))]),
                };
                let flow = Node::component("flow", "idea_ui_layout::Flow")
                    .with_prop("steps", Value::List(vec![step]))
                    .with_prop("current", Value::Number(0.0))
                    .with_region("body", stack("body"))
                    .with_region("actions", stack("actions"));
                return ("Blank", flow);
            }
            Self::SplitNav => "Nav",
            Self::SplitDetail => "Detail",
            Self::Inspector => "Inspector",
        };
        let split = Node::component("split", "idea_ui_layout::SplitView")
            .with_prop("mode", Value::Choice(mode.into()))
            .with_prop("grow", Value::Bool(true))
            .with_region("first", stack("first"))
            .with_region("second", stack("second"));
        ("Blank", split)
    }
}

/// A new model named `name` on `layout`: a `Page` of that variant, a
/// `PageHeader` titled from the name, and editable content regions.
pub fn scaffold(kind: ModelKind, name: &str, layout: Layout) -> Result<Model, String> {
    if !name.chars().next().is_some_and(|c| c.is_ascii_uppercase())
        || !name.chars().all(|c| c.is_ascii_alphanumeric())
    {
        return Err(format!("`{name}` must be a PascalCase identifier"));
    }
    let title = words(
        name.strip_suffix("Screen")
            .filter(|s| !s.is_empty())
            .unwrap_or(name),
    );
    let header = Node::component("header", "idea_ui_layout::PageHeader")
        .with_prop("title", Value::Text(title));
    let (variant, body) = layout.body();
    let tree = Node::component("page", "idea_ui_layout::Page")
        .with_prop("variant", Value::Choice(variant.into()))
        .with_region("header", header)
        .with_region("body", body);
    Ok(Model {
        format: FORMAT,
        kit: Some(crate::stock::KIT.into()),
        theme: None,
        project_components: Vec::new(),
        kind,
        name: name.to_string(),
        doc: String::new(),
        palette: vec![Tier::Kit],
        catalog: BTreeMap::new(),
        strict_theme: false,
        output: None,
        state: Vec::new(),
        derived: Vec::new(),
        resources: Vec::new(),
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
