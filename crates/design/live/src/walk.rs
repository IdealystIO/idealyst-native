//! The walker: a design model's nodes as elements, each component built
//! through its preview (`Preview::render_filled`) with literal props as
//! control values, regions and children as subtrees, and `read` / `bind`
//! props bound to the model's state as real signals. One walker for both
//! uses, so a preview and a live design can't disagree:
//!
//! - **Still** (design-host's SSR previews): built once. Handlers attach
//!   no-ops, a forced state holds its value, and what the preview can't
//!   show goes to the notes.
//! - **Live** ([`crate::DesignView`]): each node is a guarded region keyed
//!   by its own content, so a new revision rebuilds only the nodes whose
//!   own component, props or regions changed; children are a keyed list,
//!   so adding or removing one keeps its siblings. `if` and `for` follow
//!   their state. A press runs the model's closed actions, and each
//!   component node carries its model id as its `test_id`.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

use design_model::lower::to_control_value;
use design_model::vocab::normalize_type;
use design_model::{Action, Model, Node, NodeKind, Value, Vocabulary};
use runtime_core::previews::{ControlValue, Fill, HandlerResolver, State};
use runtime_core::{fragment, signal, ui, Element};
use runtime_world::Owned;

use crate::state;

/// One piece of the model's state, the signal it lives in, and (live)
/// what owns that signal, dropped when the state leaves the model. A still
/// walker's signals belong to the render that builds them, as any
/// component's do: the walker may be gone before that render reads them.
struct Held {
    ty: String,
    state: State,
    _owned: Option<Owned>,
}

/// Builds a model's elements.
pub struct Walker {
    model: RefCell<Rc<Model>>,
    vocab: Rc<Vocabulary>,
    states: RefCell<HashMap<String, Held>>,
    notes: Rc<RefCell<Vec<String>>>,
    live: Option<Live>,
}

/// What a live walker adds.
struct Live {
    /// Bumped once a new revision is in place: every node's guard re-reads
    /// its own content then.
    revision: runtime_core::Signal<u64>,
    // Completion belongs to the design, even if busy replaces the button.
    pending: runtime_core::Signal<Vec<Action>>,
    /// Component builds per node id, for tests ([`Walker::builds`]).
    builds: RefCell<HashMap<String, usize>>,
}

impl Walker {
    /// A walker that builds `model` once, as design-host's previews do:
    /// `forced` state and derived values hold the given values, handlers
    /// do nothing, and notes collect what the preview can't show.
    pub fn still(model: Rc<Model>, vocab: Rc<Vocabulary>, forced: &BTreeMap<String, Value>, notes: Rc<RefCell<Vec<String>>>) -> Rc<Walker> {
        let w = Rc::new(Walker { model: RefCell::new(model), vocab, states: RefCell::new(HashMap::new()), notes, live: None });
        w.sync_state(forced);
        w
    }

    /// A walker for a live design: call [`revise`](Self::revise) with each
    /// revision and mount [`live_root`](Self::live_root) once.
    pub(crate) fn live(model: Rc<Model>, vocab: Rc<Vocabulary>, forced: &BTreeMap<String, Value>) -> Rc<Walker> {
        let w = Rc::new(Walker {
            model: RefCell::new(model),
            vocab,
            states: RefCell::new(HashMap::new()),
            notes: Rc::new(RefCell::new(Vec::new())),
            live: Some(Live { revision: signal(0u64), pending: signal(Vec::new()), builds: RefCell::new(HashMap::new()) }),
        });
        w.sync_state(forced);
        let weak = Rc::downgrade(&w);
        let pending = w.live.as_ref().unwrap().pending;
        runtime_core::effect(move || {
            let calls = pending.get();
            if calls.is_empty() {
                return;
            }
            pending.set(Vec::new());
            if let Some(walker) = weak.upgrade() {
                for call in calls {
                    walker.complete(call);
                }
            }
        });
        w
    }

    /// The model this walker builds.
    pub fn model(&self) -> Rc<Model> {
        self.model.borrow().clone()
    }

    /// Put `model` in place (a live walker's new revision): state the model
    /// still declares with the same type keeps its value, new state starts
    /// at its `init`, `forced` values are set, and every node re-checks its
    /// own content.
    pub(crate) fn revise(&self, model: Rc<Model>, forced: &BTreeMap<String, Value>) {
        *self.model.borrow_mut() = model;
        self.sync_state(forced);
        if let Some(live) = &self.live {
            live.revision.update(|r| r + 1);
        }
    }

    /// How many times node `id`'s component has been built (live walkers).
    pub fn builds(&self, id: &str) -> usize {
        self.live.as_ref().and_then(|l| l.builds.borrow().get(id).copied()).unwrap_or(0)
    }

    fn sync_state(&self, forced: &BTreeMap<String, Value>) {
        let model = self.model();
        let mut states = self.states.borrow_mut();
        let mut keep = Vec::new();
        for s in &model.state {
            keep.push(s.id.clone());
            let same = states.get(&s.id).is_some_and(|h| normalize_type(&h.ty) == normalize_type(&s.ty));
            if !same {
                let value = forced.get(&s.id).unwrap_or(&s.init);
                match self.hold(&s.ty, Some(value)) {
                    Some(held) => {
                        states.insert(s.id.clone(), held);
                    }
                    None => {
                        states.remove(&s.id);
                        self.note(format!("state `{}` ({}) has no preview value", s.id, s.ty));
                    }
                }
            } else if let Some(v) = forced.get(&s.id) {
                state::write(&s.ty, &states[&s.id].state, v);
            }
        }
        for d in &model.derived {
            keep.push(d.id.clone());
            if !forced.contains_key(&d.id) {
                self.note(format!(
                    "derived `{}` comes from slot `{}`, which only runs in the app; previewed as its type's default",
                    d.id, d.slot
                ));
            }
            if !states.get(&d.id).is_some_and(|h| normalize_type(&h.ty) == normalize_type(&d.ty)) {
                match self.hold(&d.ty, forced.get(&d.id)) {
                    Some(held) => {
                        states.insert(d.id.clone(), held);
                    }
                    None => self.note(format!("derived `{}` ({}) has no preview value", d.id, d.ty)),
                }
            } else if let Some(v) = forced.get(&d.id) {
                state::write(&d.ty, &states[&d.id].state, v);
            }
        }
        states.retain(|id, _| keep.contains(id));
    }

    fn note(&self, s: String) {
        let mut notes = self.notes.borrow_mut();
        if !notes.contains(&s) {
            notes.push(s);
        }
    }

    fn state(&self, id: &str, items: &HashMap<String, (String, State)>) -> Option<(String, State)> {
        items.get(id).cloned().or_else(|| self.states.borrow().get(id).map(|h| (h.ty.clone(), h.state.clone())))
    }

    /// `node` as elements. A live walker builds the node by id
    /// ([`live_node`](Self::live_node)) so it can be patched; `items` are
    /// the `for` entries in scope.
    pub fn node(self: &Rc<Self>, node: &Node, items: &HashMap<String, (String, State)>) -> Element {
        match node.kind() {
            Some(NodeKind::Primitive(tag)) => self.primitive(node,tag,items),
            Some(NodeKind::Component(path)) => self.component(node, path, items),
            Some(NodeKind::If) => {
                let shown = match &node.cond {
                    Some(Value::Read(r)) => self.state(r, items).is_some_and(|(ty, s)| state::truthy(&ty, &s)),
                    _ => false,
                };
                let branch = if shown { &node.children } else { &node.otherwise };
                fragment(branch.iter().map(|c| self.child(c, items)).collect())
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
                    None => match self.model().resource(each).map(|r| &r.preview) {
                        Some(design_model::model::ResourcePreview::Rows(rows)) => rows.clone(),
                        _ => Vec::new(),
                    },
                };
                let mut out = Vec::new();
                for entry in entries {
                    let mut scope = items.clone();
                    scope.insert(item.clone(), ("String".to_string(), State::new(signal(entry))));
                    // A `for` entry's nodes are copies of one template: they
                    // build in place, not by id.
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

    /// A child of a node: by id in a live walker outside a `for`, in place
    /// otherwise.
    fn child(self: &Rc<Self>, node: &Node, items: &HashMap<String, (String, State)>) -> Element {
        if self.live.is_some() && items.is_empty() {
            self.live_node(&node.id)
        } else {
            self.node(node, items)
        }
    }

    fn primitive(self: &Rc<Self>, node: &Node, tag: &str, items: &HashMap<String, (String, State)>) -> Element {
        let style = match node.props.get("style") {
            Some(Value::Sheet(path)) => {
                #[cfg(feature = "previews")]
                {
                    let sheet = self
                        .vocab
                        .sheets
                        .get(path)
                        .unwrap_or_else(|| panic!("node `{}`: unknown sheet {path}", node.id));
                    let factory = runtime_core::previews::__inventory::iter::<runtime_core::previews::PreviewSheet>
                        .into_iter()
                        .find(|f| f.module_path == sheet.module_path && f.name == sheet.name)
                        .unwrap_or_else(|| panic!("node `{}`: missing preview factory for {path}", node.id));
                    (factory.build)()
                }
                #[cfg(not(feature = "previews"))]
                {
                    self.note(format!("sheet {path} needs a native previews build"));
                    runtime_core::StyleProp::Static(Rc::default())
                }
            }
            _ => runtime_core::StyleProp::Static(Rc::default()),
        };
        let text = |key: &str| match node.props.get(key) {
            Some(Value::Text(s)) => s.clone(),
            _ => panic!("node `{}`: expected text for {key}", node.id),
        };
        match tag {
            "view" => ui! { view(style = style) { for child in node.children.iter() { { self.child(child, items) } } } },
            "scroll_view" => ui! { scroll_view(style = style) { for child in node.children.iter() { { self.child(child, items) } } } },
            "text" => ui! { text(style = style, content = text("content")) },
            "image" => ui! { image(style = style, src = text("src"), alt = text("alt")) },
            "icon" => {
                use runtime_core::previews::PropControl;
                let Some(Value::Icon(id)) = node.props.get("data") else {
                    panic!("node `{}`: expected icon", node.id)
                };
                let data = runtime_core::IconData::from_value(&ControlValue::Choice(id.clone()));
                #[cfg(feature = "previews")]
                let data = data.or_else(|| {
                    let name = id.strip_prefix("icons-lucide::")?;
                    icons_lucide::ALL.iter().find(|i| i.name == name).map(|i| i.data)
                });
                let data = data.unwrap_or_else(|| panic!("node `{}`: no preview icon {id}", node.id));
                ui! { icon(style = style, data = data) }
            }
            _ => unreachable!("known primitive"),
        }
    }

    fn component(self: &Rc<Self>, node: &Node, path: &str, items: &HashMap<String, (String, State)>) -> Element {
        // Phase and Blank have no literal controls. Build the kit component
        // directly, without installing a fetcher in either preview mode.
        if let Some(r) = node.resource.as_deref().and_then(|id| self.model().resource(id).cloned()) {
            use design_model::model::ResourcePreview;
            use idea_ui_layout::{Blank, ListLoading, ListPhase, ListStates, OptionalSlot};
            let (phase, empty) = match r.preview {
                ResourcePreview::Loading => (ListPhase::Loading, true),
                ResourcePreview::Failed(reason) => (ListPhase::Failed(reason), true),
                ResourcePreview::Rows(rows) => (ListPhase::Ready, rows.is_empty()),
            };
            let narrowed = self
                .state(&r.query, items)
                .and_then(|(_, s)| s.reader::<String>().map(|read| !read().is_empty()))
                .unwrap_or_default();
            let slot = |n: &Node| {
                let this = self.clone();
                let items = items.clone();
                let n = n.clone();
                move || this.child(&n, &items)
            };
            // The theme probe renders an isolated node with its regions stripped.
            let rows = node.regions.get("rows").map(slot);
            let rows = move || rows.as_ref().map_or_else(|| fragment(Vec::new()), |build| build());
            let loading = node.regions.get("loading").map(|n| OptionalSlot::from(slot(n))).unwrap_or_default();
            // The check admits `loading_mode` as the one prop; its choice
            // keys are the variant names.
            let loading_mode = match node.props.get("loading_mode") {
                Some(design_model::value::Value::Choice(k)) if k == "Spinner" => ListLoading::Spinner,
                _ => ListLoading::Placeholder,
            };
            return ui! {
                ListStates(phase=phase,is_empty=empty,narrowed=narrowed,blank=Blank::new(r.blank),
                    failed_title=r.failed_title,retry_label=r.retry_label,no_match=r.no_match,
                    on_retry=Some(runtime_core::handle(||{})),rows=rows,loading=loading,loading_mode=loading_mode)
            };
        }
        let spec = self.vocab.component(path).unwrap_or_else(|| panic!("node `{}`: no component `{path}`", node.id));
        let preview = runtime_core::previews::preview_fn(&spec.module_path, &spec.name)
            .unwrap_or_else(|| panic!("node `{}`: `{path}` has no preview in this build", node.id))();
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
        // A `bind` on a controlled prop also writes its state through the
        // component's `on_change`, as generated code does: a `Switch` reads
        // `value` and reports each flip there. A model handler on that
        // `on_change` as well isn't run on the edit (a fill is one value);
        // the note says so.
        for (name, value) in &node.props {
            let Value::Bind(r) = value else { continue };
            let Some(through) = spec.edits_through(name) else { continue };
            let Some(i) = index(&through.name) else { continue };
            if let Some(also) = node.props.get(&through.name) {
                self.note(format!("`{}.{}` writes `{r}`; its own `{}` ({:?}) doesn't run in a preview", node.id, through.name, through.name, also));
                continue;
            }
            if let Some((_, state)) = self.state(r, items) {
                fills.push((i, Fill::Bound(state)));
            }
        }
        for (name, child) in &node.regions {
            let Some(i) = index(name) else { panic!("node `{}`: {} has no region `{name}`", node.id, spec.name) };
            let this = self.clone();
            let child = child.clone();
            let scope = items.clone();
            fills.push((i, Fill::Region(Rc::new(move || this.child(&child, &scope)))));
        }
        // Even an empty children slot needs a fill. Otherwise the docs
        // preview inserts its sample ("Child content" in Page overlays).
        if let Some(i) = preview.fields.iter().position(|f| f.children) {
            let this = self.clone();
            let scope = items.clone();
            let id = node.id.clone();
            let children = node.children.clone();
            fills.push((
                i,
                Fill::Region(Rc::new(move || {
                    if this.live.is_some() && scope.is_empty() {
                        this.live_children(&id)
                    } else {
                        fragment(children.iter().map(|c| this.node(c, &scope)).collect())
                    }
                })),
            ));
        } else if !node.children.is_empty() {
            panic!("node `{}`: {} takes no children", node.id, spec.name);
        }
        if !node.restyle.is_empty() {
            self.note(format!("`{}`'s restyle shows in generated code; the preview draws the theme's look", node.id));
        }
        match &self.live {
            None => preview.render_filled(&values, &fills),
            Some(live) => {
                *live.builds.borrow_mut().entry(node.id.clone()).or_default() += 1;
                runtime_core::previews::with_handlers(self.resolver(), || preview.render_filled(&values, &fills))
            }
        }
    }

    /// Answers a handler id with the model's actions for it, read when the
    /// press comes (the revision then in place). A slot handler runs
    /// app code, which a design has none of: it does nothing.
    fn resolver(self: &Rc<Self>) -> HandlerResolver {
        let this = Rc::downgrade(self);
        Rc::new(move |id: &str| {
            let this = this.clone();
            let id = id.to_string();
            let go = runtime_world::inject::<Rc<dyn Fn(&str)>>();
            Some(Rc::new(move || {
                let Some(walker) = this.upgrade() else { return };
                let model = walker.model();
                let Some(handler) = model.handler(&id) else { return };
                if let Some(slot) = &handler.slot {
                    idea_ui::push_toast(format!("Handler slot: {slot}"), idea_ui::tone::Neutral);
                }
                for action in &handler.actions {
                    walker.run(action, go.as_deref());
                }
            }) as Rc<dyn Fn()>)
        })
    }

    fn run(&self, action: &Action, go: Option<&dyn Fn(&str)>) {
        match action {
            Action::Set { set, to } => {
                if let Some(h) = self.states.borrow().get(set) {
                    state::write(&h.ty, &h.state, to);
                }
            }
            Action::Toggle { toggle } => {
                if let Some(h) = self.states.borrow().get(toggle) {
                    state::toggle(&h.state);
                }
            }
            Action::Call { preview: None, call, .. } => {
                idea_ui::push_toast(format!("No sample for {call}"), idea_ui::tone::Neutral);
            }
            Action::Call { busy, error, .. } => {
                let Some(live) = &self.live else { return };
                let states = self.states.borrow();
                let Some(flag) = states.get(busy).and_then(|s| s.state.signal::<bool>()) else { return };
                if flag.get() {
                    return;
                }
                flag.set(true);
                if let Some(s) = states.get(error) {
                    state::write(&s.ty, &s.state, &Value::Text(String::new()));
                }
                live.pending.update(|calls| {
                    let mut next = calls.clone();
                    if !calls.iter().any(|c| matches!(c,Action::Call{busy:b,..} if b==busy)) {
                        next.push(action.clone());
                    }
                    next
                });
            }
            Action::Navigate { navigate } => {
                if let Some(go) = go {
                    go(navigate);
                } else {
                    idea_ui::push_toast("No navigator for this screen", idea_ui::tone::Neutral);
                }
            }
            Action::Toast { toast } => {
                idea_ui::push_toast(toast.clone(), idea_ui::tone::Neutral);
            }
        }
    }

    fn complete(&self, call: Action) {
        use design_model::{model::ResourcePreview, stock::Sample};
        let Action::Call { busy, error, preview: Some(sample), refresh, .. } = call else { return };
        let states = self.states.borrow();
        if let Some(s) = states.get(&busy) {
            state::write(&s.ty, &s.state, &Value::Bool(false));
        }
        match sample {
            Sample::Failure { error: message } => {
                if let Some(s) = states.get(&error) {
                    state::write(&s.ty, &s.state, &Value::Text(message));
                }
            }
            Sample::Success { rows: Some(rows), .. } => {
                let mut model = self.model.borrow_mut();
                if let Some(r) = Rc::make_mut(&mut model).resources.iter_mut().find(|r| Some(&r.id) == refresh.as_ref()) {
                    r.preview = ResourcePreview::Rows(rows);
                    self.live.as_ref().unwrap().revision.update(|n| n + 1);
                }
            }
            _ => {}
        }
    }

    /// Node `id` of the model in place, rebuilt only when its own content
    /// changes, tagged with its id.
    pub(crate) fn live_node(self: &Rc<Self>, id: &str) -> Element {
        let live = self.live.as_ref().expect("a live walker");
        let revision = live.revision;
        let key_this = self.clone();
        let build_this = self.clone();
        let key_id = id.to_string();
        let build_id = id.to_string();
        let region = runtime_scene::dyn_keyed(
            move || {
                revision.get();
                key_this.own_key(&key_id)
            },
            move |key: &Option<String>| {
                if key.is_none() {
                    return fragment(Vec::new());
                }
                let model = build_this.model();
                let Some(node) = model.tree.find(&build_id).cloned() else { return fragment(Vec::new()) };
                build_this.node(&node, &HashMap::new())
            },
        );
        runtime_vocabulary::robot::with_test_id(region, crate::intern(id))
    }

    /// Node `id`'s children, rebuilt only when which children it has
    /// changes; each child patches itself otherwise. Guarded by the id list
    /// rather than a keyed list: a host without splicing (the GPU backend,
    /// SSR) rebuilds a keyed list whole whenever its items re-run, which
    /// would rebuild every child on every revision.
    fn live_children(self: &Rc<Self>, id: &str) -> Element {
        let live = self.live.as_ref().expect("a live walker");
        let revision = live.revision;
        let key_this = self.clone();
        let build_this = self.clone();
        let id = id.to_string();
        runtime_scene::dyn_keyed(
            move || {
                revision.get();
                let model = key_this.model();
                model.tree.find(&id).map(|n| n.children.iter().map(|c| c.id.clone()).collect::<Vec<_>>()).unwrap_or_default()
            },
            move |kids: &Vec<String>| fragment(kids.iter().map(|kid| build_this.live_node(kid)).collect()),
        )
    }

    /// What node `id` rebuilds on: its own content, its regions by id and,
    /// for `if`, whether it is shown (read tracked, so it follows its
    /// state). Children are left out (they are a keyed list of their own)
    /// except under `if` and `for`, whose children are built with them.
    /// `None` when the node is gone.
    fn own_key(&self, id: &str) -> Option<String> {
        let model = self.model();
        let node = model.tree.find(id)?;
        if let Some(r) = node.resource.as_deref().or(node.each.as_deref()).and_then(|id| model.resource(id)) {
            let query = self.state(&r.query, &HashMap::new()).and_then(|(_, s)| s.reader::<String>().map(|read| read()));
            return Some(format!("{r:?}{node:?}{query:?}"));
        }
        let mut own = node.clone();
        match node.kind() {
            Some(NodeKind::If) => {
                let shown = match &node.cond {
                    Some(Value::Read(r)) => {
                        self.state(r, &HashMap::new()).is_some_and(|(ty, s)| state::truthy(&ty, &s))
                    }
                    _ => false,
                };
                return Some(format!("{shown}{}", serde_json::to_string(&own).unwrap_or_default()));
            }
            Some(NodeKind::For) => {
                // Its entries are read tracked by the build itself; key on
                // the list too so a changed list rebuilds the copies.
                let each = node.each.as_deref().unwrap_or_default();
                let entries = self
                    .state(each, &HashMap::new())
                    .and_then(|(_, s)| s.reader::<Vec<String>>().map(|r| r()))
                    .unwrap_or_default();
                return Some(format!("{entries:?}{}", serde_json::to_string(&own).unwrap_or_default()));
            }
            _ => {}
        }
        // Regions by id: a region whose root is replaced rebuilds this
        // node; one edited inside patches itself. The keyed list handles
        // all changes to children, including the first insert.
        let regions: BTreeMap<String, String> = own.regions.iter().map(|(k, v)| (k.clone(), v.id.clone())).collect();
        own.regions = Default::default();
        own.children = Vec::new();
        own.otherwise = Vec::new();
        Some(format!("{regions:?}{}", serde_json::to_string(&own).unwrap_or_default()))
    }
}

impl Walker {
    fn hold(&self, ty: &str, value: Option<&Value>) -> Option<Held> {
        if self.live.is_none() {
            return Some(Held { ty: ty.to_string(), state: state::make(ty, value)?, _owned: None });
        }
        let (state, owned) = runtime_world::collect_owned(|| state::make(ty, value));
        Some(Held { ty: ty.to_string(), state: state?, _owned: Some(owned) })
    }
}

/// A model control value as the preview layer's (the two share one serde
/// shape, pinned by design-host's tests).
pub fn runtime_value(v: &design_model::ControlValue) -> ControlValue {
    serde_json::from_value(serde_json::to_value(v).expect("serializes")).expect("the preview layer reads a model control value")
}
