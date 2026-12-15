//! The abstract scene tree: [`Element`], its constructors, and [`Key`].
//!
//! An `Element` is a single-use blueprint — [`realize`](crate::realize)
//! consumes it. Only [`Element::Item`] carries a payload a platform ever
//! sees; `Fragment`/`Dyn`/`Keyed`/`Owned` are pure structure the scene
//! manages itself.

use std::any::{Any, TypeId};
use std::cell::RefCell;
use std::rc::Rc;

use runtime_world::Owned;

/// The blueprint a component returns, generic over any primitive
/// vocabulary. The scene never interprets payloads: constructors stay
/// typed, and the [`Registry`](crate::Registry) handler downcasts once at
/// the platform boundary.
pub enum Element {
    /// A primitive from some vocabulary, plus children. The only variant
    /// that becomes a real [`Host`](crate::Host) node.
    Item {
        data: Box<dyn Any>,
        children: Vec<Element>,
        /// Where this node came from in its `ui!` site — see
        /// [`NodeTag`]. `None` for a node built by hand through
        /// [`item`] rather than by the macro.
        ///
        /// The field exists only under `ui-overlay`, so a normal build
        /// carries no per-node cost. Match with `..` if you do not need
        /// it; every match in the workspace does.
        #[cfg(feature = "ui-overlay")]
        tag: Option<NodeTag>,
        /// A way to build this node's `#[component]` again with new
        /// literal props, type-erased.
        ///
        /// Erased because this crate has no idea what a component is —
        /// it carries the value from the `ui!` call site that made it to
        /// the mounted node that will use it, and `runtime-vocabulary`
        /// owns both ends. `None` for a primitive, and for a component
        /// whose props are not `Clone`.
        #[cfg(feature = "ui-overlay")]
        rebuild: Option<std::rc::Rc<dyn Any>>,
    },
    /// Siblings with no node of their own. Spliced flat into the enclosing
    /// children list; the threaded splice cursor counts THROUGH it so a
    /// reactive region after a fragment resolves the correct absolute
    /// index (pinned by `fragment_base_index.spliced.golden`).
    Fragment(Vec<Element>),
    /// A structural hole: a subtree that re-realizes when the dependencies
    /// of its [`DynSpec`] change. The old subtree unrealizes (effects
    /// drop, cleanups fire) and the new one is realized fresh. Built via
    /// [`dyn_element`] (rebuild on every fire) or [`dyn_keyed`] (guarded).
    Dyn(DynSpec),
    /// A keyed reactive list: `items` re-runs reactively; each row's
    /// subtree is kept, created, or dropped by [`Key`] identity. Erased
    /// like `Item` — build through [`keyed`], which owns the typing.
    Keyed {
        items: Box<dyn Fn() -> Vec<(Key, Box<dyn Any>)>>,
        render: Box<dyn Fn(Box<dyn Any>) -> Element>,
    },
    /// A component boundary: a subtree plus the [`Owned`] scope its
    /// component body created (signals AND effects, per the kernel's
    /// collector). The scope is folded into the enclosing
    /// [`Realized`](crate::Realized) at realize time and lives exactly as
    /// long as the subtree stays realized.
    ///
    /// The scope may also carry realize-time brackets for tooling, as an
    /// attachment (see [`with_realize_hook`]). They ride inside `owned`
    /// so this variant keeps the shape published crates destructure.
    Owned { element: Box<Element>, owned: Owned },
    /// A **multi-node** primitive: one payload that mounts N sibling
    /// nodes directly into the enclosing parent through a
    /// [`register_many`](crate::Registry::register_many) handler. This
    /// carries the static `for i in 0..n` lowering: the handler gets
    /// parent access, so a batching backend can collapse the whole
    /// expansion into one FFI round-trip instead of N per-node mounts.
    ///
    /// Children-list ONLY: it stands for N sibling nodes, never a single
    /// subtree root, so realizing one as a detached root (navigator
    /// screen, keyed row root, spliced hole root) panics.
    Many { data: Box<dyn Any> },
}

/// A primitive item: typed payload + children. The payload's `TypeId` is
/// the [`Registry`](crate::Registry) dispatch key.
pub fn item<T: Any>(data: T, children: Vec<Element>) -> Element {
    // Remember what this TypeId is CALLED, so the "no handler
    // registered" panic can name the payload instead of printing a hex
    // hash nobody can map back to a type. See [`payload_type_name`].
    #[cfg(debug_assertions)]
    remember_payload_name::<T>();
    Element::Item {
        data: Box::new(data),
        children,
        #[cfg(feature = "ui-overlay")]
        tag: None,
        #[cfg(feature = "ui-overlay")]
        rebuild: None,
    }
}

/// Where a node came from: the `ui!` site that emitted it, and which
/// node of that site's `Descriptor` it is.
///
/// This is what lets an overlay patch a BUILT tree. A patch names a
/// (site, node) pair; the tag is the only thing that maps that back to
/// the `Element` that node produced. Position cannot: a reactive
/// branch, a keyed row or a `for` changes how many siblings exist, so
/// the n-th child of a parent is not a stable identity — which is why
/// dynamic slots are located by tag and never by index.
///
/// `Copy` and 12 bytes: `site` is `runtime_template::site_key` of the
/// `ui!` invocation's package / file / line / column, spliced by the
/// macro as an integer literal, and `node` is the index the split pass
/// gives this node. Both are plain numbers on purpose — this is every
/// byte the `ui-overlay` feature adds to a compiled app, and the
/// descriptor that gives the numbers meaning is a build artifact
/// alongside the binary, never inside it.
#[cfg(feature = "ui-overlay")]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct NodeTag {
    pub site: u64,
    pub node: u32,
}

/// As [`item`], with an origin tag. Emitted by `ui!` under
/// `ui-overlay`; the untagged [`item`] stays the constructor everything
/// else uses, so no public signature changes.
#[cfg(feature = "ui-overlay")]
pub fn item_tagged<T: Any>(data: T, children: Vec<Element>, tag: NodeTag) -> Element {
    #[cfg(debug_assertions)]
    remember_payload_name::<T>();
    Element::Item {
        data: Box::new(data),
        children,
        tag: Some(tag),
        rebuild: None,
    }
}

/// Attach a rebuilder to an already-built element.
///
/// Recurses through `Owned` for the same reason [`with_tag`] does: a
/// component's `Element` is a subtree behind a scope boundary, and the
/// node that represents it is the root of that subtree.
///
/// Deliberately does NOT follow a reactive region the way [`with_tag`]
/// does. A rebuilder is a promise that the overlay can swap this node's
/// subtree out and put the replacement back where it stood; the contents
/// of a region stand inside the region's anchor (or at its spliced base
/// index), both of which belong to the region's own driver, and the
/// replacement would be a whole new region nested inside the old one —
/// which the next fire of the old driver would then wipe. A region-rooted
/// component's literal props apply live when the seam has a setter for
/// them, and otherwise wait for the next render. The applier reports
/// that; see `runtime_vocabulary::overlay::live`.
#[cfg(feature = "ui-overlay")]
pub fn with_rebuild(element: Element, rebuilder: std::rc::Rc<dyn Any>) -> Element {
    match element {
        Element::Item { data, children, tag, .. } => {
            Element::Item { data, children, tag, rebuild: Some(rebuilder) }
        }
        Element::Owned { element, owned } => Element::Owned {
            element: Box::new(with_rebuild(*element, rebuilder)),
            owned,
        },
        other => other,
    }
}

/// Attach an origin tag to an already-built `Element`.
///
/// The macro wraps each node's finished expression with this rather than
/// threading a tag through every builder: the builders are the author
/// surface and must not grow a parameter for a dev-time feature.
///
/// An `Item` takes the tag. Structure is followed to the node it stands
/// for: a component's `Owned`, and a REACTIVE REGION, which has no node
/// of its own but whose contents are the only thing a call site that
/// returned one ever puts on screen. A `Fragment` is left alone — it
/// stands for several sibling nodes, and there is no single one of them
/// the call site's tag belongs to.
#[cfg(feature = "ui-overlay")]
pub fn with_tag(element: Element, tag: NodeTag) -> Element {
    match element {
        Element::Item { data, children, rebuild, .. } => {
            Element::Item { data, children, tag: Some(tag), rebuild }
        }
        // An `Owned` is a component boundary: tag the subtree ROOT it
        // wraps, so a component's own node carries the tag of the call
        // site that built it.
        Element::Owned { element, owned } => {
            Element::Owned { element: Box::new(with_tag(*element, tag)), owned }
        }
        // A region is not a node, but a component whose body IS one
        // (idea-ui's `Button` the moment a structural prop is live) has
        // no other root to carry the call site's tag — and before this
        // it carried none, so nothing registered and a patch to that
        // call site reported `0 applied` with nothing to point at.
        //
        // Tag what the region BUILDS, from inside its build closure,
        // rather than the region itself. A region runs that closure
        // again on every swap, so the tag follows its CURRENT contents
        // for free: the branch showing now carries it, and so does the
        // branch that replaces it. Registration then happens where it
        // happens for every other node — `mount_item`, on the way in —
        // and the outgoing branch's registration dies with its subtree.
        Element::Dyn(spec) => Element::Dyn(spec.map_build(move |e| with_tag(e, tag))),
        // A keyed root means the call site's ONE node renders N times,
        // so the tag names all N. That is the same accounting a `for`
        // over components already gets.
        Element::Keyed { items, render } => Element::Keyed {
            items,
            render: Box::new(move |data| with_tag(render(data), tag)),
        },
        other => other,
    }
}

// ===========================================================================
// Payload type-name registry (debug builds only)
// ===========================================================================
//
// `Box<dyn Any>` can yield a `TypeId` and nothing else — there is no way
// back to a name once the concrete type is erased. That makes the
// unregistered-payload panic read `TypeId(0x97a1bdbe…)`, which tells you
// only that SOMETHING is unregistered, not what. Finding out otherwise
// means bisecting screens by hand.
//
// So the generic constructors record `type_name::<T>()` against the
// `TypeId` on the way in. Debug-only: it costs a map insert per item
// construction and exists purely to make a crash legible.

#[cfg(debug_assertions)]
runtime_tls::thread_local! {
    static PAYLOAD_NAMES: std::cell::RefCell<std::collections::HashMap<TypeId, &'static str>> =
        std::cell::RefCell::new(std::collections::HashMap::new());
}

#[cfg(debug_assertions)]
fn remember_payload_name<T: Any>() {
    PAYLOAD_NAMES.with(|m| {
        m.borrow_mut()
            .entry(TypeId::of::<T>())
            .or_insert_with(std::any::type_name::<T>);
    });
}

/// The type name recorded for `id` by [`item`] / [`many`], if this build
/// records them and something has constructed one. Used to make the
/// registry's panics name the payload.
pub fn payload_type_name(id: TypeId) -> Option<&'static str> {
    #[cfg(debug_assertions)]
    {
        return PAYLOAD_NAMES.with(|m| m.borrow().get(&id).copied());
    }
    #[cfg(not(debug_assertions))]
    {
        let _ = id;
        None
    }
}

/// Render `id` for a panic message: the recorded type name when we have
/// one, else the bare `TypeId` (release builds, or a payload constructed
/// by a path that does not record).
pub fn describe_payload(id: TypeId) -> String {
    match payload_type_name(id) {
        Some(name) => format!("{name} ({id:?})"),
        None => format!("{id:?} (name unavailable — this is a release build)"),
    }
}

// ===========================================================================
// Registration hints
// ===========================================================================
//
// An SDK whose payloads need a handler installed at boot names the call
// that installs it, so the unregistered-payload panic can tell the author
// what to add instead of only which type is missing. Kept in every build:
// a missing registration surfaces in release builds too, and an SDK records
// the hint once per construction of its outermost payload, not per node.

runtime_tls::thread_local! {
    static REGISTRATION_HINTS: std::cell::RefCell<std::collections::HashMap<TypeId, &'static str>> =
        std::cell::RefCell::new(std::collections::HashMap::new());
}

/// Record `call` as the boot call that installs the handler for payload
/// type `T`, e.g. `"table::register(registry)"`. The realize panic for an
/// unregistered `T` quotes it. Call it where the SDK constructs the
/// payload, since an app that forgot the registration runs nothing else
/// of the SDK's.
pub fn name_registration<T: Any>(call: &'static str) {
    REGISTRATION_HINTS.with(|m| {
        m.borrow_mut().insert(TypeId::of::<T>(), call);
    });
}

/// The boot call recorded for payload `id` by [`name_registration`].
pub fn registration_hint(id: TypeId) -> Option<&'static str> {
    REGISTRATION_HINTS.with(|m| m.borrow().get(&id).copied())
}

/// The advice the unregistered-payload panics give: which SDK crate the
/// payload comes from and the call to add to the app's one registration
/// hook, `register_scene_extensions`.
///
/// The crate comes from the SDK's recorded hint ([`name_registration`])
/// when it has one (an SDK whose handlers live in another crate than its
/// payload — canvas — records one), else from the first path segment of
/// the payload's type name. Release builds record no type names, so a
/// payload without a hint gets the generic advice. A payload from the
/// framework's own crates (`runtime_*`) is a builtin primitive, not an SDK:
/// it is missing because the registry was booted with a builtin set that
/// leaves it out, so the advice says that instead of naming a `register`
/// that does not exist.
pub fn registration_advice(id: TypeId) -> String {
    let name = payload_type_name(id);
    let krate = name.and_then(|n| n.split("::").next()).filter(|k| !k.is_empty());
    if registration_hint(id).is_none() && krate.is_some_and(|k| k.starts_with("runtime_")) {
        return "it is a framework builtin primitive, and this registry was booted with a builtin \
                set that leaves it out — add it to `[package.metadata.idealyst.app] primitives` \
                (or the `BuiltinSet` passed to `register_builtins_with`)"
            .to_owned();
    }
    let call = registration_hint(id)
        .map(str::to_owned)
        .or_else(|| krate.map(|k| format!("{k}::register(registry)")));
    match call {
        Some(call) => {
            let krate = call.split("::").next().unwrap_or(&call);
            format!(
                "it comes from the `{krate}` SDK: call `{call}` from your app's \
                 `register_scene_extensions` (the one registration hook every target calls; a \
                 hand-written entry point passes it as the `register` argument of \
                 `start_in` / `run_with` / `render_path_with`)"
            )
        }
        None => "register the SDK that ships it: call `<sdk>::register(registry)` from your \
                 app's `register_scene_extensions` (the one registration hook every target calls)"
            .to_owned(),
    }
}

/// Siblings with no node of their own.
pub fn fragment(children: Vec<Element>) -> Element {
    Element::Fragment(children)
}

/// Give a fragment at the root of `element` the one node a parentless slot
/// needs, through `wrap`; anything else is already one root. Looks through
/// `Owned` so a component whose body is a fragment counts.
pub fn single_root(element: Element, wrap: impl FnOnce(Vec<Element>) -> Element) -> Element {
    match element {
        Element::Fragment(mut children) if children.len() == 1 => {
            single_root(children.pop().expect("len checked"), wrap)
        }
        Element::Fragment(children) => wrap(children),
        Element::Owned { element, owned } => {
            Element::Owned { element: Box::new(single_root(*element, wrap)), owned }
        }
        other => other,
    }
}

/// A fragment as one hole that never changes: the hole contributes the host's
/// layout-transparent anchor, so the children lay out as its parent's own.
pub(crate) fn anchored_fragment(children: Vec<Element>) -> Element {
    let children = RefCell::new(Some(children));
    let first = std::cell::Cell::new(true);
    dyn_guarded(
        move || first.replace(false),
        move || Element::Fragment(children.borrow_mut().take().unwrap_or_default()),
    )
}

/// A multi-node primitive item (see [`Element::Many`]): the payload's
/// `TypeId` dispatches to the handler registered via
/// [`register_many`](crate::Registry::register_many).
pub fn many<T: Any>(data: T) -> Element {
    #[cfg(debug_assertions)]
    remember_payload_name::<T>();
    Element::Many {
        data: Box::new(data),
    }
}

/// Attach a component body's collected scope to its returned element —
/// the manual form of [`component_scope`].
pub fn owned(element: Element, owned: Owned) -> Element {
    Element::Owned { element: Box::new(element), owned }
}

/// A realize-time bracket: called just before the subtree it is attached
/// to realizes, and the closure it returns is called just after. Both run
/// inside the realize walk, so every node the subtree mounts is created
/// between the two calls.
///
/// `Fn` (not `FnOnce`) because a hook on a reactive region re-runs for
/// every branch the region builds (see [`with_realize_hook`]).
pub type RealizeHook = Rc<dyn Fn() -> Box<dyn FnOnce()>>;

/// The realize hooks an `Element::Owned` carries, outermost first — a
/// [`runtime_world::Owned`] attachment, so adding them left the
/// `Element::Owned { element, owned }` shape untouched. Empty (absent)
/// for every element the author surface builds.
#[derive(Default)]
pub(crate) struct RealizeHooks(pub(crate) Vec<RealizeHook>);

/// Bracket `element`'s realization with `hook`, without adding a node or
/// an effect.
///
/// This is how tooling learns which mounted nodes a component produced
/// (the robot registry links a component to the first node realized
/// inside its bracket). It must not change what the host sees: a
/// structural wrapper — a `Dyn` hole, say — would put an anchor node
/// into every component on hosts that anchor regions, which is a
/// different layout in dev than in release.
///
/// Where the bracket goes, by the root's shape:
///
/// - **A reactive region** (`Dyn`, possibly under `Owned` wrappers): the
///   hook moves onto each branch the region builds, so it brackets the
///   CURRENT contents after every swap, not just the first ones.
/// - **Anything else**: an `Owned` wrapper carries it (an existing
///   `Owned` gains it as its new outermost hook). Everything that walks
///   the scene already sees through `Owned`, so the subtree reads the
///   same to every consumer.
///
/// Hooks applied later bracket OUTSIDE hooks applied earlier, so a
/// component that returns another component's element wraps it: the
/// outer component's enter runs first and its exit last.
pub fn with_realize_hook(element: Element, hook: RealizeHook) -> Element {
    if is_region_rooted(&element) {
        return match element {
            Element::Owned { element, owned } => Element::Owned {
                element: Box::new(with_realize_hook(*element, hook)),
                owned,
            },
            Element::Dyn(spec) => {
                Element::Dyn(spec.map_build(move |built| with_realize_hook(built, hook.clone())))
            }
            _ => unreachable!("is_region_rooted accepts only Owned-wrapped or bare Dyn"),
        };
    }
    match element {
        Element::Owned { element, mut owned } => {
            owned.attachment_mut::<RealizeHooks>().0.insert(0, hook);
            Element::Owned { element, owned }
        }
        other => {
            let mut owned = Owned::default();
            owned.attachment_mut::<RealizeHooks>().0.push(hook);
            Element::Owned { element: Box::new(other), owned }
        }
    }
}

/// Whether `element`, seen through `Owned` wrappers, is a reactive region
/// — a [`Dyn`](Element::Dyn) hole or a [`Keyed`](Element::Keyed) list —
/// whose contents are built later, at realize and on every swap.
pub fn is_region(element: &Element) -> bool {
    match element {
        Element::Owned { element, .. } => is_region(element),
        Element::Dyn(_) | Element::Keyed { .. } => true,
        _ => false,
    }
}

/// Pass everything a reactive region builds through `f` before it is
/// realized: each branch a [`Dyn`](Element::Dyn) hole builds (on every
/// swap), each row a [`Keyed`](Element::Keyed) list renders (each new
/// key). `Owned` wrappers are seen through and kept; any element that is
/// not a region is returned unchanged.
///
/// This is how a container that post-processes its children at build time
/// (a table stamping its rows) reaches the children a region inside it
/// builds later — the container's own walk only ever sees the region.
///
/// `f` runs untracked: it reshapes what the region builds and must not
/// become one of its dependencies (a `Plain` hole's build runs tracked,
/// so a signal `f` read would otherwise rebuild the region). A `Guarded`
/// hole's guard is untouched, so it fires exactly when it did.
pub fn map_region_builds(element: Element, f: impl Fn(Element) -> Element + 'static) -> Element {
    fn go(element: Element, f: Rc<dyn Fn(Element) -> Element>) -> Element {
        match element {
            Element::Owned { element, owned } => Element::Owned { element: Box::new(go(*element, f)), owned },
            Element::Dyn(spec) => Element::Dyn(spec.map_build(move |built| {
                let f = f.clone();
                runtime_world::untrack(move || f(built))
            })),
            Element::Keyed { items, render } => Element::Keyed {
                items,
                render: Box::new(move |data| {
                    let built = render(data);
                    let f = f.clone();
                    runtime_world::untrack(move || f(built))
                }),
            },
            other => other,
        }
    }
    go(element, Rc::new(f))
}

/// `true` when `element`, seen through `Owned` wrappers, is a `Dyn` hole.
fn is_region_rooted(element: &Element) -> bool {
    match element {
        Element::Owned { element, .. } => is_region_rooted(element),
        Element::Dyn(_) => true,
        _ => false,
    }
}

/// Run a component body — untracked, with every signal/effect it creates
/// collected — and attach the collected scope to the returned element.
/// This is what `#[component]` wraps function bodies in, built on the
/// kernel's [`component_scope`](runtime_world::component_scope) collector.
pub fn component_scope(f: impl FnOnce() -> Element) -> Element {
    // The component's body builds in its own `use_id` frame, seated in
    // the frame it was written in (see `id_frame`).
    let seat = crate::id_frame::take_seat();
    #[cfg(feature = "robot")]
    let mut owner = None;
    let (element, owned) = crate::id_frame::with_frame(seat, || runtime_world::component_scope(|| {
        #[cfg(feature = "robot")]
        let _restore = {
            owner = runtime_world::robot_owner::Owner::component();
            runtime_world::robot_owner::enter(owner.clone())
        };
        f()
    }));
    #[cfg(feature = "robot")]
    let mut owned = owned;
    #[cfg(feature = "robot")]
    if let Some(owner) = owner {
        owned.attachment_mut::<RealizeHooks>().0.insert(0, Rc::new(move || {
            let restore = runtime_world::robot_owner::enter(Some(owner.clone()));
            Box::new(move || drop(restore))
        }));
    }
    if !cfg!(feature = "robot") && owned.is_empty() {
        element
    } else {
        Element::Owned { element: Box::new(element), owned }
    }
}

// ============================================================================
// Dyn — the structural hole's spec.
// ============================================================================

/// A retire hook: receives the swapped-out subtree as a boxed
/// [`Retired<N>`](crate::Retired) (type-erased — `Element` is
/// node-agnostic; downcast to `Retired<YourNode>`) INSTEAD of the driver
/// tearing it down. The hook owns BOTH halves of the teardown:
///
/// - **drop timing** — the hook holds the `Realized` while an exit
///   animation plays and drops it in the `after_ms` task;
/// - **structural detachment** — the driver does NOT `remove_child` /
///   `clear_children` the outgoing nodes; the hook removes them (the
///   `Retired` carries `parent` + `nodes`) when the animation completes.
///   Detaching eagerly would defeat the hook's whole purpose: an exit
///   animation on an already-detached node is invisible (removed from
///   the DOM / view tree before a single frame renders).
///
/// Because the outgoing nodes stay attached while the incoming branch
/// builds, a retire hole should be the sole child of a dedicated
/// container (the presence placeholder pattern) so the transient
/// old+new coexistence can't skew sibling indices.
pub type RetireHook = Box<dyn FnMut(Box<dyn Any>)>;

/// How a Dyn hole decides and builds. The build closure is invoked by the
/// driver INSIDE the fresh subtree's collector (`collect_owned`) — element
/// construction runs in the new scope, so effects a builder creates
/// (probe cleanups, component effects) die with the subtree they belong
/// to.
pub enum DynKind {
    /// Rebuild on EVERY fire; the closure runs TRACKED (inside the fresh
    /// scope) — its eager signal reads are the rebuild dependencies.
    Plain(Box<dyn Fn() -> Element>),
    /// Guarded: `changed` runs TRACKED, BEFORE any teardown, and reports
    /// whether the guard value moved; on `false` the driver does nothing
    /// structurally. `build` then runs UNTRACKED inside the fresh scope
    /// (only the predicate's reads are deps).
    Guarded {
        changed: Box<dyn Fn() -> bool>,
        build: Box<dyn Fn() -> Element>,
    },
}

/// The spec a Dyn driver executes.
pub struct DynSpec {
    pub(crate) kind: DynKind,
    pub(crate) retire: Option<RetireHook>,
}

impl DynSpec {
    /// Wrap whatever this hole builds, on EVERY build.
    ///
    /// That "every build" is the whole property [`with_tag`] and
    /// [`with_realize_hook`] need: the wrapper runs again each time the
    /// region swaps, so the contents that are showing are always the ones
    /// carrying the tag / hook.
    /// The guard (`changed`) is untouched — wrapping it would change when
    /// the region fires, and this must change only what it produces.
    pub(crate) fn map_build(self, f: impl Fn(Element) -> Element + 'static) -> DynSpec {
        let DynSpec { kind, retire } = self;
        let kind = match kind {
            DynKind::Plain(build) => DynKind::Plain(Box::new(move || f(build()))),
            DynKind::Guarded { changed, build } => DynKind::Guarded {
                changed,
                build: Box::new(move || f(build())),
            },
        };
        DynSpec { kind, retire }
    }
}

/// A structural hole that rebuilds on EVERY dependency change. The closure
/// runs tracked (its eager signal reads are the rebuild deps) — there is no
/// output dedup: the closure IS the dependency source (pinned by
/// `dynamic_swap.anchored.golden`).
///
/// Deliberately explicit: swapping a subtree is heavier than rebinding a
/// value prop, so it should be visible at the call site.
pub fn dyn_element(f: impl Fn() -> Element + 'static) -> Element {
    let f = framed_builds(f);
    Element::Dyn(DynSpec {
        kind: DynKind::Plain(Box::new(f)),
        retire: None,
    })
}

/// Wrap a hole's build so each run opens a `use_id` frame under the seat
/// the hole took where it was written, numbered by the build: the driver
/// calls it later, outside that frame (see `id_frame`).
fn framed_builds(build: impl Fn() -> Element + 'static) -> impl Fn() -> Element + 'static {
    let seat = crate::id_frame::take_seat();
    let builds = std::cell::Cell::new(0u64);
    move || {
        let n = builds.replace(builds.get() + 1);
        crate::id_frame::with_frame(crate::id_frame::mix(seat, n), || build())
    }
}

/// A GUARDED structural hole: `select` runs tracked and produces a guard
/// value; the subtree is torn down and rebuilt (via `build`, run
/// UNTRACKED) only when that value actually changes. A re-fire whose guard
/// value is unchanged does nothing structurally.
///
/// The dedup matters because a
/// `when` predicate that reads extra signals beyond its boolean (a
/// `version` tick, say) must not recreate the branch's gesture nodes
/// mid-press when only the tick changed. `when(cond, then, else)` lowers
/// to `dyn_keyed(cond, |&b| ...)`; a literal-armed `switch` lowers to
/// `dyn_keyed(discriminant, ...)`.
pub fn dyn_keyed<K, S, B>(select: S, build: B) -> Element
where
    K: PartialEq + 'static,
    S: Fn() -> K + 'static,
    B: Fn(&K) -> Element + 'static,
{
    // Per-hole guard state: an Element is single-use (realize consumes
    // it), so the cell is exactly one driver effect's `last_active`. It is
    // shared between the decision closure (writes the key) and the build
    // closure (reads it) — the driver calls them in that order.
    let last: Rc<RefCell<Option<K>>> = Rc::new(RefCell::new(None));
    let last_build = Rc::clone(&last);
    let build = framed_builds(move || {
        let guard = last_build.borrow();
        build(guard.as_ref().expect("guard key is set before build"))
    });
    Element::Dyn(DynSpec {
        kind: DynKind::Guarded {
            changed: Box::new(move || {
                let key = select(); // tracked by the driver effect
                if last.borrow().as_ref() == Some(&key) {
                    return false;
                }
                *last.borrow_mut() = Some(key);
                true
            }),
            build: Box::new(build),
        },
        retire: None,
    })
}

/// A guarded structural hole from its two halves, as [`DynKind::Guarded`]
/// describes them: `changed` runs tracked and says whether the guard moved,
/// `build` runs untracked after a `true`. [`dyn_keyed`] is the typed way to
/// write one; this is for a hole whose halves were taken apart with
/// [`DynSpec::into_parts`] — a remote component's hole, rebuilt on the host
/// with each half calling back into the bundle that owns the guard state.
pub fn dyn_guarded(changed: impl Fn() -> bool + 'static, build: impl Fn() -> Element + 'static) -> Element {
    let build = framed_builds(build);
    Element::Dyn(DynSpec {
        kind: DynKind::Guarded { changed: Box::new(changed), build: Box::new(build) },
        retire: None,
    })
}

impl DynSpec {
    /// The hole's closures and retire hook, taken apart — so a remote
    /// component can send each across the boundary as a callback.
    /// [`dyn_element`] / [`dyn_guarded`] put them back together.
    pub fn into_parts(self) -> (DynKind, Option<RetireHook>) {
        (self.kind, self.retire)
    }
}

impl Element {
    /// Install a retire hook on a `Dyn` hole (see [`RetireHook`]). The
    /// swapped-out subtree is handed to the hook (as a boxed
    /// [`Retired<N>`](crate::Retired)) with its nodes STILL ATTACHED;
    /// the hook owns detachment + drop timing. Default (no hook): the
    /// driver detaches and drops immediately.
    ///
    /// Panics on non-`Dyn` elements — retiring is a structural-hole
    /// concept only.
    pub fn with_retire(self, hook: impl FnMut(Box<dyn Any>) + 'static) -> Element {
        match self {
            Element::Dyn(mut spec) => {
                spec.retire = Some(Box::new(hook));
                Element::Dyn(spec)
            }
            _ => panic!("Element::with_retire: retire hooks only apply to Dyn elements"),
        }
    }
}

// ============================================================================
// Keyed — typed constructor + Key.
// ============================================================================

/// A keyed, reactive list. `items` is tracked: whenever a signal it reads
/// changes, the list reconciles. Each item is identified by `key(&item)`:
///
/// - a NEW key realizes `render(item)` fresh (mount),
/// - a key that DISAPPEARS drops its subtree (unmount: effects die,
///   cleanups fire),
/// - a KEPT key reuses its live subtree untouched — `render` is NOT
///   called again, so row-local signals and effects survive edits
///   elsewhere in the list.
///
/// A row body that is a [`fragment`] contributes several flat sibling
/// nodes; the reconciler accounts in per-row node *vectors*
/// (`each_multi_node_rows.spliced.golden`).
///
/// The key function is required on purpose: positional identity silently
/// hands one row's live state to another when items shift.
pub fn keyed<T, I, KF, K, RF>(items: I, key: KF, render: RF) -> Element
where
    T: 'static,
    I: Fn() -> Vec<T> + 'static,
    KF: Fn(&T) -> K + 'static,
    K: Into<Key>,
    RF: Fn(T) -> Element + 'static,
{
    // Each row builds in a `use_id` frame seeded by its key under the
    // list's seat, so a row keeps its ids when the list reorders.
    let seat = crate::id_frame::take_seat();
    Element::Keyed {
        items: Box::new(move || {
            items()
                .into_iter()
                .map(|item| {
                    let k: Key = key(&item).into();
                    (k.clone(), Box::new((k, item)) as Box<dyn Any>)
                })
                .collect()
        }),
        render: Box::new(move |data| {
            let (k, item) = *data.downcast::<(Key, T)>().expect("keyed list: item type mismatch");
            crate::id_frame::with_frame(crate::id_frame::key_seed(seat, &k), || render(item))
        }),
    }
}

/// A list item's identity. Every keyed item must produce one, and keys
/// must be unique within their list — reconciliation panics on a
/// duplicate.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum Key {
    Int(i64),
    UInt(u64),
    Str(String),
}

macro_rules! impl_key_from {
    ($variant:ident : $repr:ty => $($t:ty),+) => {$(
        impl From<$t> for Key {
            fn from(value: $t) -> Key {
                Key::$variant(value as $repr)
            }
        }
    )+};
}

impl_key_from!(Int: i64 => i8, i16, i32, i64);
impl_key_from!(UInt: u64 => u8, u16, u32, u64, usize);

impl From<&str> for Key {
    fn from(value: &str) -> Key {
        Key::Str(value.to_string())
    }
}

impl From<String> for Key {
    fn from(value: String) -> Key {
        Key::Str(value)
    }
}
