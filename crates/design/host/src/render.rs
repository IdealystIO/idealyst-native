//! Render a model with the real components and theme, over SSR.
//!
//! Each node builds through its component's preview (`Preview::render_filled`):
//! literal props as control values, regions and children as subtrees, and
//! `read` / `bind` props bound to the model's state, made once per render
//! as real signals. Handlers attach no-ops; a slot has no preview value and
//! keeps the prop's default; a `code` node draws its slot's name.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

use design_model::lower::to_control_value;
use design_model::vocab::normalize_type;
use design_model::{Model, Node, NodeKind, Value, Vocabulary};
use runtime_core::previews::{ControlValue, Fill, State};
use runtime_core::{fragment, signal, ui, Element};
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
}

/// One node in a render's outline.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OutlineEntry {
    pub depth: usize,
    pub id: String,
    /// The component's name, or `if` / `for` / `code`.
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
    let page = match ssr(model, vocab, install_theme, request, None) {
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
    let text = visible_text(&page.html);
    let outline = outline(model, &text);
    let document = backend_ssr::render_document(&page, None, None, None);
    Ok(Rendered { html: page.html, head_css: page.head_css, document, text, outline, notes })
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
                let builder = Rc::new(Builder::new(Rc::new(model), Rc::new(vocab), &request.state, out));
                match only {
                    Some(id) => {
                        let node = builder.model.tree.find(&id).cloned().expect("the node exists");
                        let bare = Node { regions: Default::default(), children: Vec::new(), otherwise: Vec::new(), ..node };
                        builder.node(&bare, &HashMap::new())
                    }
                    None => {
                        let tree = builder.model.tree.clone();
                        builder.node(&tree, &HashMap::new())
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
fn culprit(model: &Model, vocab: &Vocabulary, install_theme: fn(), request: &RenderRequest) -> Option<String> {
    let ids: Vec<String> = model
        .tree
        .walk()
        .into_iter()
        .filter(|n| matches!(n.kind(), Some(NodeKind::Component(_))))
        .map(|n| n.id.clone())
        .collect();
    // Deepest first: a parent built alone renders without the child that
    // broke it.
    ids.into_iter().rev().find(|id| ssr(model, vocab, install_theme, request, Some(id.clone())).is_err())
}

/// Builds a model's elements in the render's world.
pub(crate) struct Builder {
    pub(crate) model: Rc<Model>,
    vocab: Rc<Vocabulary>,
    states: HashMap<String, (String, State)>,
    notes: Rc<RefCell<Vec<String>>>,
}

impl Builder {
    pub(crate) fn new(
        model: Rc<Model>,
        vocab: Rc<Vocabulary>,
        forced: &BTreeMap<String, Value>,
        notes: Rc<RefCell<Vec<String>>>,
    ) -> Builder {
        let mut states = HashMap::new();
        for s in &model.state {
            let value = forced.get(&s.id).unwrap_or(&s.init);
            match make_state(&s.ty, Some(value)) {
                Some(state) => {
                    states.insert(s.id.clone(), (s.ty.clone(), state));
                }
                None => notes.borrow_mut().push(format!("state `{}` ({}) has no preview value", s.id, s.ty)),
            }
        }
        for d in &model.derived {
            if !forced.contains_key(&d.id) {
                notes.borrow_mut().push(format!(
                    "derived `{}` comes from slot `{}`, which only runs in the app; previewed as its type's default",
                    d.id, d.slot
                ));
            }
            match make_state(&d.ty, forced.get(&d.id)) {
                Some(state) => {
                    states.insert(d.id.clone(), (d.ty.clone(), state));
                }
                None => notes.borrow_mut().push(format!("derived `{}` ({}) has no preview value", d.id, d.ty)),
            }
        }
        Builder { model, vocab, states, notes }
    }

    fn note(&self, s: String) {
        let mut notes = self.notes.borrow_mut();
        if !notes.contains(&s) {
            notes.push(s);
        }
    }

    fn state(&self, id: &str, items: &HashMap<String, (String, State)>) -> Option<(String, State)> {
        items.get(id).or_else(|| self.states.get(id)).cloned()
    }

    pub(crate) fn node(self: &Rc<Self>, node: &Node, items: &HashMap<String, (String, State)>) -> Element {
        match node.kind() {
            Some(NodeKind::Component(path)) => self.component(node, path, items),
            Some(NodeKind::If) => {
                let shown = match &node.cond {
                    Some(Value::Read(r)) => self.state(r, items).is_some_and(|(ty, s)| truthy(&ty, &s)),
                    _ => false,
                };
                let branch = if shown { &node.children } else { &node.otherwise };
                fragment(branch.iter().map(|c| self.node(c, items)).collect())
            }
            Some(NodeKind::For) => {
                let each = node.each.as_deref().unwrap_or_default();
                let item = node.item.clone().unwrap_or_default();
                let entries: Vec<String> = match self.state(each, items) {
                    Some((ty, s)) if normalize_type(&ty) == "Vec<String>" => s.reader::<Vec<String>>().map(|r| r()).unwrap_or_default(),
                    Some((ty, _)) => {
                        self.note(format!("`for` over `{each}` ({ty}) previews only a Vec<String>"));
                        Vec::new()
                    }
                    None => Vec::new(),
                };
                let mut out = Vec::new();
                for entry in entries {
                    let mut scope = items.clone();
                    scope.insert(item.clone(), ("String".to_string(), State::new(signal(entry))));
                    out.extend(node.children.iter().map(|c| self.node(c, &scope)));
                }
                fragment(out)
            }
            Some(NodeKind::Code(slot)) => {
                self.note(format!("`code` node `{}` draws slot `{slot}`, which only runs in the app", node.id));
                let label = format!("⟨{slot}⟩");
                ui! { text { label } }
            }
            None => fragment(Vec::new()),
        }
    }

    fn component(self: &Rc<Self>, node: &Node, path: &str, items: &HashMap<String, (String, State)>) -> Element {
        let spec = self.vocab.component(path).unwrap_or_else(|| panic!("node `{}`: no component `{path}`", node.id));
        let preview = runtime_core::previews::preview_fn(&spec.module_path, &spec.name)
            .unwrap_or_else(|| panic!("node `{}`: `{path}` has no preview in this host", node.id))();
        let index = |name: &str| preview.fields.iter().position(|f| f.name == name);
        // Unset props are at the component's default, as in the generated
        // call, not at the docs page's example values.
        let mut values: Vec<ControlValue> = preview.fields.iter().map(|f| f.default.clone()).collect();
        let mut fills: Vec<(usize, Fill)> = Vec::new();
        for (name, value) in &node.props {
            let (Some(i), Some(field)) = (index(name), spec.field(name)) else {
                panic!("node `{}`: {} has no prop `{name}`", node.id, spec.name);
            };
            match value {
                Value::Read(r) | Value::Bind(r) => match self.state(r, items) {
                    Some((_, state)) => fills.push((i, Fill::Bound(state))),
                    None => self.note(format!("`{r}` has no preview value; `{}.{name}` is at its default", node.id)),
                },
                Value::Slot(s) => self.note(format!("slot `{s}` only runs in the app; `{}.{name}` is at its default", node.id)),
                literal => match to_control_value(literal, &field.control, &self.vocab) {
                    Ok(v) => values[i] = runtime_value(&v),
                    Err(e) => panic!("node `{}`: `{name}`: {e}", node.id),
                },
            }
        }
        for (name, child) in &node.regions {
            let Some(i) = index(name) else { panic!("node `{}`: {} has no region `{name}`", node.id, spec.name) };
            let this = self.clone();
            let child = child.clone();
            let scope = items.clone();
            fills.push((i, Fill::Region(Rc::new(move || this.node(&child, &scope)))));
        }
        if !node.children.is_empty() {
            let i = preview.fields.iter().position(|f| f.children).unwrap_or_else(|| panic!("node `{}`: {} takes no children", node.id, spec.name));
            let this = self.clone();
            let children = node.children.clone();
            let scope = items.clone();
            fills.push((i, Fill::Region(Rc::new(move || fragment(children.iter().map(|c| this.node(c, &scope)).collect())))));
        }
        if !node.restyle.is_empty() {
            self.note(format!("`{}`'s restyle shows in generated code; the preview draws the theme's look", node.id));
        }
        preview.render_filled(&values, &fills)
    }
}

/// A model control value as the preview layer's (the two share one serde
/// shape, pinned by this crate's tests).
pub(crate) fn runtime_value(v: &design_model::ControlValue) -> ControlValue {
    serde_json::from_value(serde_json::to_value(v).expect("serializes")).expect("the preview layer reads a model control value")
}

/// Whether an `if` over a state of type `ty` shows its branch.
fn truthy(ty: &str, s: &State) -> bool {
    match normalize_type(ty).as_str() {
        "bool" => s.reader::<bool>().is_some_and(|r| r()),
        "Option<String>" => s.reader::<Option<String>>().is_some_and(|r| r().is_some()),
        _ => false,
    }
}

/// State of type `ty` holding `value` (its type's default when `None`).
/// `None` for a type the preview can't make.
fn make_state(ty: &str, value: Option<&Value>) -> Option<State> {
    macro_rules! number {
        ($t:ty) => {
            Some(State::new(signal(match value {
                Some(Value::Number(n)) => *n as $t,
                _ => <$t>::default(),
            })))
        };
    }
    match normalize_type(ty).as_str() {
        "bool" => Some(State::new(signal(matches!(value, Some(Value::Bool(true)))))),
        "String" => Some(State::new(signal(match value {
            Some(Value::Text(s)) => s.clone(),
            _ => String::new(),
        }))),
        "Option<String>" => Some(State::new(signal(match value {
            Some(Value::Text(s)) => Some(s.clone()),
            Some(Value::Some(inner)) => match &**inner {
                Value::Text(s) => Some(s.clone()),
                _ => None,
            },
            _ => None,
        }))),
        "Vec<String>" => Some(State::new(signal(match value {
            Some(Value::List(items)) => items
                .iter()
                .filter_map(|v| match v {
                    Value::Text(s) => Some(s.clone()),
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        }))),
        "f64" => number!(f64),
        "f32" => number!(f32),
        "i32" => number!(i32),
        "i64" => number!(i64),
        "u32" => number!(u32),
        "usize" => number!(usize),
        _ => None,
    }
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
