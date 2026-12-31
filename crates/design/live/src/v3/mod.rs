//! The format-3 interpreter (docs/specs/3868-design-primitives.md §8):
//! declarative definitions drawn as real elements, with no generated Rust.
//!
//! - **Primitives** ([`prims`]): one builder per allowed manifest
//!   primitive, calling the same glue builders `ui!` emits. A test pins the
//!   builder table to the manifest.
//! - **Declarative components**: instanced by building the definition's
//!   body in a new scope. A prop the caller bound to an expression gets
//!   one memo (a signal that wakes nobody on an equal value); a literal or
//!   a default takes the constant path with no signal. Slots and
//!   `children` are fills built in the caller's scope, lazily, when the
//!   slot's branch mounts.
//! - **Native components** (D-16): a catalogued Rust component placed with
//!   `"native": true` builds through its compiled preview
//!   (`Preview::render_filled`), as format 2's walker does; a host that
//!   doesn't link it draws the native node box ([`NativeBox`]) with its
//!   path. [`native_nodes`] lists what a host links.
//! - **Expressions** ([`expr`]): parsed once per definition revision,
//!   compiled per instance into closures over the scope's signals. A text
//!   template rewrites its text, an `if` swaps its branch through `when`,
//!   a `match` through `switch`, a `for` diffs its rows by key.
//! - **Sheets**: built once per definition revision by WP-C's
//!   [`crate::sheet`] with the starting mode's values as token fallbacks;
//!   axes bound to expressions re-resolve the sheet only when their arm
//!   changes. A sheet whose tokens are tone templates
//!   (`intent-{tone}-solid-bg`, §4.3) is built per tone value.
//! - **Actions**: `emit` calls the caller's handler (the harness's at the
//!   root), `navigate` the injected navigator, registered actions the
//!   host's registry; a slot function is a no-op with a note.
//!
//! Two modes, as format 2 has them. **Still** ([`Interpreter::still`])
//! builds once, for SSR previews and static publish ([`pages`]). **Live**
//! ([`DefinitionView`]) patches by node id: each node of the drawn
//! definition is a region keyed by its own content (its children by id),
//! so a new revision rebuilds only the nodes whose content changed, and a
//! component node also rebuilds when the definition it instances changes,
//! directly or through a component it uses.
//!
//! Check first: a revision whose definitions fail `design_model::v3::check`
//! builds nothing and shows why, so the builders may treat the model as
//! well formed.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;

use design_manifest::Manifest;
use design_model::v3::{self, Definition, NodeKind, PropType, ResolvedTheme, Sheet};
use runtime_core::{component, ui, Element, ReadSignal};

use crate::sheet::Fallbacks;

mod build;
pub mod expr;
mod native;
pub mod pages;
pub mod prims;
mod scope;
mod style;
pub mod value;

pub use native::{native_nodes, rename_crates, BoxReason, NativeBox};
pub use pages::Pages;
pub use value::V;

use expr::Handler;

/// Everything a drawing needs: the definitions, which one to draw, the
/// theme their tokens come from and the app's routes.
#[derive(Clone, Debug, PartialEq)]
pub struct Revision {
    /// Every definition by its component path (`app::Badge`); screens by
    /// any path their app names.
    pub definitions: BTreeMap<String, Definition>,
    /// The path of the definition to draw.
    pub root: String,
    /// The resolved theme: what the check reads token kinds and tone
    /// groups from, and whose starting mode gives every token its
    /// fallback (WP-C). `None` draws with no tokens.
    pub theme: Option<ResolvedTheme>,
    /// App route id → path, for `navigate` checks and route links.
    pub routes: BTreeMap<String, String>,
    /// The Rust components the definitions place, with their prop names, as
    /// far as the project's source says. A host that doesn't link one draws
    /// the native node box instead of refusing the revision.
    pub natives: BTreeMap<String, Vec<String>>,
}

impl Revision {
    /// One definition, drawn alone, with `theme`.
    pub fn single(path: &str, def: Definition, theme: Option<ResolvedTheme>) -> Revision {
        Revision {
            definitions: BTreeMap::from([(path.to_string(), def)]),
            root: path.to_string(),
            theme,
            routes: BTreeMap::new(),
            natives: BTreeMap::new(),
        }
    }

    /// The values a token falls back to: the theme's starting mode (the
    /// light mode when it follows the system), as the sheets' fallbacks.
    pub fn fallbacks(&self) -> Fallbacks {
        let Some(t) = &self.theme else { return Fallbacks::new() };
        let mode = match &t.default_mode {
            v3::DefaultMode::Mode(name) => t.mode(name),
            v3::DefaultMode::System => t.modes.iter().find(|m| m.scheme.as_deref() == Some("light")),
        };
        mode.or(t.modes.first()).map(|m| m.values.clone()).unwrap_or_default()
    }
}

/// A host's registered action (§5.7, §5.9): its argument types, for the
/// check, and what it does.
#[derive(Clone)]
pub struct RegisteredAction {
    pub args: Vec<PropType>,
    pub run: Rc<dyn Fn(&[V])>,
}

/// What a host adds to a drawing beyond the revision.
#[derive(Clone, Default)]
pub struct Host {
    /// Registered actions by name (`toast.show`).
    pub actions: BTreeMap<String, RegisteredAction>,
    /// Where the root instance's `emit`s go: the studio's harness, which
    /// holds the value an `updates` event reports (D-15).
    pub on_emit: Option<Rc<dyn Fn(&str, &[V])>>,
    /// Which of the root definition's optional events have a listener, by
    /// event name. `true` binds it: the root's `is_set` reads true. `false`
    /// leaves it unset and nobody hears it. An event not named is unset
    /// (`is_set` false) while its `emit` still reaches `on_emit`. A required
    /// event is always bound. A change rebuilds the root (live drawings).
    pub events: Option<ReadSignal<BTreeMap<String, bool>>>,
    /// Each run of a call the drawing can't make (a `call` of a Rust
    /// function, an action this host doesn't register), by name with its
    /// arguments. The same call is also noted once.
    pub on_call: Option<Rc<dyn Fn(&str, &[V])>>,
    /// Replaces the sentence under the path in the native node box, so an
    /// app can word it (and translate it) itself. `None` keeps the default.
    pub native_box: Option<Rc<dyn Fn(&NativeBox) -> String>>,
    /// Native paths, as placements spell them, to draw as the box although
    /// this host links them, each with the error it stopped with.
    pub boxed: BTreeMap<String, String>,
    /// Told a native node's path just before its component is built and again
    /// before what it returned is mounted, and what was around it (`None`
    /// outside every native node) after each. When a drawing panics, the last
    /// path told is the component that did it: a host that can't unwind (wasm)
    /// puts it in [`boxed`] and draws again. Later work (an event handler, an
    /// effect running again) tells nothing.
    ///
    /// [`boxed`]: Self::boxed
    pub on_native: Option<Rc<dyn Fn(Option<&str>)>>,
}

impl PartialEq for Host {
    fn eq(&self, other: &Host) -> bool {
        fn same(a: &Option<Rc<dyn Fn(&str, &[V])>>, b: &Option<Rc<dyn Fn(&str, &[V])>>) -> bool {
            match (a, b) {
                (Some(a), Some(b)) => Rc::ptr_eq(a, b),
                (None, None) => true,
                _ => false,
            }
        }
        self.actions.keys().eq(other.actions.keys())
            && same(&self.on_emit, &other.on_emit)
            && same(&self.on_call, &other.on_call)
            && self.events.is_some() == other.events.is_some()
            && self.boxed == other.boxed
            && match (&self.on_native, &other.on_native) {
                (Some(a), Some(b)) => Rc::ptr_eq(a, b),
                (None, None) => true,
                _ => false,
            }
            && match (&self.native_box, &other.native_box) {
                (Some(a), Some(b)) => Rc::ptr_eq(a, b),
                (None, None) => true,
                _ => false,
            }
    }
}

/// Check errors that say what this host links, not what is wrong with a
/// definition. A call to code the host lacks does nothing and is noted, and
/// so is a native component's event whose values this host doesn't pass. A
/// `test_id` written in Rust gives way to the node's.
const HOST_LACKS: &[&str] = &["unknown-action", "unknown-function", "native-payload", "generated-prop"];

/// Why `rev` can't be drawn: each definition's check errors, named by
/// path, or a missing root. Empty when it can.
pub fn problems(rev: &Revision, m: &Manifest, host: &Host) -> Vec<String> {
    let Some(_) = rev.definitions.get(&rev.root) else {
        return vec![format!("no definition `{}` to draw", rev.root)];
    };
    let scope = CheckScope { rev, host };
    let mut out = Vec::new();
    for (path, def) in &rev.definitions {
        for d in v3::check(def, m, &scope) {
            if d.severity == design_model::Severity::Error && !HOST_LACKS.contains(&d.code.as_str()) {
                let at = [d.node.as_deref(), d.at.as_deref()].into_iter().flatten().collect::<Vec<_>>().join(".");
                out.push(if at.is_empty() { format!("{path}: {}", d.message) } else { format!("{path} {at}: {}", d.message) });
            }
        }
    }
    out
}

/// What the check knows about the project, from a revision and its host.
struct CheckScope<'a> {
    rev: &'a Revision,
    host: &'a Host,
}

impl v3::Scope for CheckScope<'_> {
    fn token_kind(&self, name: &str) -> Option<String> {
        self.rev.theme.as_ref().and_then(|t| t.kinds.get(name).cloned())
    }

    fn tone_group(&self, group: &str) -> Option<v3::ToneGroup> {
        self.rev.theme.as_ref().and_then(|t| t.groups.get(group).cloned())
    }

    fn definition(&self, path: &str) -> Option<&Definition> {
        self.rev.definitions.get(path)
    }

    fn native(&self, path: &str) -> Option<Vec<String>> {
        let linked = native::find(path).ok().flatten();
        let known = self.rev.natives.get(path);
        if linked.is_none() && known.is_none() {
            return None;
        }
        let fields = linked.into_iter().flat_map(|p| p().fields).map(|f| f.name.to_string());
        Some(fields.chain(known.into_iter().flatten().cloned()).collect())
    }

    fn ambiguous(&self, path: &str) -> Vec<String> {
        native::find(path).err().unwrap_or_default()
    }

    fn exported_sheet(&self, path: &str) -> Option<&Sheet> {
        exported_sheet(self.rev, path)
    }

    fn action(&self, name: &str) -> Option<Vec<PropType>> {
        self.host.actions.get(name).map(|a| a.args.clone())
    }

    fn route(&self, id: &str) -> Option<bool> {
        (!self.rev.routes.is_empty()).then(|| self.rev.routes.contains_key(id))
    }
}

/// Another definition's sheet, named `path.slot` (§5.4).
fn exported_sheet<'a>(rev: &'a Revision, name: &str) -> Option<&'a Sheet> {
    let (path, slot) = name.rsplit_once('.')?;
    rev.definitions.get(path)?.sheets.get(slot)
}

pub(crate) fn note(notes: &Rc<RefCell<Vec<String>>>, s: String) {
    let mut notes = notes.borrow_mut();
    if !notes.contains(&s) {
        notes.push(s);
    }
}

/// One definition of a revision, with what is computed from it once per
/// revision: parsed prop values, built sheets, its anchor targets.
pub(crate) struct Def {
    pub def: Definition,
    /// Sheets by slot, built with the revision's fallbacks; built
    /// variants (a restyle, a tone) are cached alongside, by content.
    pub sheets: RefCell<HashMap<String, Rc<runtime_shared::StyleSheet>>>,
    /// Parsed prop values by (node id, prop).
    pub parsed: RefCell<HashMap<String, HashMap<String, Rc<build::Parsed>>>>,
    /// Each sheet a node styles with, by its name in the binding, with
    /// the prop names its tone templates read: worked out once per
    /// revision, where every instance would otherwise walk the sheet.
    pub plans: RefCell<HashMap<String, Rc<style::Plan>>>,
    /// Node ids an `anchored_overlay` of this definition opens against.
    pub anchors: HashSet<String>,
}

/// A revision as the interpreter uses it.
pub(crate) struct Compiled {
    pub rev: Revision,
    pub defs: HashMap<String, Rc<Def>>,
    pub fallbacks: Fallbacks,
    /// The fallbacks as text: a node's styles change with them.
    pub fallbacks_key: String,
    /// Each definition's content hash with the hashes of the components
    /// it uses: what a component node rebuilds on (live).
    pub deep: RefCell<HashMap<String, u64>>,
}

impl Compiled {
    fn new(rev: Revision) -> Compiled {
        let fallbacks = rev.fallbacks();
        let defs = rev
            .definitions
            .iter()
            .map(|(path, def)| {
                let anchors = def
                    .nodes()
                    .iter()
                    .filter(|n| matches!(n.kind(), Some(NodeKind::Primitive("anchored_overlay"))))
                    .filter_map(|n| match n.props.get("target").and_then(|t| t.get("text")) {
                        Some(serde_json::Value::String(id)) => Some(id.clone()),
                        _ => None,
                    })
                    .collect();
                let d = Def { def: def.clone(), sheets: RefCell::default(), parsed: RefCell::default(), plans: RefCell::default(), anchors };
                (path.clone(), Rc::new(d))
            })
            .collect();
        let fallbacks_key = serde_json::to_string(&fallbacks).expect("values serialize");
        Compiled { rev, defs, fallbacks, fallbacks_key, deep: RefCell::default() }
    }

    /// `path`'s definition content and every component it instances,
    /// hashed: equal means no instance of it would draw differently.
    pub fn deep_hash(&self, path: &str) -> u64 {
        use std::hash::{Hash, Hasher};
        if let Some(h) = self.deep.borrow().get(path) {
            return *h;
        }
        let mut h = std::collections::hash_map::DefaultHasher::new();
        if let Some(def) = self.rev.definitions.get(path) {
            serde_json::to_string(def).expect("a definition serializes").hash(&mut h);
            // Mark the path first: a component inside itself is refused by
            // the check, and this keeps a bad revision from recursing.
            self.deep.borrow_mut().insert(path.to_string(), 0);
            let mut used: Vec<&str> = def
                .nodes()
                .iter()
                .filter_map(|n| match n.kind() {
                    Some(NodeKind::Component(c)) => Some(c),
                    _ => None,
                })
                .collect();
            used.sort();
            used.dedup();
            for c in used {
                self.deep_hash(c).hash(&mut h);
            }
        }
        let out = h.finish();
        self.deep.borrow_mut().insert(path.to_string(), out);
        out
    }
}

/// The interpreter's state for one drawing.
pub(crate) struct Cx {
    pub m: Rc<Manifest>,
    pub compiled: RefCell<Rc<Compiled>>,
    pub notes: Rc<RefCell<Vec<String>>>,
    pub actions: RefCell<HashMap<String, Handler>>,
    pub on_emit: Option<Rc<dyn Fn(&str, &[V])>>,
    pub events: Option<ReadSignal<BTreeMap<String, bool>>>,
    pub on_call: Option<Rc<dyn Fn(&str, &[V])>>,
    pub native_box: Option<Rc<dyn Fn(&NativeBox) -> String>>,
    pub boxed: BTreeMap<String, String>,
    pub on_native: Option<Rc<dyn Fn(Option<&str>)>>,
    /// The native node being built or mounted.
    pub building: RefCell<Option<String>>,
    /// Live drawings: bumped once a new revision is in place.
    pub revision: Option<runtime_core::Signal<u64>>,
    /// Instances built, by definition path: what tests count rebuilds
    /// with.
    pub builds: RefCell<HashMap<String, usize>>,
}

impl Cx {
    fn new(m: Rc<Manifest>, rev: Revision, host: &Host, notes: Rc<RefCell<Vec<String>>>, live: bool) -> Rc<Cx> {
        Rc::new(Cx {
            m,
            compiled: RefCell::new(Rc::new(Compiled::new(rev))),
            notes,
            actions: RefCell::new(host.actions.iter().map(|(k, a)| (k.clone(), a.run.clone() as Handler)).collect()),
            on_emit: host.on_emit.clone(),
            events: host.events,
            on_call: host.on_call.clone(),
            native_box: host.native_box.clone(),
            boxed: host.boxed.clone(),
            on_native: host.on_native.clone(),
            building: RefCell::default(),
            revision: live.then(|| runtime_core::signal(0u64)),
            builds: RefCell::default(),
        })
    }

    pub fn compiled(&self) -> Rc<Compiled> {
        self.compiled.borrow().clone()
    }

    pub fn def(&self, path: &str) -> Option<Rc<Def>> {
        self.compiled().defs.get(path).cloned()
    }

    fn revise(&self, rev: Revision) {
        *self.compiled.borrow_mut() = Rc::new(Compiled::new(rev));
        if let Some(r) = self.revision {
            r.update(|n| n + 1);
        }
    }
}

/// A checked revision, ready to draw once (still mode): design-host's SSR
/// previews and static publish.
pub struct Interpreter {
    cx: Rc<Cx>,
}

impl Interpreter {
    /// `rev` checked against `m`; why not when it fails. `notes` collects
    /// what the drawing can't show as the app will (a slot function, a
    /// native component this host doesn't link).
    pub fn still(rev: Revision, m: Rc<Manifest>, host: &Host, notes: Rc<RefCell<Vec<String>>>) -> Result<Interpreter, Vec<String>> {
        let found = problems(&rev, &m, host);
        if !found.is_empty() {
            return Err(found);
        }
        Ok(Interpreter { cx: Cx::new(m, rev, host, notes, false) })
    }

    /// The root definition, each prop at its default except those in
    /// `props`.
    pub fn root(&self, props: &BTreeMap<String, V>) -> Element {
        let props = props.clone();
        build::root(&self.cx, Rc::new(move |name: &str| props.get(name).cloned()))
    }

    /// Instances built so far, by definition path.
    pub fn builds(&self, path: &str) -> usize {
        self.cx.builds.borrow().get(path).copied().unwrap_or(0)
    }
}

/// A revision drawn live. `revision` is the drawing to show; set it again
/// as revisions arrive. `props` holds the root's props at given values
/// (the studio's harness); `host` adds registered actions and the
/// harness's event hook.
#[component]
pub fn DefinitionView(
    #[prop(required)] revision: ReadSignal<Revision>,
    #[prop(required, static)] manifest: Rc<Manifest>,
    #[prop(required)] props: ReadSignal<BTreeMap<String, V>>,
    #[prop(static)] host: Host,
) -> Element {
    let first = revision.with_untracked(Revision::clone);
    let blocked = runtime_core::signal(problems(&first, &manifest, &host));
    let cx = Cx::new(manifest.clone(), first, &host, Rc::new(RefCell::new(Vec::new())), true);
    LAST.with(|l| *l.borrow_mut() = Rc::downgrade(&cx));
    let revise = cx.clone();
    runtime_core::effect(move || {
        let next = revision.get();
        let found = problems(&next, &manifest, &host);
        // Putting the revision in place writes the interpreter's own
        // revision signal: untracked, or this effect re-runs on it.
        runtime_core::untrack(|| {
            if found.is_empty() {
                revise.revise(next);
            }
            blocked.set(found);
        });
    });
    let lines = runtime_core::memo(move || blocked.get().join("\n"));
    ui! {
        if blocked.get().is_empty() {
            { build::live_root(&cx, props) }
        } else {
            view(test_id = "design-live-problems") { text { "{lines}" } }
        }
    }
}

std::thread_local! {
    static LAST: RefCell<std::rc::Weak<Cx>> = RefCell::new(std::rc::Weak::new());
}

/// Instances built by the [`DefinitionView`] built last on this thread,
/// by definition path, while it is mounted: what tests count rebuilds
/// with.
#[doc(hidden)]
pub fn __last_builds(path: &str) -> usize {
    LAST.with(|l| l.borrow().upgrade().map(|cx| cx.builds.borrow().get(path).copied().unwrap_or(0)).unwrap_or(0))
}
