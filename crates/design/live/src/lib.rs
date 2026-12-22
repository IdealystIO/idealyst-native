//! A design model rendered live in an app (`docs/proposals/plugins.md` §6).
//!
//! An agent or a visual editor edits a design model (`design-model`); an
//! app links this crate and shows the model as a real screen, on any
//! backend, with the components the app links:
//!
//! ```no_run
//! use design_live::{DesignView, Palette};
//! use design_model::{Model, Vocabulary};
//! use runtime_core::{signal, ui, Element};
//! use runtime_vocabulary::ComponentSet;
//!
//! fn screen(first_revision: Model, vocabulary_json: &str) -> Result<Element, String> {
//!     let palette = Palette::new(
//!         ComponentSet::crates(["idea_ui", "idea_ui_layout"]),
//!         Vocabulary::parse(vocabulary_json)?,
//!     );
//!     let model = signal(first_revision);
//!     Ok(ui! { DesignView(model = model.read_only(), palette = palette) })
//! }
//! ```
//!
//! - **Live**: the model's state is real signals; a press runs its closed
//!   actions, including local navigation and canned call results.
//!   Slot handlers and code nodes report their names.
//! - **Tagged**: each component node's first element has its model node id
//!   as its `test_id` (`runtime_vocabulary::robot::with_test_id`), so the
//!   Robot and an editor find it.
//! - **Patched by node id**: a new revision rebuilds only the nodes whose
//!   own component, props or regions changed, and state keeps its value
//!   while the model still declares it with the same type.
//! - **Checked first**: a revision that fails the model's check against the
//!   palette, or is over [`MAX_NODES`] or [`MAX_DEPTH`], shows why in place
//!   of the design and builds nothing. On web a panic in a component ends
//!   the app, so nothing unchecked is built.
//!
//! The same walker renders design-host's SSR previews ([`walk::Walker::still`]).

use std::cell::RefCell;
use std::collections::{BTreeMap, HashSet};
use std::rc::Rc;

use design_model::{has_errors, Model, Node, Value, Vocabulary};
use runtime_core::{component, ui, Element, ReadSignal};
use runtime_vocabulary::ComponentSet;

pub mod sheet;
pub mod theme;
mod state;
pub mod v3;
pub mod walk;

/// The most nodes a revision may have. A model is a screen: Lumicode caps
/// one at 500 nodes; this bound is the renderer's own, so a model can't
/// grow a render without end whatever sent it.
pub const MAX_NODES: usize = design_model::stock::MAX_NODES;
/// The deepest a revision's tree may nest.
pub const MAX_DEPTH: usize = design_model::stock::MAX_DEPTH;

/// The components a live design may use, and their vocabulary.
#[derive(Clone)]
pub struct Palette(Rc<Vocabulary>, bool);

impl Palette {
    /// `vocabulary` (what `idealyst design vocabulary` writes for the
    /// app's component crates) limited to the components `components`
    /// allows, by their registered path (`idea_ui::components::card::Card`).
    /// A model naming another component fails its check.
    pub fn new(components: ComponentSet, mut vocabulary: Vocabulary) -> Palette {
        vocabulary.components.retain(|c| components.contains(&format!("{}::{}", c.module_path, c.name)));
        Palette(Rc::new(vocabulary), false)
    }

    /// Only checked release copies may defer project signatures.
    pub fn stock(vocabulary: Vocabulary) -> Self {
        let mut p = Self::new(ComponentSet::crates(design_model::vocab::KIT_CRATES.iter().copied()), vocabulary);
        p.1 = true;
        p
    }

    /// The vocabulary a model is checked and built against.
    pub fn vocabulary(&self) -> &Vocabulary {
        &self.0
    }
}

impl PartialEq for Palette {
    fn eq(&self, other: &Palette) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

/// Why a revision can't be drawn: the model's check errors, or a limit.
pub fn problems(model: &Model, palette: &Palette) -> Vec<String> {
    let mut out = Vec::new();
    let nodes = model.tree.walk().len();
    if nodes > MAX_NODES {
        out.push(format!("the model has {nodes} nodes; a live design draws at most {MAX_NODES}"));
    }
    let depth = depth(&model.tree);
    if depth > MAX_DEPTH {
        out.push(format!("the model nests {depth} deep; a live design draws at most {MAX_DEPTH}"));
    }
    if !out.is_empty() {
        return out;
    }
    if palette.1 {
        // Never send an unconverted custom node or project sheet to the
        // walker. The upload boundary owns substitution and its notes.
        return match design_model::stock::check(model, palette.vocabulary(), true, &BTreeMap::new()) {
            Ok(checked) if &checked.model == model => Vec::new(),
            Ok(_) => vec!["Pass the renderable copy returned by stock::check".into()],
            Err(message) => vec![message],
        };
    }
    let found = design_model::check(model, palette.vocabulary());
    if has_errors(&found) {
        out.extend(found.iter().filter(|d| d.severity == design_model::Severity::Error).map(|d| match &d.node {
            Some(node) => format!("{node}: {}", d.message),
            None => d.message.clone(),
        }));
    }
    out
}

fn depth(node: &Node) -> usize {
    1 + node.regions.values().chain(&node.children).chain(&node.otherwise).map(depth).max().unwrap_or(0)
}

std::thread_local! {
    static INTERNED: RefCell<HashSet<&'static str>> = RefCell::new(HashSet::new());
}

/// `id` as a `&'static str` for a `test_id`. Each distinct id is kept once
/// for the thread's life: a model's ids are stable and few (a screen), so
/// what is kept grows only with ids never seen before (Nicho's call,
/// 2026-12-14, over widening the Robot's `test_id` to owned strings).
pub(crate) fn intern(id: &str) -> &'static str {
    INTERNED.with(|set| {
        let mut set = set.borrow_mut();
        if let Some(found) = set.get(id) {
            return *found;
        }
        let kept: &'static str = Box::leak(id.to_string().into_boxed_str());
        set.insert(kept);
        kept
    })
}

/// A design model drawn live with the palette's components.
///
/// `model` is the revision to show; set it again as revisions arrive.
/// `state` holds state or derived values at given values (a dialog held
/// open), set again on each revision.
#[component]
pub fn DesignView(
    #[prop(required)] model: ReadSignal<Model>,
    #[prop(required, static)] palette: Palette,
    #[prop(static)] state: BTreeMap<String, Value>,
) -> Element {
    let first = model.with_untracked(Model::clone);
    let walker = walk::Walker::live(Rc::new(first.clone()), Rc::new(palette.vocabulary().clone()), &state);
    LAST_WALKER.with(|w| *w.borrow_mut() = Rc::downgrade(&walker));
    let blocked = runtime_core::signal(problems(&first, &palette));
    let revise = walker.clone();
    let forced = state.clone();
    let check_palette = palette.clone();
    runtime_core::effect(move || {
        let next = model.get();
        let found = problems(&next, &check_palette);
        // Putting the revision in place writes the walker's own signals
        // (its revision, forced state): untracked, or this effect would
        // re-run on its own writes.
        runtime_core::untrack(|| {
            if found.is_empty() {
                revise.revise(Rc::new(next), &forced);
            }
            blocked.set(found);
        });
    });
    let lines = runtime_core::memo(move || blocked.get().join("\n"));
    ui! {
        if blocked.get().is_empty() {
            LiveDesign(model = model, walker = walker.clone())
        } else {
            view(test_id = "design-live-problems") {
                text { "{lines}" }
            }
        }
    }
}

/// The design itself, keyed on the root's id, so a revision that replaces
/// the root node draws the new one.
#[component]
fn LiveDesign(#[prop(required)] model: ReadSignal<Model>, #[prop(required, static)] walker: Rc<walk::Walker>) -> Element {
    runtime_scene::dyn_keyed(move || model.get().tree.id, move |root: &String| walker.live_node(root))
}

std::thread_local! {
    static LAST_WALKER: RefCell<std::rc::Weak<walk::Walker>> = RefCell::new(std::rc::Weak::new());
}

/// The walker of the [`DesignView`] built last on this thread, while it is
/// mounted: what tests count rebuilds with ([`walk::Walker::builds`]).
#[doc(hidden)]
pub fn __last_walker() -> Option<Rc<walk::Walker>> {
    LAST_WALKER.with(|w| w.borrow().upgrade())
}
