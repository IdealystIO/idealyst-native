//! The [`Host`] trait — the entire structural seam between the scene and a
//! platform.
//!
//! Everything else a platform does (creating primitives, props, styling,
//! events) goes through [`Registry`](crate::Registry) handlers, which
//! receive the full backend via [`MountCx`](crate::MountCx) — the scene
//! itself only ever needs these structural operations.

/// The structural operations the scene's drivers emit. One impl per
/// backend; the parity recorder in `scene-parity` is the reference for the
/// exact op semantics the goldens pin.
pub trait Host: 'static {
    /// The platform's real node handle. `Clone` is required because
    /// structural regions retain node handles across effect fires (a
    /// spliced region must `remove_child` the exact nodes it inserted).
    type Node: Clone + 'static;

    /// Append `child` as `parent`'s last child.
    fn insert(&mut self, parent: &mut Self::Node, child: Self::Node);

    /// Append many children at once (batched insertion — a
    /// `DocumentFragment` on web). Default: per-child [`insert`](Self::insert).
    /// The scene's own drivers never call it; many-handlers (the static
    /// list fast path) attach their rows with it.
    fn insert_many(&mut self, parent: &mut Self::Node, children: Vec<Self::Node>) {
        for child in children {
            self.insert(parent, child);
        }
    }

    /// Insert `child` at `index` among `parent`'s children. For an
    /// ALREADY-mounted child this is a move with DOM `insertBefore`
    /// semantics: the child lands before the sibling that sits at `index`
    /// BEFORE the move, so moving a child toward the end takes the index
    /// of the sibling it should precede, counted with the child still in
    /// place. An `index` at or past the end appends, and a child placed
    /// before itself stays put. The keyed reconciler relies on all three
    /// for reorders, which move rows in both directions.
    /// A move keeps the state of the moved subtree: keyboard focus inside
    /// it stays where it was (a list reordered from the keyboard keeps
    /// its focused row focused), as do scroll offsets.
    fn insert_at(&mut self, parent: &mut Self::Node, child: Self::Node, index: usize);

    /// Detach `child` from `parent`, leaving siblings untouched.
    fn remove_child(&mut self, parent: &Self::Node, child: &Self::Node);

    /// Detach ALL of `node`'s children (the anchored swap primitive).
    fn clear_children(&mut self, node: &Self::Node);

    /// The subtree rooted at `node` is being DISCARDED — not merely
    /// detached — and the host may free whatever it keeps for it.
    ///
    /// [`clear_children`](Self::clear_children) cannot carry this
    /// meaning, because the navigator uses it for both: a
    /// `LazyDisposing` eviction really is gone, while a
    /// `LazyPersistent` switch-away is detached and the SAME node is
    /// re-inserted on return without the route builder re-running. A
    /// host that freed its per-node state on `clear_children` would
    /// leave a retained screen with nothing to come back to.
    ///
    /// Called by the navigator handler at the points where it drops a
    /// screen's `Realized` — the eviction, stack pop / replace / reset,
    /// and navigator teardown — while the subtree is still assembled,
    /// so a host that walks its own children can still find them. The
    /// scene's reactive regions call it too, for every subtree they
    /// throw away: a `when`/`switch` branch swapped out (anchored and
    /// spliced), a keyed list's anchored rebuild, and each row a spliced
    /// keyed list removes.
    ///
    /// Default: no-op, for a host that keeps nothing per node outside
    /// the node itself (SSR). It matters for a host holding state a
    /// discarded node cannot free on its own. iOS has a side registry
    /// keyed by node: its `view_to_layout` owns a strong
    /// `Retained<UIView>` and a Taffy node per view, and without this
    /// seam a disposed screen's entries lived forever — every later
    /// layout pass walking them, and each unparented node counted as
    /// another root to compute. The web backend has listener closures
    /// that hold a handle to their own element, which pins the element
    /// (and its whole detached subtree) against garbage collection until
    /// the closures are dropped here.
    fn release_subtree(&mut self, _node: &Self::Node) {}

    /// Create a reactive anchor: a layout-transparent container the
    /// anchored drivers swap subtrees under.
    ///
    /// The scene holds it as a stable handle — it is the one node a
    /// hole contributes to its parent, whatever the hole's subtree is —
    /// but the author never wrote it, so it MUST NOT take part in layout
    /// or hit-testing: its children lay out and hit-test exactly as if
    /// they were the parent's own. Web is `display: contents`; a
    /// Taffy-driven host registers `runtime_layout::LayoutTree::
    /// new_contents_node` and makes the native view hit-transparent for
    /// itself. A plain view is NOT a correct anchor: it is a flex item,
    /// and a default flex item hugs a `flex_grow` child to nothing,
    /// stacks a row parent's children vertically and swallows its `gap`
    /// — pinned by `runtime_layout`'s contents-node tests.
    ///
    /// On a splice-capable host anchors still appear wherever a hole is a
    /// subtree ROOT — a `when` branch whose body is another `when`/`for`,
    /// a keyed or virtualizer row rooted in one, a navigator screen or
    /// portal rooted in one — and as the placeholder of a parked deferred
    /// item; on a host without splice support, under every hole.
    fn create_anchor(&mut self) -> Self::Node;

    /// Can this host splice children directly (`remove_child` +
    /// `insert_at`) into a real parent? `true` → style-less reactive
    /// regions go anchorless (web CSR, splice-capable native); `false` →
    /// every reactive region nests under a [`create_anchor`](Self::create_anchor)
    /// (SSR, web hydration, legacy native).
    fn supports_splice(&self) -> bool;
}
