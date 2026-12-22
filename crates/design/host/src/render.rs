//! Render a model with the real components and theme, over SSR.
//!
//! The model's nodes are built by design-live's walker in its still mode
//! (`design_live::walk::Walker::still`), the same walker a live design in
//! an app uses: each node through its component's preview, state made once
//! per render as real signals, handlers attaching no-ops, a slot keeping
//! the prop's default and a `code` node drawing its slot's name. Here that
//! tree renders over SSR.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

use design_live::walk::Walker;
use design_model::app::{App, Navigator};
use design_model::{Model, Node, NodeKind, Value, Vocabulary};
use runtime_core::{Element, component, rx, signal, ui};
include!(concat!(env!("OUT_DIR"), "/frame.rs"));

use runtime_core::previews::ControlValue;
use serde::{Deserialize, Serialize};

/// Which theme a render installs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemeChoice {
    /// The app's own theme (its `brand.rs` install).
    #[default]
    App,
    /// The app's theme with every token perturbed: a kit node always
    /// changes under it, a fixed value doesn't.
    Probe,
}

/// What to render.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RenderRequest {
    pub width: f32,
    #[serde(default = "default_height")]
    pub height: f32,
    #[serde(default)]
    pub theme: ThemeChoice,
    /// State or derived values to force, as model values
    /// (`{"confirm_delete": {"bool": true}}`).
    #[serde(default)]
    pub state: BTreeMap<String, Value>,
}

fn default_height() -> f32 {
    900.0
}

/// A finished render.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Rendered {
    /// The rendered body markup.
    pub html: String,
    /// The CSS the render registered, theme variables included.
    pub head_css: String,
    /// A whole HTML document (what a screenshot loads).
    pub document: String,
    /// The visible text, in order.
    pub text: String,
    /// One entry per model node, in tree order.
    pub outline: Vec<OutlineEntry>,
    /// What the preview couldn't show as the app will (a slot's value, a
    /// `code` node).
    pub notes: Vec<String>,
    /// The theme and mode a format-3 render drew in ([`crate::v3`]);
    /// `None` for format 2, which draws in the app's own theme.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub showing: Option<crate::v3::Showing>,
}

/// One node in a render's outline.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OutlineEntry {
    pub depth: usize,
    pub id: String,
    /// The component's name, or `if` / `for` / `code` (format 3: the
    /// primitive, `match`, `slot <name>`, `native <Name>`).
    pub what: String,
    /// The node's literal text props.
    pub texts: Vec<String>,
    /// Whether all of `texts` are on the page; `None` with no texts.
    pub shown: Option<bool>,
}

/// A render that failed, mapped to the node that failed when one can be
/// singled out.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RenderError {
    pub node: Option<String>,
    pub message: String,
}

/// Render `model` as `request` asks. `install_theme` is the app's theme
/// install, run first in the render's world.
pub fn render(model: &Model, vocab: &Vocabulary, install_theme: fn(), request: &RenderRequest) -> Result<Rendered, RenderError> {
    render_route(model, vocab, install_theme, request, None)
}

/// A still preview uses the selected screen in the same frame as the navigator.
pub fn render_route(
    model: &Model,
    vocab: &Vocabulary,
    install_theme: fn(),
    request: &RenderRequest,
    frame: Option<(App, String)>,
) -> Result<Rendered, RenderError> {
    let page = match ssr(model, vocab, install_theme, request, None, frame) {
        Ok(page) => page,
        Err(message) => {
            // The builder's own failures name their node; a component's
            // panic is found by rendering nodes alone.
            let named = message.strip_prefix("node `").and_then(|r| r.split_once('`')).map(|(id, _)| id.to_string());
            let node = named.or_else(|| culprit(model, vocab, install_theme, request));
            return Err(RenderError { node, message });
        }
    };
    let (page, notes) = page;
    let text = rendered_text(&page.html, &page.head_css);
    let outline = outline(model, &text);
    let document = backend_ssr::render_document(&page, None, None, None);
    Ok(Rendered { html: page.html, head_css: page.head_css, document, text, outline, notes, showing: None })
}

/// Render only the node `only` (its regions and children left out) when
/// set, else the whole model. On its own thread with a large stack: a
/// fresh world and theme, like a fresh SSR request, and a panic is caught.
pub(crate) fn ssr(
    model: &Model,
    vocab: &Vocabulary,
    install_theme: fn(),
    request: &RenderRequest,
    only: Option<String>,
    frame: Option<(App, String)>,
) -> Result<(backend_ssr::RenderedPage, Vec<String>), String> {
    let vocab = vocab.clone();
    let request = request.clone();
    let model_json = model.save();
    std::thread::Builder::new()
        .stack_size(32 << 20)
        .spawn(move || {
            let model = Model::load(&model_json).expect("a saved model loads");
            let notes = Rc::new(RefCell::new(Vec::new()));
            let out = notes.clone();
            let page = backend_ssr::newcore::render_path_with("/", |_| {}, move || {
                // SSR seeds its own (desktop) viewport first; this is what
                // every breakpoint read in the build then sees.
                runtime_shared::set_viewport_size(runtime_shared::ViewportSize::new(request.width, request.height));
                install_theme();
                if request.theme == ThemeChoice::Probe {
                    crate::probe::install_probe_tokens();
                }
                let walker = Walker::still(Rc::new(model), Rc::new(vocab), &request.state, out);
                match only {
                    Some(id) => {
                        let node = walker.model().tree.find(&id).cloned().expect("the node exists");
                        let bare = Node { regions: Default::default(), children: Vec::new(), otherwise: Vec::new(), ..node };
                        walker.node(&bare, &HashMap::new())
                    }
                    None => {
                        let tree = walker.model().tree.clone();
                        let screen=walker.node(&tree, &HashMap::new());
                        let Some((app,active))=frame else {return screen};
                        let tabs=signal(app.routes.into_iter().map(|r|Tab::new(r.id,r.label)).collect::<Vec<_>>());
                        ui!{RouteFrame(tabs=tabs, active=active, navigate=Rc::new(|_:&str|{}) as Rc<dyn Fn(&str)>, swap=app.navigator==Navigator::Swap, sidebar_title=app.sidebar_title){screen}}
                    }
                }
            });
            let notes = notes.borrow().clone();
            (page, notes)
        })
        .expect("spawn a render thread")
        .join()
        .map_err(|panic| {
            panic
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| panic.downcast_ref::<&str>().map(|s| s.to_string()))
                .unwrap_or_else(|| "the render panicked".to_string())
        })
}

/// The first component node that fails on its own: where a failed render
/// most likely broke.
pub(crate) fn culprit(model: &Model, vocab: &Vocabulary, install_theme: fn(), request: &RenderRequest) -> Option<String> {
    let ids: Vec<String> = model
        .tree
        .walk()
        .into_iter()
        .filter(|n| matches!(n.kind(), Some(NodeKind::Component(_))))
        .map(|n| n.id.clone())
        .collect();
    // Deepest first: a parent built alone renders without the child that
    // broke it.
    ids.into_iter()
        .rev()
        .find(|id| ssr(model, vocab, install_theme, request, Some(id.clone()), None).is_err())
}

/// A model control value as the preview layer's: the walker's, shared so
/// the spelling path lowers values exactly as a render does.
pub(crate) fn runtime_value(v: &design_model::ControlValue) -> ControlValue {
    design_live::walk::runtime_value(v)
}

/// Exclude collapsed panes from outlines. SplitView keeps both regions
/// mounted, with a transparent, clipped frame on the hidden one.
pub fn rendered_text(html: &str, css: &str) -> String {
    let styles = crate::probe::resolve(html, css);
    let mut styles = styles.iter();
    let mut hidden = 0usize;
    let mut out = String::new();
    for chunk in html.split('<') {
        let Some((tag, tail)) = chunk.split_once('>') else {
            out.push_str(chunk);
            continue;
        };
        if tag.starts_with('/') {
            hidden = hidden.saturating_sub(1);
        } else if !tag.starts_with('!') {
            let name = tag.split([' ', '/']).next().unwrap_or_default();
            let style = styles.next().map(|(_, s)| s);
            if !tag.ends_with('/')
                && !matches!(
                    name,
                    "input"
                        | "img"
                        | "br"
                        | "hr"
                        | "source"
                        | "track"
                        | "wbr"
                        | "meta"
                        | "link"
                        | "area"
                        | "base"
                        | "col"
                        | "embed"
                        | "param"
                )
            {
                if hidden > 0
                    || style.is_some_and(|s| {
                        s.get("opacity").and_then(|v| v.parse::<f32>().ok()) == Some(0.)
                            && s.get("overflow").is_some_and(|v| v == "hidden")
                    })
                {
                    hidden += 1;
                }
            }
        }
        if hidden == 0 {
            if !out.ends_with(' ') {
                out.push(' ');
            }
            out.push_str(tail);
        }
    }
    decode_entities(out)
}

/// HTML text with tags stripped and the common entities decoded.
pub fn visible_text(html: &str) -> String {
    let mut out = String::with_capacity(html.len() / 4);
    let mut in_tag = false;
    for c in html.chars() {
        match c {
            '<' => in_tag = true,
            '>' => {
                in_tag = false;
                if !out.ends_with(' ') {
                    out.push(' ');
                }
            }
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    decode_entities(out)
}

fn decode_entities(out: String) -> String {
    out.replace("&amp;", "&").replace("&#39;", "'").replace("&quot;", "\"").replace("&lt;", "<").replace("&gt;", ">")
}

/// The model's nodes with whether their text reached the page.
fn outline(model: &Model, text: &str) -> Vec<OutlineEntry> {
    let mut out = Vec::new();
    walk_outline(&model.tree, 0, text, &mut out);
    out
}

fn walk_outline(node: &Node, depth: usize, text: &str, out: &mut Vec<OutlineEntry>) {
    let what = match node.kind() {
        Some(NodeKind::Primitive(path)) => path.to_string(),
        Some(NodeKind::Component(path)) => path.rsplit("::").next().unwrap_or(path).to_string(),
        Some(NodeKind::If) => "if".into(),
        Some(NodeKind::For) => "for".into(),
        Some(NodeKind::Code(slot)) => format!("code {slot}"),
        None => "?".into(),
    };
    let mut texts = Vec::new();
    for v in node.props.values() {
        literal_texts(v, &mut texts);
    }
    let shown = (!texts.is_empty()).then(|| texts.iter().all(|t| text.contains(t.as_str())));
    out.push(OutlineEntry { depth, id: node.id.clone(), what, texts, shown });
    for r in node.regions.values() {
        walk_outline(r, depth + 1, text, out);
    }
    for c in node.children.iter().chain(&node.otherwise) {
        walk_outline(c, depth + 1, text, out);
    }
}

fn literal_texts(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::Text(s) if !s.is_empty() => out.push(s.clone()),
        Value::Some(inner) => literal_texts(inner, out),
        Value::List(vs) | Value::Group(vs) => vs.iter().for_each(|v| literal_texts(v, out)),
        Value::Record { fields, .. } => fields.values().for_each(|v| literal_texts(v, out)),
        _ => {}
    }
}

/// The outline as indented text: what an agent reads first.
pub fn outline_text(outline: &[OutlineEntry]) -> String {
    let mut s = String::new();
    for e in outline {
        let mark = match e.shown {
            Some(true) => "",
            Some(false) => "  (not shown)",
            None => "",
        };
        let texts = if e.texts.is_empty() { String::new() } else { format!(" {:?}", e.texts) };
        s.push_str(&format!("{}{} {}{texts}{mark}\n", "  ".repeat(e.depth), e.id, e.what));
    }
    s
}
