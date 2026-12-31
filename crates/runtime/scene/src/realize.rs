//! Realization: walk an [`Element`] tree once, delegate every `Item` to
//! its [`Registry`] handler, spawn one driver effect per structural hole,
//! and collect everything created into a [`Realized`] whose drop is the
//! entire unmount story.
//!
//! # Structural drivers
//!
//! Each Dyn/Keyed driver invariant names the `scene-parity` golden that
//! pins it; any change to the orderings below must survive that suite.
//!
//! **The two OPPOSITE dispose orderings** (both deliberate, both pinned):
//!
//! - **Anchored** swap (`dispose_order_when.anchored.golden`): the old
//!   branch's scope drops FIRST (cleanups fire), THEN the anchor is
//!   cleared, then the new branch builds. The anchor keeps the region's
//!   place in the tree, so there is no window where a sibling's index
//!   shifts; dropping the scope first frees the old subtree's reactive
//!   slots atomically before any node is touched.
//! - **Spliced** swap (`dispose_order_when.spliced.golden`,
//!   `dispose_order_each.spliced.golden`): the old node(s) are
//!   `remove_child`'d FIRST, THEN the scope drops. Order matters — the
//!   native view leaves the tree before the scope frees so a reactive
//!   style/text effect in the old subtree can never fire against a
//!   half-detached node.

use std::any::Any;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use runtime_world::{collect_owned, effect, unanchored, untrack, Owned};

use crate::element::{anchored_fragment, single_root, DynKind, DynSpec, Element, Key};
use crate::host::Host;
use crate::registry::Registry;

// ============================================================================
// Splice positions
// ============================================================================

/// The live node counts of every spliced region in ONE parent's child
/// list, in child order. Shared (via `Rc`) by the regions of that parent
/// so each can find where it starts at the moment it splices.
///
/// # The bug this prevents
///
/// A region must not capture its start as a plain `usize` at mount (the
/// number of nodes before it AT THAT MOMENT). When a region earlier in
/// the same parent later changes how many nodes it holds — an `if`
/// turning on, a sibling keyed list growing or shrinking, a `match` arm
/// with a different node count — a cached index goes stale: a keyed row
/// whose key changed in place (removed, then re-inserted at `base + i`)
/// lands one slot too high per node the earlier region gained, and a
/// sibling list's remounted head lands after the items list when an
/// earlier region shrinks. Counting the live totals of the earlier
/// regions at splice time keeps the index exact without touching the
/// host contract (`insert_at` stays index-based).
#[derive(Default)]
struct SpliceLedger {
    counts: RefCell<Vec<usize>>,
}

/// Where a spliced region (or a parked deferred item) starts in its
/// parent: the nodes before it that never change count (`fixed` — static
/// items, anchored regions, `Many` rows, parked placeholders) plus the
/// CURRENT node count of every spliced region before it. Read when the
/// region splices, never cached.
#[derive(Clone)]
pub(crate) struct SpliceBase {
    fixed: usize,
    ledger: Rc<SpliceLedger>,
    regions_before: usize,
}

impl SpliceBase {
    /// The region's absolute child index in its parent right now.
    pub(crate) fn index(&self) -> usize {
        let counts = self.ledger.counts.borrow();
        self.fixed + counts[..self.regions_before].iter().sum::<usize>()
    }
}

/// A spliced region's handle for publishing its own node count, so the
/// regions after it in the same parent see it. Must be updated whenever
/// the region's node set in the parent changes.
pub(crate) struct SpliceCount {
    ledger: Rc<SpliceLedger>,
    slot: usize,
}

impl SpliceCount {
    fn set(&self, count: usize) {
        self.ledger.counts.borrow_mut()[self.slot] = count;
    }
}

/// The running position while realizing one parent's children. Threaded
/// THROUGH fragments (they splice flat into the same parent), fresh per
/// parent.
pub(crate) struct SpliceCursor {
    fixed: usize,
    ledger: Rc<SpliceLedger>,
}

impl SpliceCursor {
    fn new() -> Self {
        SpliceCursor {
            fixed: 0,
            ledger: Rc::new(SpliceLedger::default()),
        }
    }

    /// Account `n` nodes whose count never changes.
    fn advance_fixed(&mut self, n: usize) {
        self.fixed += n;
    }

    /// Where the next child starts, for a fixed-size child.
    fn base(&self) -> SpliceBase {
        SpliceBase {
            fixed: self.fixed,
            ledger: self.ledger.clone(),
            regions_before: self.ledger.counts.borrow().len(),
        }
    }

    /// Open a spliced region at the current position: its base, plus the
    /// handle it publishes its live node count through (starts at 0, which
    /// is exact until the region's first splice inserts anything).
    fn open_region(&mut self) -> (SpliceBase, SpliceCount) {
        let base = self.base();
        let mut counts = self.ledger.counts.borrow_mut();
        let slot = counts.len();
        counts.push(0);
        (
            base,
            SpliceCount {
                ledger: self.ledger.clone(),
                slot,
            },
        )
    }
}

// ============================================================================
// Live tree
// ============================================================================

/// A realized tree: the live structure plus the [`Owned`] scope holding
/// every signal/effect created during realization (driver effects, prop
/// bindings, absorbed component scopes). **Dropping this IS unmount** —
/// cleanups fire, subscriptions unlink, slots free. Structural detachment
/// of the root nodes is the caller's business (the enclosing region or
/// host does it).
pub struct Realized<N> {
    /// The live structure. Public so hosts (navigators, tests) can walk it.
    pub root: LiveNode<N>,
    owned: Owned,
}

impl<N: Clone> Realized<N> {
    /// The top-level backend nodes this tree contributes to a parent —
    /// see [`LiveNode::collect_nodes`].
    pub fn collect_nodes(&self) -> Vec<N> {
        self.root.collect_nodes()
    }

    /// The reactive scope this tree owns (diagnostics: slot counts).
    pub fn owned(&self) -> &Owned {
        &self.owned
    }
}

/// The live counterpart of an [`Element`]: real nodes where items were,
/// structure elsewhere.
pub enum LiveNode<N> {
    /// A mounted primitive and the live children its handler realized.
    Item {
        node: N,
        children: Vec<LiveNode<N>>,
        /// Which `ui!` node built this, what kind of payload it is, and
        /// the handles a patch needs to reach it.
        ///
        /// Held by `Rc` because the OVERLAY REGISTRY holds the matching
        /// `Weak` — see [`crate::live`]. That is the whole
        /// unregistration story: dropping this live tree is unmount, and
        /// it drops the `Rc`, so the registry's entry goes dead with no
        /// cleanup hook to forget to fire.
        ///
        /// Only under `ui-overlay`, so a normal build carries no
        /// per-node cost. Match with `..`.
        #[cfg(feature = "ui-overlay")]
        origin: Option<Rc<crate::live::LiveOrigin<N>>>,
    },
    /// Flat siblings, no node of their own.
    Fragment(Vec<LiveNode<N>>),
    /// A live structural hole (see [`DynLive`]).
    Dyn(DynLive<N>),
    /// A live keyed list (see [`KeyedLive`]).
    Keyed(KeyedLive<N>),
    /// An item whose handler had not arrived yet (see [`DeferredLive`]):
    /// a placeholder holds its position until
    /// [`Registry::register_deferred`](crate::Registry::register_deferred)
    /// realizes it in place.
    Deferred(DeferredLive<N>),
}

impl<N: Clone> LiveNode<N> {
    /// The top-level backend nodes this subtree contributes to its parent,
    /// in order: an item is one node, a fragment is its children's nodes
    /// concatenated, an anchored region is its anchor, and a spliced
    /// region is its *current* spliced node set. This is the multi-node
    /// accounting unit the keyed reconciler works in
    /// (`each_multi_node_rows.spliced.golden`).
    pub fn collect_nodes(&self) -> Vec<N> {
        let mut out = Vec::new();
        self.collect_nodes_into(&mut out);
        out
    }

    fn collect_nodes_into(&self, out: &mut Vec<N>) {
        match self {
            LiveNode::Item { node, .. } => out.push(node.clone()),
            LiveNode::Fragment(children) => {
                for child in children {
                    child.collect_nodes_into(out);
                }
            }
            LiveNode::Dyn(dyn_live) => match &dyn_live.anchor {
                Some(anchor) => out.push(anchor.clone()),
                None => out.extend(dyn_live.slot.borrow().nodes.iter().cloned()),
            },
            LiveNode::Keyed(keyed) => match keyed {
                KeyedLive::Anchored { anchor, .. } => out.push(anchor.clone()),
                KeyedLive::Spliced { state } => {
                    for entry in &state.borrow().rows {
                        out.extend(entry.nodes.iter().cloned());
                    }
                }
            },
            // Parked: the placeholder IS the item's node until the
            // handler arrives; drained: the real node(s) it produced.
            // Exactly one of the two is present, so the count this
            // contributes to an enclosing index is stable across the
            // drain (see `realize_parked`).
            LiveNode::Deferred(deferred) => {
                let slot = deferred.slot.borrow();
                match &slot.placeholder {
                    Some(placeholder) => out.push(placeholder.clone()),
                    None => out.extend(slot.nodes.iter().cloned()),
                }
            }
        }
    }
}

/// A live structural hole. `anchor` is `Some` on the anchored path (the
/// hole contributes exactly the anchor node) and `None` on the spliced
/// path (the hole contributes its current spliced nodes).
pub struct DynLive<N> {
    pub(crate) anchor: Option<N>,
    pub(crate) slot: Rc<RefCell<DynSlot<N>>>,
}

impl<N> DynLive<N> {
    /// Borrow the hole's current subtree (`None` before the first build —
    /// only observable if the driver's first fire panicked).
    pub fn with_current<R>(&self, f: impl FnOnce(Option<&Realized<N>>) -> R) -> R {
        f(self.slot.borrow().realized.as_ref())
    }

    /// A clonable read handle onto this hole's CURRENT subtree — for
    /// handlers whose own effects must reach the freshly swapped-in
    /// nodes after a driver fire (the presence handler's enter-animation
    /// effect: driver builds the child, then the handler's later-created
    /// effect applies the pre-paint presence snap to it).
    pub fn watch(&self) -> DynWatch<N> {
        DynWatch {
            slot: Rc::clone(&self.slot),
        }
    }
}

/// Clonable read handle over a Dyn hole's current subtree (see
/// [`DynLive::watch`]). Holds the slot `Rc`, so it stays valid for the
/// hole's whole life and returns an empty set after the enclosing
/// `Realized` starts tearing down.
pub struct DynWatch<N> {
    slot: Rc<RefCell<DynSlot<N>>>,
}

impl<N> Clone for DynWatch<N> {
    fn clone(&self) -> Self {
        DynWatch {
            slot: Rc::clone(&self.slot),
        }
    }
}

impl<N: Clone> DynWatch<N> {
    /// The top-level nodes of the hole's CURRENT subtree, in order
    /// (empty before the first build or while the hole is empty). Do not
    /// call from inside the hole's own build — the slot is published
    /// after the build returns.
    pub fn current_nodes(&self) -> Vec<N> {
        self.slot
            .borrow()
            .realized
            .as_ref()
            .map(|r| r.collect_nodes())
            .unwrap_or_default()
    }
}

/// The swapped state behind a Dyn hole: the current subtree and (spliced
/// path) the node set it spliced into the parent.
pub(crate) struct DynSlot<N> {
    pub(crate) realized: Option<Realized<N>>,
    pub(crate) nodes: Vec<N>,
}

// ============================================================================
// Deferred (late-bound) items
// ============================================================================

/// A live item whose payload kind was declared late-bound
/// ([`Registry::defer`](crate::Registry::defer)) and whose handler had not
/// arrived when realize reached it.
///
/// While parked, a layout-transparent placeholder
/// ([`Host::create_anchor`](crate::Host::create_anchor)) occupies the
/// item's slot in the parent. When the handler arrives, the item realizes
/// through the ORDINARY realize path and its node is spliced in at the
/// placeholder's index, which is then removed — one node out, one node in,
/// so no sibling's index ever moves and nothing else remounts.
pub struct DeferredLive<N> {
    pub(crate) slot: Rc<RefCell<DeferredSlot<N>>>,
}

impl<N: Clone> DeferredLive<N> {
    /// `false` while the handler is still missing.
    pub fn is_realized(&self) -> bool {
        self.slot.borrow().realized.is_some()
    }

    /// Borrow the drained subtree (`None` while still parked).
    pub fn with_current<R>(&self, f: impl FnOnce(Option<&Realized<N>>) -> R) -> R {
        f(self.slot.borrow().realized.as_ref())
    }
}

/// The parked state of a deferred item.
///
/// The STRONG handle lives here, in the enclosing tree's [`LiveNode`]; the
/// registry keeps only a `Weak`. Unmounting the enclosing subtree
/// therefore drops the parked element, the placeholder handle and — after
/// a drain — the item's own `Realized`, through the ordinary
/// drop-as-unmount path, with no registry bookkeeping.
pub(crate) struct DeferredSlot<N> {
    /// The item element, held verbatim until the handler arrives. `None`
    /// once drained.
    pub(crate) element: Option<Element>,
    /// The parent to splice into, and where the placeholder sits within
    /// it (resolved at drain time — see [`SpliceBase`]).
    pub(crate) parent: N,
    pub(crate) base: SpliceBase,
    /// `Some` while parked, `None` once drained.
    pub(crate) placeholder: Option<N>,
    pub(crate) realized: Option<Realized<N>>,
    pub(crate) nodes: Vec<N>,
    /// Ambient context captured at park time — the drain runs long after
    /// the mount that parked the item (see `region_context`).
    pub(crate) region: crate::region_context::CapturedRegion,
}

/// Realize one parked item now that its handler is installed. Called by
/// [`Registry::register_deferred`](crate::Registry::register_deferred) in
/// park (= document) order.
///
/// The mount itself is a plain [`realize`] of the element that was parked,
/// so the handler call, the child walk, the node shape and the subtree's
/// own [`Owned`] scope are all exactly what an eager mount would have
/// produced. Only the attach differs: `insert_at` at the placeholder's
/// index, then `remove_child` of the placeholder — in that order, so the
/// index is still valid when the real node goes in.
///
/// The index is resolved NOW, from the placeholder's [`SpliceBase`], so
/// spliced regions before the item that changed their node count since
/// it parked are accounted for. A deferred item may not be a subtree ROOT at all
/// (see [`MountCx::mount_item`]), which is what keeps every cached
/// top-level node vector in the tree (keyed rows, spliced holes) out of
/// the drain's way — those caches only ever hold region roots.
pub(crate) fn realize_parked<H: Host>(
    backend: &Rc<RefCell<H>>,
    registry: &Rc<Registry<H>>,
    slot: &Rc<RefCell<DeferredSlot<H::Node>>>,
) {
    let (element, parent, base, placeholder, region) = {
        let mut s = slot.borrow_mut();
        // Already drained (a second registration for the same kind).
        let (Some(element), Some(placeholder)) = (s.element.take(), s.placeholder.take()) else {
            return;
        };
        (element, s.parent.clone(), s.base.clone(), placeholder, s.region.clone())
        // borrow released before any handler runs
    };

    let realized = region.enter(|| realize(backend, registry, element));
    let nodes = realized.collect_nodes();
    let index = base.index();
    {
        let mut b = backend.borrow_mut();
        let mut p = parent.clone();
        for (i, node) in nodes.iter().enumerate() {
            b.insert_at(&mut p, node.clone(), index + i);
        }
        b.remove_child(&parent, &placeholder);
    }

    let mut s = slot.borrow_mut();
    s.nodes = nodes;
    s.realized = Some(realized);
}

/// A live keyed list.
pub enum KeyedLive<N> {
    /// No-splice fallback: the whole list lives under an anchor and fully
    /// rebuilds on every change (`each_append.anchored.golden`).
    Anchored {
        anchor: N,
        slot: Rc<RefCell<Option<Realized<N>>>>,
    },
    /// Keyed reconciliation directly in the real parent.
    Spliced { state: Rc<RefCell<KeyedState<N>>> },
}

/// The mounted rows of a spliced keyed list, in list order.
pub struct KeyedState<N> {
    pub(crate) rows: Vec<KeyedEntry<N>>,
}

impl<N> KeyedState<N> {
    /// Number of mounted rows.
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// Borrow one row's realized subtree by key.
    pub fn with_row<R>(&self, key: &Key, f: impl FnOnce(&Realized<N>) -> R) -> Option<R> {
        self.rows
            .iter()
            .find(|e| e.key == *key)
            .map(|e| f(&e.realized))
    }
}

/// One mounted row: its identity, its realized subtree (owns the row's
/// signals/effects/cleanups), and the top-level nodes the row spliced into
/// the parent (a row body can be several flat siblings).
pub(crate) struct KeyedEntry<N> {
    pub(crate) key: Key,
    pub(crate) realized: Realized<N>,
    pub(crate) nodes: Vec<N>,
}

// ============================================================================
// MountCx + realization walk
// ============================================================================

/// The context handed to [`Registry`](crate::Registry) handlers: full
/// backend access plus the scene's child-realization entry points. Also
/// the internal walk state (live-node frames, absorbed component scopes).
pub struct MountCx<'a, H: Host> {
    backend: &'a Rc<RefCell<H>>,
    registry: &'a Rc<Registry<H>>,
    /// One frame per in-flight handler invocation: the live children that
    /// handler's `realize_children_into` calls have produced so far.
    frames: Vec<Vec<LiveNode<H::Node>>>,
    /// Component scopes (`Element::Owned`) encountered during this walk,
    /// folded into the resulting `Realized`'s `Owned` at the end.
    absorbed: Vec<Owned>,
    /// What in-flight handlers left for their nodes'
    /// [`LiveOrigin`](crate::live::LiveOrigin)s, each with the
    /// `frames.len()` of the handler that left it. A stack here rather than
    /// a local of `mount_item`, which would add to every level of the
    /// recursion (see `depth`).
    #[cfg(feature = "ui-overlay")]
    annotations: Vec<(usize, Rc<dyn Any>)>,
}

impl<'a, H: Host> MountCx<'a, H> {
    /// The platform backend, for handlers that need `create_*`/prop calls.
    pub fn backend(&self) -> &Rc<RefCell<H>> {
        self.backend
    }

    /// The handler registry (rarely needed by handlers directly).
    pub fn registry(&self) -> &Rc<Registry<H>> {
        self.registry
    }

    /// Attach `annotation` to the live registration of the node this handler
    /// is mounting ([`LiveOrigin::annotation`](crate::live::LiveOrigin)).
    /// Dropped for a node the macro didn't tag. Call it before
    /// [`realize_children_into`](Self::realize_children_into) or after it:
    /// a child's handler has its own.
    #[cfg(feature = "ui-overlay")]
    pub fn annotate_live(&mut self, annotation: Rc<dyn Any>) {
        self.annotations.push((self.frames.len(), annotation));
    }

    /// The annotation of the handler whose frame is innermost, if it left
    /// one. A child's was taken when the child finished mounting.
    #[cfg(feature = "ui-overlay")]
    #[inline(never)]
    fn take_annotation(&mut self) -> Option<Rc<dyn Any>> {
        let depth = self.frames.len();
        let mut taken = None;
        while self.annotations.last().is_some_and(|(at, _)| *at == depth) {
            // The last call wins: it is the first popped.
            let (_, annotation) = self.annotations.pop()?;
            taken.get_or_insert(annotation);
        }
        taken
    }

    /// Realize `children` into `parent`: the child-splice loop. Static items append
    /// with plain `insert`; fragments splice flat; reactive regions take
    /// the spliced path (when [`Host::supports_splice`]) or nest under an
    /// anchor. A single threaded [`SpliceCursor`] runs THROUGH fragments
    /// so a reactive region after a fragment resolves its correct ABSOLUTE
    /// index in `parent` (`fragment_base_index.spliced.golden`), and every
    /// spliced region's live node count is shared with the regions after
    /// it, so their indices stay exact as earlier regions grow or shrink.
    ///
    /// Call once per parent: the cursor starts at 0, so a second batch of
    /// children for the same parent would mis-base later reactive regions.
    pub fn realize_children_into(&mut self, parent: &mut H::Node, children: Vec<Element>) {
        let mut cursor = SpliceCursor::new();
        let nodes = self.splice_children(parent, children, &mut cursor);
        self.frames
            .last_mut()
            .expect("realize_children_into called outside a handler invocation")
            .extend(nodes);
    }

    /// The live children the CURRENT handler invocation has realized so
    /// far (everything its `realize_children_into` calls appended). Lets
    /// a handler introspect what it just mounted — e.g. the presence
    /// handler grabs its hole's [`DynLive::watch`] handle to reach the
    /// swapped-in child from its animation effect.
    pub fn realized_children(&self) -> &[LiveNode<H::Node>] {
        self.frames
            .last()
            .expect("realized_children called outside a handler invocation")
    }

    /// Realize a detached single-root tree (a navigator's layout): returns
    /// the root node (not attached to anything) and the `Realized` that owns
    /// the subtree. A fragment root nests under an anchor, so its children
    /// lay out as the caller's parent's own. Panics on a root with no single
    /// node of its own, which only an [`Element::Many`] is.
    pub fn realize_detached(&mut self, element: Element) -> (H::Node, Realized<H::Node>) {
        let element = single_root(element, anchored_fragment);
        let realized = build_realized(
            self.backend,
            self.registry,
            move || element,
            false,
            |cx, element| cx.realize_element_detached(element),
        );
        let mut nodes = realized.collect_nodes();
        match nodes.len() {
            1 => (nodes.pop().expect("len checked"), realized),
            n => panic!(
                "realize_detached requires a single-root element (got {n} top-level nodes)"
            ),
        }
    }

    /// Realize one element DETACHED (no parent splice) with everything it
    /// creates owned by the AMBIENT collector — i.e. by the enclosing
    /// subtree's `Realized`, unlike [`realize_detached`](Self::realize_detached)
    /// which returns a separately-owned `Realized`. This is the
    /// [`ManyHandler`](crate::registry::ManyHandler) fallback seam: a
    /// many-handler builds each row detached through the normal registry
    /// path, then attaches all top nodes in one `insert_many`, and the
    /// rows' effects/cleanups die with the enclosing subtree exactly as
    /// per-node-mounted children would.
    pub fn realize_in_place(&mut self, element: Element) -> LiveNode<H::Node> {
        let (element, exits) = self.unwrap_owned(element);
        let live = self.realize_element_detached(element);
        run_exits(exits);
        live
    }

    // --- internal walk ---

    /// Peel `Element::Owned` wrappers, banking their scopes for the merge
    /// and ENTERING their realize hooks (outermost first). The returned
    /// exits must run, via [`run_exits`], once the peeled element has
    /// realized — every caller realizes it immediately.
    fn unwrap_owned(&mut self, mut element: Element) -> (Element, Vec<Box<dyn FnOnce()>>) {
        let mut exits: Vec<Box<dyn FnOnce()>> = Vec::new();
        loop {
            match element {
                Element::Owned { element: inner, mut owned } => {
                    // Take the hooks and the context frame BEFORE banking
                    // the scope: the merge into the enclosing scope must
                    // not carry them on.
                    let hooks = owned.take_attachment::<crate::element::RealizeHooks>();
                    // The frame the component body ended in: what it
                    // provided is visible to the nodes its elements mount
                    // (see `runtime_world::component_scope`).
                    if let Some(frame) = owned.take_attachment::<runtime_world::ContextFrame>() {
                        let restore = frame.install();
                        exits.push(Box::new(move || drop(restore)));
                    }
                    self.absorbed.push(owned);
                    for hook in hooks.map(|h| h.0).unwrap_or_default() {
                        exits.push(hook());
                    }
                    element = *inner;
                }
                other => return (other, exits),
            }
        }
    }

    /// The core child-splice loop. `cursor` is threaded (never reset) so
    /// fragments — and any reactive region following one — see the
    /// absolute child index within `parent`.
    fn splice_children(
        &mut self,
        parent: &mut H::Node,
        children: Vec<Element>,
        cursor: &mut SpliceCursor,
    ) -> Vec<LiveNode<H::Node>> {
        let mut out = Vec::with_capacity(children.len());
        for child in children {
            let (child, exits) = self.unwrap_owned(child);
            match child {
                Element::Fragment(sub) => {
                    // Layout-transparent: splice the fragment's children
                    // directly into `parent`, sharing the SAME counter.
                    let nested = self.splice_children(parent, sub, cursor);
                    out.push(LiveNode::Fragment(nested));
                }
                Element::Many { data } => {
                    // Multi-node primitive: the handler mounts N siblings
                    // directly into the REAL parent (batched or per-node
                    // — its call) and reports how many top-level nodes it
                    // contributed, so a reactive region after it resolves
                    // the correct absolute index.
                    let type_id = (*data).type_id();
                    let handler = self.registry.get_many(type_id).unwrap_or_else(|| {
                        panic!(
                            "runtime-scene: no MANY handler registered for item payload \
                             {} — {}",
                            crate::element::describe_payload(type_id),
                            crate::element::registration_advice(type_id)
                        )
                    });
                    let payload: Rc<dyn Any> = Rc::from(data);
                    let (live, count) = handler(self, payload, parent);
                    cursor.advance_fixed(count);
                    out.push(live);
                }
                other => out.push(self.realize_placed(parent, other, cursor)),
            }
            run_exits(exits);
        }
        out
    }

    /// Realize one non-fragment child into `parent`, advancing `cursor`
    /// by the top-level nodes the child contributed (a spliced region
    /// registers its live count instead of a fixed one).
    fn realize_placed(
        &mut self,
        parent: &mut H::Node,
        element: Element,
        cursor: &mut SpliceCursor,
    ) -> LiveNode<H::Node> {
        // Late-bound kind whose handler has not arrived: park it. This is
        // the ONLY place parking happens, because it is the only place
        // that knows the item's parent AND its index within that parent —
        // the two things the eventual drain needs to place the node.
        if let Element::Item { data, .. } = &element {
            let type_id = (**data).type_id();
            if self.registry.get(type_id).is_none() && self.registry.is_deferred(type_id) {
                return self.park_item(parent, element, type_id, cursor);
            }
        }
        match element {
            Element::Item { .. } => {
                let live = self.mount_item(element);
                let LiveNode::Item { node, .. } = &live else {
                    unreachable!("mount_item returns LiveNode::Item")
                };
                self.backend.borrow_mut().insert(parent, node.clone());
                cursor.advance_fixed(1);
                live
            }
            Element::Dyn(spec) => {
                if self.backend.borrow().supports_splice() {
                    // Anchorless: the hole splices its subtree directly
                    // into the real parent at its live base index.
                    let (base, count) = cursor.open_region();
                    let slot = drive_dyn_spliced(
                        self.backend,
                        self.registry,
                        parent.clone(),
                        base,
                        count,
                        spec,
                    );
                    LiveNode::Dyn(DynLive { anchor: None, slot })
                } else {
                    let (anchor, slot) = drive_dyn_anchored(self.backend, self.registry, spec);
                    self.backend.borrow_mut().insert(parent, anchor.clone());
                    cursor.advance_fixed(1);
                    LiveNode::Dyn(DynLive {
                        anchor: Some(anchor),
                        slot,
                    })
                }
            }
            Element::Keyed { items, render } => {
                if self.backend.borrow().supports_splice() {
                    let (base, count) = cursor.open_region();
                    let state = drive_keyed_spliced(
                        self.backend,
                        self.registry,
                        parent.clone(),
                        base,
                        count,
                        items,
                        render,
                    );
                    LiveNode::Keyed(KeyedLive::Spliced { state })
                } else {
                    let (anchor, slot) =
                        drive_keyed_anchored(self.backend, self.registry, items, render);
                    self.backend.borrow_mut().insert(parent, anchor.clone());
                    cursor.advance_fixed(1);
                    LiveNode::Keyed(KeyedLive::Anchored { anchor, slot })
                }
            }
            Element::Fragment(_) => unreachable!("fragments are handled by splice_children"),
            Element::Many { .. } => unreachable!("Many items are handled by splice_children"),
            Element::Owned { .. } => unreachable!("owned wrappers are peeled by unwrap_owned"),
        }
    }

    /// Realize one element with NO parent to splice into (subtree roots:
    /// the app root, keyed rows, detached trees). Items and fragments
    /// realize with their top nodes dangling (the caller attaches them);
    /// Dyn/Keyed take the ANCHORED path even on splice-capable hosts —
    /// a hole needs a stable parent to swap under, and with no parent the
    /// anchor provides it (a `when` at a subtree root always anchors —
    /// only children-list positions splice).
    fn realize_element_detached(&mut self, element: Element) -> LiveNode<H::Node> {
        let (element, exits) = self.unwrap_owned(element);
        let live = self.realize_unwrapped_detached(element);
        run_exits(exits);
        live
    }

    /// [`realize_element_detached`](Self::realize_element_detached) for an
    /// element whose `Owned` wrappers are already peeled.
    fn realize_unwrapped_detached(&mut self, element: Element) -> LiveNode<H::Node> {
        match element {
            Element::Item { .. } => self.mount_item(element),
            Element::Fragment(children) => LiveNode::Fragment(
                children
                    .into_iter()
                    .map(|child| self.realize_element_detached(child))
                    .collect(),
            ),
            Element::Dyn(spec) => {
                let (anchor, slot) = drive_dyn_anchored(self.backend, self.registry, spec);
                LiveNode::Dyn(DynLive {
                    anchor: Some(anchor),
                    slot,
                })
            }
            Element::Keyed { items, render } => {
                let (anchor, slot) =
                    drive_keyed_anchored(self.backend, self.registry, items, render);
                LiveNode::Keyed(KeyedLive::Anchored { anchor, slot })
            }
            // A Many stands for N sibling nodes, so it
            // can only appear inside a children list, never as the root
            // of a subtree.
            Element::Many { .. } => panic!(
                "Element::Many encountered as a standalone subtree root. Many is a \
                 children-list primitive (the static `for` repeat lowering) — it stands \
                 for N sibling nodes, so it must appear inside a parent's children list, \
                 not as a branch/screen/row root. Wrap it in a view."
            ),
            Element::Owned { .. } => unreachable!("owned wrappers are peeled by unwrap_owned"),
        }
    }

    /// Park a late-bound item: reserve its slot in `parent` with a
    /// layout-transparent placeholder, stash the element, and record the
    /// slot with the registry (weakly — see [`DeferredSlot`]).
    ///
    /// The placeholder is what makes the drain non-disruptive: the item
    /// occupies exactly one child index from mount onwards, so every
    /// sibling's index — including a following spliced reactive region's
    /// index — is the same before and after the handler
    /// arrives.
    fn park_item(
        &mut self,
        parent: &mut H::Node,
        element: Element,
        type_id: std::any::TypeId,
        cursor: &mut SpliceCursor,
    ) -> LiveNode<H::Node> {
        let placeholder = self.backend.borrow_mut().create_anchor();
        self.backend
            .borrow_mut()
            .insert(parent, placeholder.clone());
        let base = cursor.base();
        cursor.advance_fixed(1);
        let slot = Rc::new(RefCell::new(DeferredSlot {
            element: Some(element),
            parent: parent.clone(),
            base,
            placeholder: Some(placeholder),
            realized: None,
            nodes: Vec::new(),
            region: crate::region_context::capture(),
        }));
        self.registry.park(type_id, self.backend.clone(), &slot);
        LiveNode::Deferred(DeferredLive { slot })
    }

    /// Mount one `Item` through its registered handler. The handler's
    /// `realize_children_into` calls land in a fresh frame, which becomes
    /// the item's live children.
    fn mount_item(&mut self, element: Element) -> LiveNode<H::Node> {
        // One nesting level of the realize recursion. See `depth` for why
        // the budget is enforced here and nowhere else.
        let _level = depth::enter();
        #[cfg(feature = "ui-overlay")]
        let (tag, rebuild) = match &element {
            Element::Item { tag, rebuild, .. } => (*tag, rebuild.clone()),
            _ => (None, None),
        };
        let Element::Item { data, children, .. } = element else {
            unreachable!("mount_item called on a non-Item")
        };
        let type_id = (*data).type_id();
        let handler = self.registry.get(type_id).unwrap_or_else(|| {
            // A DECLARED-deferred kind reaching mount_item means it is a
            // subtree ROOT (a branch/row/screen/portal root), which the
            // parking model cannot serve: the drain places the real node
            // with `insert_at(parent, node, index)`, and a root has
            // neither. It would also invalidate the top-level node vector
            // its enclosing region caches. Mirrors the `Element::Many`
            // standalone-root rule, and for the same reason.
            if self.registry.is_deferred(type_id) {
                let payload = crate::element::describe_payload(type_id);
                panic!(
                    "runtime-scene: a DEFERRED payload ({payload}) appeared as a subtree root \
                     (a `when`/`switch` branch, a keyed or static-`for` row, a navigator screen, \
                     or portal content). A deferred item is parked with a placeholder at a known \
                     index in a known parent, and the drain splices the real node in at that \
                     index — a subtree root has neither, and its enclosing region caches the \
                     root node handles the drain would invalidate. Wrap it in a view."
                )
            }
            let payload = crate::element::describe_payload(type_id);
            let advice = crate::element::registration_advice(type_id);
            panic!("runtime-scene: no handler registered for item payload {payload} — {advice}")
        });
        let payload: Rc<dyn Any> = Rc::from(data);
        self.frames.push(Vec::new());
        // What a handler provides (a navigator publishing its screen's
        // `ScreenNav`) reaches the children it realizes, not the
        // siblings realized after it.
        let node = runtime_world::context_scope(|| handler(self, payload, children));
        #[cfg(feature = "ui-overlay")]
        let annotation = self.take_annotation();
        let kids = self.frames.pop().expect("handler frame imbalance");

        // Register this node with the overlay, if the macro tagged it.
        // Here and nowhere else: `mount_item` is the one place every
        // mounted node passes through, so a handler that realizes into
        // its own storage — every navigator screen — is covered without
        // knowing anything about the overlay.
        #[cfg(feature = "ui-overlay")]
        let origin = tag.map(|t| {
            let children: Vec<H::Node> =
                kids.iter().flat_map(|k| k.collect_nodes()).collect();
            let origin = Rc::new(crate::live::LiveOrigin {
                tag: t,
                type_id,
                node: node.clone(),
                children: RefCell::new(children),
                retired: std::cell::Cell::new(false),
                rebuild,
                annotation,
                parent: RefCell::new(None),
            });
            crate::live::register(&origin);
            origin
        });

        // Tell each tagged child where it sits. A child cannot know this
        // when it mounts — its parent's node does not exist yet — and a
        // rebuild needs it to put the replacement back in the same
        // place. The index is in BACKEND child order, so a fragment
        // child that contributed several nodes advances it by that many.
        #[cfg(feature = "ui-overlay")]
        {
            let mut index = 0usize;
            for kid in &kids {
                let contributed = kid.collect_nodes().len();
                if let LiveNode::Item { origin: Some(o), .. } = kid {
                    *o.parent.borrow_mut() = Some((node.clone(), index));
                }
                index += contributed;
            }
        }

        LiveNode::Item {
            node,
            children: kids,
            #[cfg(feature = "ui-overlay")]
            origin,
        }
    }
}

// ============================================================================
// Recursion depth budget
// ============================================================================

/// Nesting-depth guard for the realize recursion.
///
/// # The bug this prevents
///
/// `realize` descends a tree by recursion: `mount_item` → the handler →
/// `realize_children_into` → `splice_children` → `realize_placed` →
/// `mount_item`. A deep enough tree exhausts the thread stack. On native
/// that is an abort; on **wasm** it is
/// `RuntimeError: memory access out of bounds` raised inside whatever
/// leaf call happened to need the last few bytes (e.g.
/// `RefCell::borrow_mut` inside `__externref_table_alloc`, which reads
/// like an externref-reentrance bug and is nothing of the sort).
/// `mock-backend`'s `deep_tree_overflow_multi_site` is the `#[ignore]`d
/// reproducer.
///
/// Two guards: a frame-size budget, pinned by
/// `tests::deep_nested_items_realize_within_wasm_stack_budget` on a stack
/// constrained to wasm-ld's 1 MiB default, and an explicit cap, so
/// exceeding it is a NAMED panic pointing at the author's tree instead of
/// an inscrutable trap.
///
/// # Why the cap sits where it does
///
/// [`MAX_DEPTH`] is set from the measured native cost of one level
/// (~1.1 KiB — 1 MiB carries ~900 levels; see the budget test) with a
/// deliberate ~2× margin, so the guard fires *before* the stack does on
/// any host whose frames are within 2× of native. It is not a promise
/// that 511 levels always fit; it is a promise that exceeding 512 always
/// reports itself. Real trees are nowhere near: the deepest screen in
/// this repo's website sits around 18-20 levels.
///
/// # Why `mount_item` and nowhere else
///
/// Every recursive path through the walk passes through an item mount —
/// fragments, `Many` expansions and reactive holes all bottom out in one.
/// Counting there costs one thread-local increment per mounted node and
/// cannot double-count a level. The guard is RAII, so it unwinds
/// correctly through the panic it raises and through any handler panic.
///
/// Driver rebuilds (a `Dyn` swap, a keyed row render) run from
/// `World::flush` on a fresh stack; the counter is naturally zero there
/// because the guards from the mount that created the driver have long
/// since dropped.
mod depth {
    use std::cell::Cell;

    /// Maximum item-nesting depth of a single realize walk. See the
    /// module docs for how the number was chosen.
    pub const MAX_DEPTH: usize = 512;

    runtime_tls::thread_local! {
        static DEPTH: Cell<usize> = const { Cell::new(0) };
    }

    /// RAII depth level. Panics with a named diagnostic when the tree
    /// nests past [`MAX_DEPTH`].
    pub struct Level;

    pub fn enter() -> Level {
        let next = DEPTH.with(|d| {
            let n = d.get() + 1;
            d.set(n);
            n
        });
        if next > MAX_DEPTH {
            // Unwind the counter before panicking: the `Level` for THIS
            // frame is never constructed, so nothing else will.
            DEPTH.with(|d| d.set(d.get() - 1));
            panic!(
                "runtime-scene: element tree nests more than {MAX_DEPTH} levels deep. \
                 realize() descends by recursion, so a tree this deep would overflow the \
                 thread stack — on wasm that surfaces as an opaque \
                 `memory access out of bounds` trap rather than this message. \
                 This is almost always an accidentally unbounded recursion in a component \
                 body (a component that renders itself with no base case), not a real \
                 layout: the deepest hand-authored screens run well under 30 levels."
            );
        }
        Level
    }

    impl Drop for Level {
        fn drop(&mut self) {
            // `try_with`: a realize can be unwinding during thread
            // teardown, after this TLS has been destroyed.
            let _ = DEPTH.try_with(|d| d.set(d.get().saturating_sub(1)));
        }
    }

    /// Current depth — test-only observability.
    #[cfg(test)]
    pub fn current() -> usize {
        DEPTH.with(|d| d.get())
    }
}

pub use depth::MAX_DEPTH;

/// Leave the realize hooks [`MountCx::unwrap_owned`] entered, innermost
/// first — the mirror of their outermost-first enter order.
fn run_exits(exits: Vec<Box<dyn FnOnce()>>) {
    for exit in exits.into_iter().rev() {
        exit();
    }
}

/// Current realize nesting depth — test-only observability for the RAII
/// unwind invariant (see [`depth`]).
#[cfg(test)]
pub(crate) fn depth_for_test() -> usize {
    depth::current()
}

/// Realize an element tree against a backend + registry. Must run with the
/// owning [`World`](runtime_world::World) ambient (inside `enter`, or
/// inside one of its effects). The walk runs UNTRACKED — a mount is a
/// snapshot; reactive regions subscribe through their own driver effects
/// (whose bodies re-enable tracking, per the kernel's nested-effect rule).
///
/// A fragment root has no parent to splice into, so it nests under an anchor:
/// every caller attaches one node, and the children lay out as that node's
/// parent's own.
pub fn realize<H: Host>(
    backend: &Rc<RefCell<H>>,
    registry: &Rc<Registry<H>>,
    element: Element,
) -> Realized<H::Node> {
    let element = single_root(element, anchored_fragment);
    build_realized(
        backend,
        registry,
        move || element,
        false,
        |cx, element| cx.realize_element_detached(element),
    )
}

/// Shared (re-)realization wrapper: runs the element PRODUCER and then the
/// mount walk inside one `collect_owned` scope, then folds absorbed
/// component scopes into the collector's `Owned`.
///
/// Two invariants live here:
///
/// - EVERY realization — mount, driver rebuild, keyed row — goes through
///   this collector: driver effects re-run from `World::flush` with no
///   active collector, and signals/effects created there would otherwise
///   be world-root-owned and leak until world drop.
/// - The PRODUCER (a branch builder, a row `render`) runs INSIDE the
///   collector too — element construction belongs to the subtree's scope.
///   An effect a builder creates (probe cleanup, component effect) must
///   die with the subtree, not with the world.
/// - The walk (and an untracked producer) runs
///   [`unanchored`](runtime_world::unanchored): a mount is not an effect
///   run, even when a driver effect is what triggered it. Otherwise every
///   teardown a handler or builder registers through the effect-anchored
///   hooks (`on_cleanup`, `on_scope_drop`, the `*_scoped` timers, a
///   resource's private scope) would bind to that driver and fire on its
///   next re-run — for a subtree the driver does not own and may not be
///   tearing down at all (a navigator screen, a surviving keyed row).
///
/// `produce_tracked` selects the tracking split: a Plain Dyn
/// closure runs tracked (its reads ARE the deps), while
/// guarded builds and keyed row renders run untracked (only the
/// select/enumeration reads are deps). The mount walk itself is always
/// untracked; nested reactive constructs subscribe through their own
/// driver effects (the kernel's nested-effect tracking rule).
fn build_realized<'a, H: Host>(
    backend: &'a Rc<RefCell<H>>,
    registry: &'a Rc<Registry<H>>,
    produce: impl FnOnce() -> Element,
    produce_tracked: bool,
    mount: impl FnOnce(&mut MountCx<'a, H>, Element) -> LiveNode<H::Node>,
) -> Realized<H::Node> {
    // Late-registration drain (see `crate::late`). BEFORE the collector,
    // so a parked item that realizes here gets its OWN `Owned` scope
    // rather than being adopted by whichever subtree happened to be
    // realizing when its chunk landed. UNTRACKED, so a registration
    // closure that reads a signal cannot add a dependency to an enclosing
    // driver effect. The guard keeps the empty case (every app that never
    // defers, every realization after the chunks have loaded) at one
    // thread-local read.
    if crate::late::has_pending_registrations() {
        untrack(|| crate::late::drain_registrations(registry));
    }
    // A realization happens somewhere in a tree: inside the context frame
    // it was called from (a region's, an effect's), or at the root of a
    // new one. See `runtime_world::provide`.
    let _tree = runtime_world::ContextFrame::tree().install();
    let ((root, absorbed), mut owned) = collect_owned(|| {
        let element = if produce_tracked {
            produce()
        } else {
            // An untracked producer is a build, not an effect body: its
            // teardowns belong to this collector, not to whichever driver
            // effect is running (`unanchored`). A TRACKED producer is the
            // opposite case by definition — a plain `Dyn` closure's reads
            // ARE the driver's dependency set, and `unanchored` would hide
            // the effect the tracked-read path records against.
            untrack(|| unanchored(produce))
        };
        untrack(|| {
            unanchored(|| {
                let mut cx = MountCx {
                    backend,
                    registry,
                    frames: Vec::new(),
                    absorbed: Vec::new(),
                    #[cfg(feature = "ui-overlay")]
                    annotations: Vec::new(),
                };
                let root = mount(&mut cx, element);
                (root, cx.absorbed)
            })
        })
    });
    for scope in absorbed {
        owned.merge(scope);
    }
    Realized { root, owned }
}

/// Realize a subtree detached, returning its top-level nodes alongside.
/// `produce` runs inside the subtree's collector (untracked).
fn build_detached<H: Host>(
    backend: &Rc<RefCell<H>>,
    registry: &Rc<Registry<H>>,
    produce: impl FnOnce() -> Element,
) -> (Vec<H::Node>, Realized<H::Node>) {
    let realized = build_realized(backend, registry, produce, false, |cx, element| {
        cx.realize_element_detached(element)
    });
    let nodes = realized.collect_nodes();
    (nodes, realized)
}

/// Realize a subtree INTO an anchor (append via the child-splice loop, so
/// plain `insert` for items and correct nesting for reactive content).
fn build_into_anchor<H: Host>(
    backend: &Rc<RefCell<H>>,
    registry: &Rc<Registry<H>>,
    anchor: &H::Node,
    produce: impl FnOnce() -> Element,
    produce_tracked: bool,
) -> Realized<H::Node> {
    build_realized(backend, registry, produce, produce_tracked, |cx, element| {
        let mut anchor_mut = anchor.clone();
        let mut cursor = SpliceCursor::new();
        let mut nodes = cx.splice_children(&mut anchor_mut, vec![element], &mut cursor);
        if nodes.len() == 1 {
            nodes.pop().expect("len checked")
        } else {
            LiveNode::Fragment(nodes)
        }
    })
}

// ============================================================================
// Dyn drivers
// ============================================================================

/// A swapped-out Dyn subtree, handed to a [`RetireHook`] with its nodes
/// STILL ATTACHED to `parent`. The hook owns the rest of the teardown:
/// play the exit animation on `nodes`, then `remove_child(parent, node)`
/// each and drop `realized` (in that order — the spliced dispose rule:
/// nodes leave the tree before the scope frees, so a reactive effect in
/// the old subtree can never fire against a half-detached node).
///
/// `parent` is the driver's anchor on the anchored path and the real
/// parent on the spliced path — either way it is exactly the node the
/// retired `nodes` are children of.
pub struct Retired<N> {
    pub realized: Realized<N>,
    pub parent: N,
    pub nodes: Vec<N>,
}

/// The anchored Dyn driver. Creates the anchor, then an effect that
/// on every (non-deduped) fire: drops the old subtree's scope FIRST, then
/// `clear_children(anchor)`, then builds + inserts the new subtree under
/// the anchor.
///
/// A VIRGIN anchor is not cleared: clearing the freshly created,
/// still-empty anchor on the first fire would be a pure no-op op.
/// (scene-parity's README lists this as divergence #2; its harness
/// normalizes the pattern out of the anchored goldens.)
fn drive_dyn_anchored<H: Host>(
    backend: &Rc<RefCell<H>>,
    registry: &Rc<Registry<H>>,
    spec: DynSpec,
) -> (H::Node, Rc<RefCell<DynSlot<H::Node>>>) {
    let anchor = backend.borrow_mut().create_anchor();
    let slot: Rc<RefCell<DynSlot<H::Node>>> = Rc::new(RefCell::new(DynSlot {
        realized: None,
        nodes: Vec::new(),
    }));

    let backend = backend.clone();
    let registry = registry.clone();
    let anchor_e = anchor.clone();
    let slot_e = slot.clone();
    let DynSpec { kind, mut retire } = spec;
    // Captured NOW, while the mount's ambient state is intact; every
    // later run realizes inside it (see `region_context`).
    let region = crate::region_context::capture();
    // Whether this region is still mounted, for the code it builds (see
    // `exit::enclosing_region`). Cleared with the scope that owns it.
    let alive = crate::exit::RegionAlive::new();
    // Exit holds (see `crate::exit`): what the mounted subtree asked for,
    // and the swapped-out subtrees still attached while they animate away.
    // Owned by the driver effect, so destroying the region drops both.
    let mut exits: Vec<crate::exit::ExitRequest> = Vec::new();
    let mut held = crate::exit::Held::default();

    // The driver effect registers into the ambient collector (the
    // enclosing Realized's Owned) — dropping that Realized retires the
    // hole itself. It fires once synchronously here, mounting the initial
    // subtree into the anchor BEFORE the caller inserts the anchor.
    let _driver = effect(move || {
        // Guarded holes decide BEFORE any teardown: an unchanged guard
        // value means the mounted subtree is already correct — zero
        // structural ops (when_dedup_extra_signal). The decision read is
        // tracked; it is this effect's dependency set.
        if let DynKind::Guarded { changed, .. } = &kind {
            if !changed() {
                return;
            }
        }
        // ANCHORED DISPOSE ORDER (dispose_order_when.anchored.golden):
        // scope drop FIRST — cleanup markers land BEFORE clear_children.
        // The Realized is taken OUT of the slot before dropping so the old
        // subtree's cleanups can never observe a held slot borrow (the
        // assignment-into-borrowed-slot hazard).
        let old = slot_e.borrow_mut().realized.take();
        if let Some(old) = old {
            // Collected BEFORE the branch: the `None` arm needs them to
            // tell the host what it is about to discard, and `old` is
            // moved either way.
            let old_nodes = old.collect_nodes();
            match retire.as_mut() {
                // Retire-owned teardown: nodes stay attached (no
                // clear_children) while the hook plays the exit
                // animation; the hook detaches + drops (see `Retired`).
                // The release is the hook's to make when it finally drops
                // them, not ours — they are still live until then.
                Some(hook) => {
                    hook(Box::new(Retired {
                        realized: old,
                        parent: anchor_e.clone(),
                        nodes: old_nodes,
                    }));
                }
                None => match crate::exit::begin(std::mem::take(&mut exits)) {
                    // The subtree asked to be held: its exit has started.
                    // Nodes stay attached and the scope alive for the hold;
                    // then the same order the spliced teardown uses
                    // (detach, drop the scope, release).
                    Some((ms, defer)) => {
                        let (b, anchor) = (backend.clone(), anchor_e.clone());
                        held.hold(ms, &defer, move || {
                            {
                                let mut host = b.borrow_mut();
                                for node in &old_nodes {
                                    host.remove_child(&anchor, node);
                                }
                            }
                            runtime_world::teardown(|| drop(old));
                            release_discarded(&b, &old_nodes);
                        });
                    }
                    None => {
                        // One teardown: a reply still owed to a control in
                        // the old subtree may keep its signals allocated
                        // (`runtime_world::retain_teardown`). Every swap
                        // drop below does the same.
                        runtime_world::teardown(|| drop(old));
                        release_discarded(&backend, &old_nodes);
                        let mut host = backend.borrow_mut();
                        if held.any() {
                            // An earlier subtree is still held under this
                            // anchor: clearing it would cut its exit short.
                            for node in &old_nodes {
                                host.remove_child(&anchor_e, node);
                            }
                        } else {
                            host.clear_children(&anchor_e);
                        }
                    }
                },
            }
        }
        let (realized, requested) = crate::exit::collecting(&alive, || {
            region.enter(|| match &kind {
                // Plain: the closure runs TRACKED inside the fresh scope —
                // its reads are the rebuild deps.
                DynKind::Plain(f) => build_into_anchor(&backend, &registry, &anchor_e, || f(), true),
                // Guarded: the build runs UNTRACKED inside the fresh scope —
                // only the select's reads are deps.
                DynKind::Guarded { build, .. } => {
                    build_into_anchor(&backend, &registry, &anchor_e, || build(), false)
                }
            })
        });
        exits = requested;
        slot_e.borrow_mut().realized = Some(realized);
    });

    (anchor, slot)
}

/// Tell the host that `nodes` — and everything beneath them — are being
/// DISCARDED, not merely detached, so it can free whatever it keeps per
/// node.
///
/// The host cannot infer this from the structural ops. `clear_children`
/// and `remove_child` both mean "detach", and detach is also how a
/// retained subtree gets parked: the navigator's `LazyPersistent` screens
/// come back on the SAME nodes, so a host that freed on detach would
/// leave them with nothing to return to. The layer that owns the
/// lifetime has to say so, and that is here — the points where a
/// `Realized` is dropped for good.
///
/// A backend that keeps nothing per node outside the node itself (SSR)
/// inherits the trait's no-op and pays nothing. It matters for a host
/// with state a discarded node cannot free on its own: `backend-ios`
/// holds a strong `Retained<UIView>` plus a Taffy node per view in a side
/// registry, and `backend-web` has listener closures holding a handle to
/// their own element. Without this the discarded subtree lived forever on
/// both.
///
/// Call it while the subtree is still assembled; a host that walks its
/// own children to find what to free needs them there.
fn release_discarded<H: Host>(backend: &Rc<RefCell<H>>, nodes: &[H::Node]) {
    if nodes.is_empty() {
        return;
    }
    let mut b = backend.borrow_mut();
    for node in nodes {
        b.release_subtree(node);
    }
}

/// The spliced Dyn driver. No anchor: the subtree's top nodes splice
/// directly into the real parent at `base`, resolved on every swap (see
/// [`SpliceLedger`]), and the region publishes its live node count
/// through `count` so later regions in the parent resolve theirs.
///
/// A retire-owned swap leaves the old nodes attached (after the new ones)
/// until the hook detaches them, and the published count does NOT include
/// them: the scene cannot see when the hook detaches. That is exact for
/// the one retire user, presence, whose hole is the only child of its
/// placeholder — there is no later sibling to misplace.
fn drive_dyn_spliced<H: Host>(
    backend: &Rc<RefCell<H>>,
    registry: &Rc<Registry<H>>,
    parent: H::Node,
    base: SpliceBase,
    count: SpliceCount,
    spec: DynSpec,
) -> Rc<RefCell<DynSlot<H::Node>>> {
    let slot: Rc<RefCell<DynSlot<H::Node>>> = Rc::new(RefCell::new(DynSlot {
        realized: None,
        nodes: Vec::new(),
    }));

    let backend = backend.clone();
    let registry = registry.clone();
    let slot_e = slot.clone();
    let DynSpec { kind, mut retire } = spec;
    // See `drive_dyn_anchored`.
    let region = crate::region_context::capture();
    let alive = crate::exit::RegionAlive::new();
    // Exit holds, as in `drive_dyn_anchored`. Held nodes stay in the parent
    // AFTER the region's current ones (new content splices in at `base`,
    // ahead of them), so the count this region publishes is
    // `current + held` until each held subtree detaches — a later region
    // in the same parent then still resolves its own start exactly.
    let mut exits: Vec<crate::exit::ExitRequest> = Vec::new();
    let mut held = crate::exit::Held::default();
    let count = Rc::new(count);
    let current_len = Rc::new(std::cell::Cell::new(0usize));
    let held_len = Rc::new(std::cell::Cell::new(0usize));

    let _driver = effect(move || {
        if let DynKind::Guarded { changed, .. } = &kind {
            if !changed() {
                return; // guard unchanged: zero structural ops
            }
        }
        // SPLICED DISPOSE ORDER (dispose_order_when.spliced.golden):
        // remove the old node(s) from the parent FIRST, THEN drop the old
        // scope — cleanup markers land AFTER remove_child. A reactive
        // effect in the old subtree must never fire against a
        // half-detached node.
        let (old_nodes, old_realized) = {
            let mut s = slot_e.borrow_mut();
            (std::mem::take(&mut s.nodes), s.realized.take())
            // borrow released here, before any teardown runs
        };
        if let Some(old) = old_realized {
            match retire.as_mut() {
                // Retire-owned teardown: skip the eager remove_child —
                // an exit animation on a detached node is invisible.
                // The hook removes the nodes and drops the scope when
                // its animation window closes (see `Retired`).
                Some(hook) => {
                    hook(Box::new(Retired {
                        realized: old,
                        parent: parent.clone(),
                        nodes: old_nodes,
                    }));
                }
                None => match crate::exit::begin(std::mem::take(&mut exits)) {
                    // The subtree asked to be held: its exit has started.
                    Some((ms, defer)) => {
                        held_len.set(held_len.get() + old_nodes.len());
                        current_len.set(0);
                        count.set(held_len.get());
                        let (b, p) = (backend.clone(), parent.clone());
                        let (count, current_len, held_len) =
                            (count.clone(), current_len.clone(), held_len.clone());
                        held.hold(ms, &defer, move || {
                            {
                                let mut host = b.borrow_mut();
                                for node in &old_nodes {
                                    host.remove_child(&p, node);
                                }
                            }
                            // Publish before the scope drop runs arbitrary
                            // cleanups, as the immediate path does.
                            held_len.set(held_len.get() - old_nodes.len());
                            count.set(current_len.get() + held_len.get());
                            runtime_world::teardown(|| drop(old));
                            release_discarded(&b, &old_nodes);
                        });
                    }
                    None => {
                        {
                            let mut b = backend.borrow_mut();
                            for node in &old_nodes {
                                b.remove_child(&parent, node);
                            }
                        }
                        // The parent no longer holds them: publish before
                        // the scope drop runs arbitrary cleanups.
                        current_len.set(0);
                        count.set(held_len.get());
                        runtime_world::teardown(|| drop(old));
                        release_discarded(&backend, &old_nodes);
                    }
                },
            }
        }
        // Build detached, then splice every top node at the region's
        // CURRENT start — resolved now, so an earlier sibling region that
        // grew or shrank since mount is accounted for.
        let ((nodes, realized), requested) = crate::exit::collecting(&alive, || {
            region.enter(|| match &kind {
                DynKind::Plain(f) => {
                    // Tracked producer — see build_realized's tracking split.
                    let realized =
                        build_realized(&backend, &registry, || f(), true, |cx, element| {
                            cx.realize_element_detached(element)
                        });
                    let nodes = realized.collect_nodes();
                    (nodes, realized)
                }
                DynKind::Guarded { build, .. } => build_detached(&backend, &registry, || build()),
            })
        });
        exits = requested;
        {
            let base_index = base.index();
            let mut b = backend.borrow_mut();
            let mut p = parent.clone();
            for (i, node) in nodes.iter().enumerate() {
                b.insert_at(&mut p, node.clone(), base_index + i);
            }
        }
        current_len.set(nodes.len());
        count.set(nodes.len() + held_len.get());
        let mut s = slot_e.borrow_mut();
        s.nodes = nodes;
        s.realized = Some(realized);
    });

    // The effect ran once synchronously above, so the region's initial
    // count is already published for the siblings that follow.
    slot
}

// ============================================================================
// Keyed drivers
// ============================================================================

type KeyedItems = Box<dyn Fn() -> Vec<(Key, Box<dyn Any>)>>;
type KeyedRender = Box<dyn Fn(Box<dyn Any>) -> Element>;

/// Panics on a key that appears twice in `items`: keys must be unique
/// within a list, or row identity is ambiguous. Both keyed drivers run it
/// first, before any row renders or any node moves, so the panic leaves
/// the mounted rows and the parent as they were, and a host without
/// splice support rejects the same lists a splicing host does.
fn assert_unique_keys(items: &[(Key, Box<dyn Any>)]) {
    let mut seen: HashSet<&Key> = HashSet::with_capacity(items.len());
    for (key, _) in items {
        if !seen.insert(key) {
            panic!("keyed list: duplicate key {key:?} — every item needs a unique key");
        }
    }
}

/// The spliced Keyed driver — the 4-pass keyed reconciler. Rows splice at `base`,
/// resolved on every pass, and the list publishes its live node count
/// through `count` (see [`SpliceLedger`]).
fn drive_keyed_spliced<H: Host>(
    backend: &Rc<RefCell<H>>,
    registry: &Rc<Registry<H>>,
    parent: H::Node,
    base: SpliceBase,
    count: SpliceCount,
    items: KeyedItems,
    render: KeyedRender,
) -> Rc<RefCell<KeyedState<H::Node>>> {
    let state = Rc::new(RefCell::new(KeyedState { rows: Vec::new() }));

    let backend = backend.clone();
    let registry = registry.clone();
    let state_e = state.clone();
    // See `drive_dyn_anchored`.
    let region = crate::region_context::capture();

    let _driver = effect(move || {
        // TRACKED: enumerating the items is the rebuild dependency set.
        let new_items = items();
        region.enter(|| {
            reconcile(
                &backend, &registry, &parent, &base, &count, new_items, &render, &state_e,
            )
        });
    });

    state
}

/// One keyed reconcile pass.
fn reconcile<H: Host>(
    backend: &Rc<RefCell<H>>,
    registry: &Rc<Registry<H>>,
    parent: &H::Node,
    base: &SpliceBase,
    count: &SpliceCount,
    items: Vec<(Key, Box<dyn Any>)>,
    render: &KeyedRender,
    state: &Rc<RefCell<KeyedState<H::Node>>>,
) {
    // Before anything renders or moves.
    assert_unique_keys(&items);
    // Take the mounted rows OUT of the shared state so no borrow is held
    // across user code (row renders re-enter the reactive system, and row
    // teardown runs arbitrary cleanups).
    let old_rows = std::mem::take(&mut state.borrow_mut().rows);
    let old_len = old_rows.len();
    // Each new item's position in the old order, one hash lookup apiece.
    let found: Vec<Option<usize>> = {
        let old_index: HashMap<&Key, usize> =
            old_rows.iter().enumerate().map(|(i, row)| (&row.key, i)).collect();
        items.iter().map(|(key, _)| old_index.get(key).copied()).collect()
    };
    let mut old_slots: Vec<Option<KeyedEntry<H::Node>>> = old_rows.into_iter().map(Some).collect();

    // PASS A — walk the new order. A kept key carries its entry over
    // untouched (scope + nodes; `render` is NOT called again, so row-local
    // state survives) along with its old position. A new key realizes
    // fresh, detached, in its own collect_owned.
    let mut new_rows: Vec<(KeyedEntry<H::Node>, Option<usize>)> = Vec::with_capacity(items.len());
    for ((key, data), old) in items.into_iter().zip(found) {
        match old {
            Some(i) => {
                let entry = old_slots[i].take().expect("keys are unique: each old row is kept once");
                drop(data); // kept row: the fresh payload is never rendered
                new_rows.push((entry, Some(i)));
            }
            None => {
                // The row renders inside its OWN collector (untracked), so
                // row-local signals/effects die with the row, independently
                // of siblings.
                let (nodes, realized) = build_detached(backend, registry, || render(data));
                new_rows.push((
                    KeyedEntry {
                        key,
                        realized,
                        nodes,
                    },
                    None,
                ));
            }
        }
    }

    // PASS B — leftover old slots are removed keys: unmount them. Nodes
    // out FIRST, then the scope drops (dispose_order_each.spliced.golden —
    // a reactive effect in the row can't fire against a half-detached
    // node). Surviving rows are untouched.
    // The live count tracks the parent through the pass: it starts as
    // every old row's nodes, and drops as removed rows leave, BEFORE their
    // cleanups run (a cleanup that touches a sibling region must see the
    // parent as it really is).
    let mut live: usize = old_slots
        .iter()
        .flatten()
        .map(|e| e.nodes.len())
        .sum::<usize>()
        + new_rows
            .iter()
            .filter(|(_, old)| old.is_some())
            .map(|(e, _)| e.nodes.len())
            .sum::<usize>();
    for slot in old_slots.iter_mut() {
        if let Some(entry) = slot.take() {
            {
                let mut b = backend.borrow_mut();
                for node in &entry.nodes {
                    b.remove_child(parent, node);
                }
            }
            live -= entry.nodes.len();
            count.set(live);
            drop(entry.realized); // row cleanups fire here
            // Discarded for good, not parked: tell the host, in the same
            // order as the spliced Dyn swap (detach, scope drop, release).
            // Without it a host with a per-node side registry (iOS: a
            // strong UIView + a Taffy node per view) kept every removed
            // row forever.
            release_discarded(backend, &entry.nodes);
        }
    }

    // PASS C — place rows into the new order. Resolved AFTER pass B and
    // the row renders: the list's start in the parent right now, including
    // any earlier sibling region that changed its node count since this
    // list mounted.
    place_rows(backend, parent, base.index(), &new_rows, old_len);
    count.set(new_rows.iter().map(|(e, _)| e.nodes.len()).sum());

    // PASS D — publish the new ordering.
    state.borrow_mut().rows = new_rows.into_iter().map(|(entry, _)| entry).collect();
}

/// Pass C of [`reconcile`]: put `rows` into the parent in order, from
/// index `base`. Each row carries its old position (`None` for a new
/// row). The kept rows still sit in their old relative order, contiguous
/// from `base` now that removed rows are gone; new rows are not attached.
///
/// `insert_at` inserts a new node and MOVES a mounted one, with DOM
/// `insertBefore` semantics: the reference is the sibling at the index
/// BEFORE the move. The kept rows whose old positions form one longest
/// increasing run stay where they are and are never touched. Every other
/// kept row moves, and every new row inserts, directly after the row
/// before it in the new order, so new rows attach in list order. With no
/// reorder that run is every kept row: a mid-list insert emits exactly
/// one insert_at and existing rows are never touched
/// (each_insert_middle_survivors.spliced.golden — focus/IME preservation
/// depends on this). Rotating one row of a long list is one move, up or
/// down.
///
/// A row that moves is never already in its place: it would then extend
/// the run, which is longest. So no `insert_at` here names a node as its
/// own reference.
fn place_rows<H: Host>(
    backend: &Rc<RefCell<H>>,
    parent: &H::Node,
    base: usize,
    rows: &[(KeyedEntry<H::Node>, Option<usize>)],
    old_len: usize,
) {
    let kept: Vec<usize> = rows.iter().filter_map(|(_, old)| *old).collect();
    let stays = longest_increasing(&kept);
    // By old position: the node count of a kept row that moves and has not
    // moved yet; 0 for every other row.
    let mut waiting = vec![0usize; old_len];
    let mut flags = stays.iter();
    for (entry, old) in rows {
        if let Some(o) = *old {
            if !*flags.next().expect("one flag per kept row") {
                waiting[o] = entry.nodes.len();
            }
        }
    }
    let mut b = backend.borrow_mut();
    let mut p = parent.clone();
    // The slot the next row goes in is `base + placed + behind`: the nodes
    // of the rows placed so far, plus the waiting rows that still sit
    // before the last stay (those older than it). Old positions below
    // `scanned` are counted into `behind` already.
    let (mut placed, mut behind, mut scanned) = (0usize, 0usize, 0usize);
    let mut stays = stays.into_iter();
    for (entry, old) in rows {
        let slot = base + placed + behind;
        let stay = old.map(|_| stays.next().expect("one flag per kept row"));
        match (*old, stay) {
            (Some(o), Some(true)) => {
                // Already in place. The waiting rows between the last stay
                // and this one are now behind the slot.
                behind += waiting[scanned..o].iter().sum::<usize>();
                scanned = o + 1;
            }
            (Some(o), _) if o < scanned => {
                // Sits before the slot, so it moves toward the end: each
                // node goes before the sibling now at `slot`, which stays at
                // `slot` as the row's nodes come out from ahead of it.
                for node in &entry.nodes {
                    b.insert_at(&mut p, node.clone(), slot);
                }
                behind -= waiting[o];
                waiting[o] = 0;
            }
            _ => {
                // A new row, or a kept one after the slot (moving toward
                // the start): node `i` lands at `slot + i`.
                for (i, node) in entry.nodes.iter().enumerate() {
                    b.insert_at(&mut p, node.clone(), slot + i);
                }
                if let Some(o) = *old {
                    waiting[o] = 0;
                }
            }
        }
        placed += entry.nodes.len();
    }
}

/// One longest strictly increasing subsequence of `seq`, as a flag per
/// element. Patience sorting, O(n log n); an already increasing `seq` (no
/// reorder, the common case) is all flags set, in O(n).
fn longest_increasing(seq: &[usize]) -> Vec<bool> {
    if seq.windows(2).all(|w| w[0] < w[1]) {
        return vec![true; seq.len()];
    }
    // `tails[k]`: the element ending the smallest-ending increasing run of
    // length k + 1 seen so far; `prev[i]`: the element before `i` in the
    // run `i` ends.
    let mut tails: Vec<usize> = Vec::new();
    let mut prev: Vec<Option<usize>> = vec![None; seq.len()];
    for (i, &v) in seq.iter().enumerate() {
        let at = tails.partition_point(|&t| seq[t] < v);
        if at > 0 {
            prev[i] = Some(tails[at - 1]);
        }
        if at == tails.len() {
            tails.push(i);
        } else {
            tails[at] = i;
        }
    }
    let mut keep = vec![false; seq.len()];
    let mut at = tails.last().copied();
    while let Some(i) = at {
        keep[i] = true;
        at = prev[i];
    }
    keep
}

/// The anchored Keyed fallback for hosts without splice support: a FULL rebuild on every items change. Drop the entire previous
/// list scope first, clear the anchor, rebuild every row fresh (per-row
/// state is lost — pinned as the fallback's contract by
/// `each_append.anchored.golden`; preserving it requires splice support).
/// Same virgin-anchor rule as the anchored Dyn driver.
fn drive_keyed_anchored<H: Host>(
    backend: &Rc<RefCell<H>>,
    registry: &Rc<Registry<H>>,
    items: KeyedItems,
    render: KeyedRender,
) -> (H::Node, Rc<RefCell<Option<Realized<H::Node>>>>) {
    let anchor = backend.borrow_mut().create_anchor();
    let slot: Rc<RefCell<Option<Realized<H::Node>>>> = Rc::new(RefCell::new(None));

    let backend = backend.clone();
    let registry = registry.clone();
    let anchor_e = anchor.clone();
    let slot_e = slot.clone();
    // See `drive_dyn_anchored`.
    let region = crate::region_context::capture();

    let _driver = effect(move || {
        let new_items = items(); // TRACKED
        // Before the old rows go (see `assert_unique_keys`).
        assert_unique_keys(&new_items);
        // Anchored dispose order, list-wide: all row scopes drop first,
        // then the anchor clears (mirrors the anchored Dyn swap).
        let old = slot_e.borrow_mut().take();
        if let Some(old) = old {
            let old_nodes = old.collect_nodes();
            drop(old);
            release_discarded(&backend, &old_nodes);
            backend.borrow_mut().clear_children(&anchor_e);
        }
        // Rebuild every row into the anchor through the child-splice loop
        // (plain inserts, fragments flattened, nested regions recurse) —
        // ONE scope for the whole list. Renders run untracked inside that
        // scope; the fragment wrapper splices flat, so the op order is
        // "build all elements, then insert them".
        let realized = region.enter(|| {
            build_into_anchor(
                &backend,
                &registry,
                &anchor_e,
                || {
                    Element::Fragment(
                        new_items
                            .into_iter()
                            .map(|(_key, data)| render(data))
                            .collect(),
                    )
                },
                false,
            )
        });
        *slot_e.borrow_mut() = Some(realized);
    });

    (anchor, slot)
}

// ============================================================================
// Overlay: reaching a mounted instance by tag
// ============================================================================

/// Visit every mounted item that a given `ui!` site built, innermost
/// last, handing the visitor its node index, payload type and the live
/// subtree.
///
/// This is the LIVE half of the overlay's addressing. The `Element`
/// applier changes what the next build of a site produces; this reaches
/// the instances already on screen, so a saved edit shows up without
/// waiting for something to re-render.
///
/// One (site, node) pair can match SEVERAL live nodes — every row of a
/// `for` builds the same node of the same site — so the visitor is
/// called once per match rather than returning "the" node.
///
/// Regions (`Dyn`, `Keyed`, `Deferred`) are walked THROUGH: their
/// contents are live items like any other, and a patch to a node inside
/// a reactive branch must reach the branch that is currently mounted.
#[cfg(feature = "ui-overlay")]
pub fn visit_tagged<N: Clone>(
    root: &mut LiveNode<N>,
    site: u64,
    f: &mut impl FnMut(&crate::element::NodeTag, std::any::TypeId, &mut LiveNode<N>),
) {
    match root {
        LiveNode::Item { origin, .. } => {
            if let Some((tag, type_id)) = origin.as_ref().map(|o| (o.tag, o.type_id)) {
                if tag.site == site {
                    f(&tag, type_id, root);
                }
            }
            // Re-borrow: the visitor may have replaced the child list.
            if let LiveNode::Item { children, .. } = root {
                for child in children.iter_mut() {
                    visit_tagged(child, site, f);
                }
            }
        }
        LiveNode::Fragment(children) => {
            for child in children.iter_mut() {
                visit_tagged(child, site, f);
            }
        }
        // Regions are walked THROUGH. A patch to a node inside a
        // reactive branch has to reach the branch that is currently
        // mounted, and a keyed row's subtree is live items like any
        // other. Each region's contents live behind its own `RefCell`,
        // so the walk borrows for exactly the recursion and never holds
        // one across a rebuild.
        LiveNode::Dyn(region) => {
            if let Some(realized) = region.slot.borrow_mut().realized.as_mut() {
                visit_tagged(&mut realized.root, site, f);
            }
        }
        LiveNode::Deferred(region) => {
            if let Some(realized) = region.slot.borrow_mut().realized.as_mut() {
                visit_tagged(&mut realized.root, site, f);
            }
        }
        LiveNode::Keyed(KeyedLive::Anchored { slot, .. }) => {
            if let Some(realized) = slot.borrow_mut().as_mut() {
                visit_tagged(&mut realized.root, site, f);
            }
        }
        LiveNode::Keyed(KeyedLive::Spliced { state }) => {
            for row in state.borrow_mut().rows.iter_mut() {
                visit_tagged(&mut row.realized.root, site, f);
            }
        }
    }
}
