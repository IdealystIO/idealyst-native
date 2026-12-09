//! `Position::Sticky` on the wgpu backend.
//!
//! Mirrors the iOS reference implementation
//! (`crates/backend/ios/mobile/src/imp/sticky.rs`) but adapted to a
//! GPU-driven renderer that paints rectangles given a position,
//! rather than mutating a tree of UIKit views.
//!
//! ## Semantics
//!
//! A view with `Position::Sticky` behaves like `Relative` until
//! its enclosing scroll container's offset would scroll the view's
//! natural leading edge past `threshold` from the scroll container's
//! own leading edge, on either axis. At that point the view pins at
//! `threshold` from that edge. Scrolling back un-pins it. Matches
//! CSS sticky.
//!
//! ## Implementation shape
//!
//! Two halves cooperate:
//!
//! 1. **Registry** (this module). A side table on `WgpuBackend`
//!    maps a sticky node's pointer → `StickyChild` carrying the
//!    pin thresholds + the cached natural position (in the
//!    enclosing scroll view's content space). `apply_style`
//!    registers, `insert` resolves the enclosing scroll view of any
//!    entry registered before its node was attached under one, and
//!    `drop_subtree` deregisters. Per frame, after
//!    Taffy re-computes the layout, [`refresh_layout_positions`]
//!    walks Taffy parents from each sticky child up to its enclosing
//!    `ScrollView`, summing frame origins.
//!
//! 2. **Render-walk hook**. The render walker threads an
//!    `Option<EnclosingScroll>` parameter through recursion; when
//!    it encounters a node registered in the sticky registry, it
//!    consults `runtime_shared::sticky::translate` and adds the
//!    resulting shift to the node's draw origin on both axes. No
//!    matrix / transform composition needed beyond what the existing
//!    animated `translate_x`/`translate_y` path already does.
//!
//! ## Why a registry side-table, not a flag on `NodeData`
//!
//! Sticky pinning is a property of (child, enclosing-scroll) pair,
//! not of the child alone. The enclosing scroll can change at
//! mount time depending on where realize inserts the child. Tracking the relationship in a registry centralizes
//! the bookkeeping and lets the renderer's hot path do an O(1)
//! HashMap lookup keyed by node pointer — no per-frame ancestor
//! walks.
//!
//! ## Axis coverage
//!
//! All four edges. Leading — `top` against the enclosing scroll's
//! `offset_y`, `left` against its `offset_x`. Trailing — `bottom` /
//! `right` pin the child's far edge inside the scrollport's trailing
//! edge; [`EnclosingScroll`] carries the scroll view's layout-frame
//! extent and the registry caches each child's own frame extent, both
//! in layout space (the same space `natural` and the offsets live in —
//! the walker scales the result by the accumulated ancestor scale
//! exactly as it does the leading translate).

use std::collections::HashMap;

use runtime_layout::{LayoutNode, LayoutTree};
use runtime_shared::{Length, StyleRules, Tokenized};

use crate::node::WgpuNode;

/// Layout ids of every live `ScrollView` node — the backend's
/// `scroll_view_layouts`. A scroll ancestor is identified by
/// membership here, so finding one is a Taffy-parent walk with an
/// O(1) check per step rather than a node-tree sweep per ancestor.
pub(crate) type ScrollViewLayouts = std::collections::HashSet<LayoutNode>;

/// One sticky child registered against a scroll view.
#[derive(Clone, Debug)]
pub(crate) struct StickyChild {
    /// Per-axis pin thresholds, in px, resolved from `StyleRules`
    /// by `runtime_shared::sticky::StickyInsets` (`top` → vertical,
    /// `left` → horizontal). An axis with no inset scrolls normally.
    pub(crate) insets: StickyInsets,
    /// Layout id of the sticky child's Taffy node. Used by
    /// [`refresh_layout_positions`] to walk Taffy parents up to
    /// the enclosing scroll view.
    pub(crate) child_layout: LayoutNode,
    /// Layout id of the enclosing scroll view's Taffy node, or
    /// `None` if the child has no scrolling ancestor. `None`
    /// matches CSS's "sticky in a non-scrolling parent acts like
    /// relative" semantics — the registry entry stays put (so
    /// `Sticky → Relative` style flips still clear cleanly via
    /// the standard deregister path) but the render walker
    /// won't apply any pin transform.
    pub(crate) scroll_layout: Option<LayoutNode>,
    /// Natural `(x, y)` of the child in the scroll view's content
    /// coordinate space, in px. Refreshed by
    /// [`refresh_layout_positions`] after each Taffy compute.
    /// Initialized to the origin; the first layout pass replaces it
    /// with real values before any render walk reads it.
    pub(crate) natural: (f32, f32),
    /// The child's `(width, height)` from its Taffy frame, in layout
    /// px — trailing-edge pins measure the far edge against the
    /// scrollport. Refreshed alongside `natural`.
    pub(crate) size: (f32, f32),
}

/// Map from sticky-node pointer (`Rc::as_ptr` cast to `usize`) →
/// registry entry. Pointer keying matches the iOS registry shape
/// and the rest of the wgpu engine's id conventions
/// (accessibility ids in `backend_impl::build_a11y_node`,
/// per-node tween keys in the animator).
pub(crate) type StickyRegistry = HashMap<usize, StickyChild>;

// The pin arithmetic and the threshold extraction live in
// `runtime_shared::sticky` — one implementation for every backend, so
// the GPU renderer cannot drift from UIKit/AppKit (CLAUDE.md §7).
// This module keeps only the wgpu mechanism: the registry keyed by
// node pointer, the Taffy-parent natural-position walk, and the
// render-walk hook that adds the pin to a draw origin.
use runtime_shared::sticky::{translate, StickyInsets};

/// Register a sticky child against its enclosing scroll view.
///
/// Idempotent: re-registering replaces the existing entry, so
/// threshold updates from a stylesheet re-apply (e.g. a state
/// overlay flipping `top`) pick up cleanly. Realize styles a node
/// BEFORE inserting it, so on a first mount there is usually no
/// scroll ancestor yet: the entry goes in with `scroll_layout: None`
/// and [`resolve_pending`] (called from `insert`) fills it in once
/// the node is attached under a scroll view. An entry that never
/// gains one stays `None` and the render walker applies no pin
/// (CSS's sticky-without-a-scroller acts as relative).
///
/// Returns `true` when a scroll ancestor was found.
pub(crate) fn register(
    registry: &mut StickyRegistry,
    layout: &LayoutTree,
    scroll_views: &ScrollViewLayouts,
    node: &WgpuNode,
    insets: StickyInsets,
) -> bool {
    let node_key = std::rc::Rc::as_ptr(node) as usize;
    let child_layout = node.borrow().layout;
    let scroll_layout = find_enclosing_scroll_view(layout, scroll_views, child_layout);
    registry.insert(
        node_key,
        StickyChild {
            insets,
            child_layout,
            scroll_layout,
            natural: (0.0, 0.0),
            size: (0.0, 0.0),
        },
    );
    scroll_layout.is_some()
}

/// Resolve the enclosing scroll view of every entry still lacking
/// one. Called after each `insert`: attaching a subtree is the only
/// way a registered node gains a scroll ancestor. Without it a sticky
/// child mounted together with its scroller (the common case — realize
/// styles a node before inserting it) would never pin.
/// O(unresolved entries × depth); free when every entry is resolved.
pub(crate) fn resolve_pending(
    registry: &mut StickyRegistry,
    layout: &LayoutTree,
    scroll_views: &ScrollViewLayouts,
) {
    for child in registry.values_mut().filter(|c| c.scroll_layout.is_none()) {
        child.scroll_layout = find_enclosing_scroll_view(layout, scroll_views, child.child_layout);
    }
}

/// Remove `node`'s entry from the registry. Safe to call even if
/// the node was never registered (e.g. a non-sticky `apply_style`
/// arriving on a fresh node).
pub(crate) fn deregister(registry: &mut StickyRegistry, node: &WgpuNode) {
    let key = std::rc::Rc::as_ptr(node) as usize;
    registry.remove(&key);
}

/// Variant of [`deregister`] keyed by raw pointer. Used by
/// `drop_subtree` where we no longer have a `WgpuNode` handle
/// (the node has already been removed from its parent's
/// `children`).
pub(crate) fn deregister_by_ptr(registry: &mut StickyRegistry, key: usize) {
    registry.remove(&key);
}

/// Walk Taffy parents from `start` up to the nearest one in
/// `scroll_views`. `None` if there's no scroll ancestor.
fn find_enclosing_scroll_view(
    layout: &LayoutTree,
    scroll_views: &ScrollViewLayouts,
    start: LayoutNode,
) -> Option<LayoutNode> {
    let mut cursor = start;
    let mut steps = 0;
    while let Some(parent) = layout.parent_of(cursor) {
        if scroll_views.contains(&parent) {
            return Some(parent);
        }
        cursor = parent;
        steps += 1;
        if steps > 256 {
            // Defensive depth cap. Shouldn't trip; the layout
            // tree is finite and Taffy doesn't construct cycles.
            return None;
        }
    }
    None
}

/// Refresh the cached natural `(x, y)` for every sticky child after a
/// Taffy compute. Walks layout parents from the child up to (but
/// not including) its registered scroll view, summing frame origins.
/// Identical algorithm to iOS's `compute_natural_in_scroll`.
///
/// Cheap: O(sum of sticky-child depths). The registry is tiny by
/// construction — at most a handful of sticky elements per app.
pub(crate) fn refresh_layout_positions(registry: &mut StickyRegistry, layout: &LayoutTree) {
    for child in registry.values_mut() {
        let Some(scroll_layout) = child.scroll_layout else {
            // No scroll ancestor — render walker won't apply any
            // pin transform regardless of `natural`. Leaving the
            // value untouched matches the "no-op when no scroll
            // ancestor" branch in the walker.
            continue;
        };
        let Some(natural) =
            compute_natural_in_scroll(child.child_layout, scroll_layout, layout)
        else {
            // Couldn't trace child up to the scroll view (the
            // child may have been detached mid-frame or the
            // scroll view may have been replaced under us).
            // Leave the cached value alone — the next layout
            // pass will retry.
            continue;
        };
        child.natural = natural;
        // The child's own extent for trailing-edge pins — same
        // Taffy source as `natural`.
        let frame = layout.frame_of(child.child_layout);
        child.size = (frame.width, frame.height);
    }
}

/// Sum Taffy frame origins from `child` up to (but not including)
/// `scroll`, on both axes. Returns `None` if we walk off the root
/// without finding `scroll`.
///
/// Both axes summed unconditionally: a reactive style change can add
/// a `left` inset between layout passes, and a child that only
/// tracked y would then pin against a stale natural x.
fn compute_natural_in_scroll(
    child: LayoutNode,
    scroll: LayoutNode,
    layout: &LayoutTree,
) -> Option<(f32, f32)> {
    let mut sum = (0.0_f32, 0.0_f32);
    let mut cursor = child;
    let mut steps = 0;
    while cursor != scroll {
        let frame = layout.frame_of(cursor);
        sum.0 += frame.x;
        sum.1 += frame.y;
        let parent = layout.parent_of(cursor)?;
        cursor = parent;
        steps += 1;
        if steps > 256 {
            // Defensive depth cap — symmetric with the walker
            // helper above.
            return None;
        }
    }
    Some(sum)
}

/// Render-walk context describing the nearest enclosing scroll
/// view. Threaded through `walk(...)` so a sticky descendant can
/// look up its scroll context without re-walking ancestors per
/// frame.
#[derive(Copy, Clone, Debug)]
pub(crate) struct EnclosingScroll {
    /// Taffy id of the scroll view. Matches
    /// [`StickyChild::scroll_layout`] when the child is registered
    /// against this scroll view.
    pub(crate) scroll_layout: LayoutNode,
    /// Current `(offset_x, offset_y)` of the scroll view, read once
    /// at walk time so a sticky child sees the same scroll position
    /// as the surrounding rect generation.
    pub(crate) scroll_offset: (f32, f32),
    /// The scroll view's own layout-frame `(width, height)` — the
    /// scrollport extent trailing-edge pins measure against. Layout
    /// space, like `scroll_offset` (the walker applies ancestor
    /// scale to the pin result, not to its inputs).
    pub(crate) scroll_extent: (f32, f32),
}

// =========================================================================
// Tests
// =========================================================================

#[cfg(test)]
mod tests {
    //! Regression coverage for `Position::Sticky` on the wgpu
    //! backend. Per CLAUDE.md §8, every bug fix lands with a test
    //! named after the bug being prevented.
    //!
    //! Tests #1 (pure compute) and #2 (registry lifecycle) run
    //! host-side without a wgpu Device — they only touch the
    //! registry's `HashMap` keying and the pure
    //! `runtime_shared::sticky::translate` function. Test #3
    //! (fall-back to relative when no scroll ancestor) likewise
    //! needs only the registry, since the render walker's "no
    //! scroll ancestor → no translate" branch is the same property
    //! exercised by `translate` returning 0 at scroll_y=0.
    //!
    //! Full end-to-end coverage (mount through `newcore::start`,
    //! scroll, render, read pixels back) needs a wgpu Device and
    //! lives in `tests/headless_screenshot.rs`
    //! (`headless_sticky_top_left_pins_on_both_axes_of_a_two_axis_scroller`,
    //! `--features headless`).
    use super::*;

    /// Which DRAW-ORIGIN component the render hook shifts. The pin
    /// arithmetic's own regressions (including the strict-`>`
    /// boundary) live with the arithmetic in `runtime_shared::sticky`;
    /// what this backend owns is composing the result into
    /// `(base_x, base_y)` — and the renderer adds both components
    /// unconditionally, so an axis the element does not pin on must
    /// come back exactly `0.0` or the draw origin drifts sideways.
    #[test]
    fn regression_sticky_compute_translate_pins_past_threshold() {
        // Child sits at y=100 in the scroll view's content; pin
        // threshold (top) is 20px from the scroll view's top edge.
        let vertical = StickyInsets { top: Some(20.0), ..Default::default() };
        let natural = (7.0_f32, 100.0_f32);
        let size = (80.0_f32, 40.0_f32);
        let viewport = (800.0_f32, 600.0_f32);

        // Far above the pin point — no translate on either axis.
        assert_eq!(translate(vertical, natural, size, (0.0, 0.0), viewport), (0.0, 0.0));

        // Way past the pin point: y compensates fully so the child
        // renders at scroll_y + threshold = 300, and x stays 0 so
        // `base_x` keeps its laid-out value.
        let (dx, dy) = translate(vertical, natural, size, (0.0, 280.0), viewport);
        assert_eq!(dx, 0.0, "a vertical-only pin must not shift base_x");
        assert!(
            ((natural.1 + dy) - 300.0).abs() < 1e-5,
            "pinned rendered y should equal scroll_y + threshold",
        );
    }

    /// A frozen COLUMN on the GPU backend: `left` shifts `base_x`
    /// against the enclosing scroll's `offset_x` while the child
    /// scrolls freely vertically (the registry must carry the
    /// horizontal inset and `EnclosingScroll` the `offset_x`).
    #[test]
    fn regression_sticky_left_never_pins_horizontally() {
        let horizontal = StickyInsets { left: Some(0.0), ..Default::default() };
        let (dx, dy) = translate(horizontal, (160.0, 40.0), (80.0, 24.0), (600.0, 250.0), (800.0, 600.0));
        assert!(
            ((160.0 + dx) - 600.0).abs() < 1e-5,
            "pinned rendered x should equal scroll_x + threshold",
        );
        assert_eq!(dy, 0.0, "a horizontal-only pin must not shift base_y");
    }

    /// A RIGHT-frozen column on the GPU backend: `right` pulls
    /// `base_x` back so the child's far edge parks at the
    /// scrollport's trailing edge (`EnclosingScroll::scroll_extent`),
    /// and releases once the content scrolls it into natural view.
    /// Before trailing-edge support `EnclosingScroll` carried no
    /// extent and the registry no child size, so `right` produced no
    /// pin here or on any native backend.
    #[test]
    fn regression_sticky_right_pins_at_scrollport_trailing_edge() {
        let horizontal = StickyInsets { right: Some(0.0), ..Default::default() };
        // Column at x=900, 100 wide, 800-wide scrollport, unscrolled:
        // parks at 800 - 100 = 700.
        let (dx, dy) = translate(horizontal, (900.0, 40.0), (100.0, 24.0), (0.0, 0.0), (800.0, 600.0));
        assert!(((900.0 + dx) - 700.0).abs() < 1e-5);
        assert_eq!(dy, 0.0, "a horizontal-only pin must not shift base_y");
        // Scrolled far enough right — rides the content again.
        let (dx, _) = translate(horizontal, (900.0, 40.0), (100.0, 24.0), (200.0, 0.0), (800.0, 600.0));
        assert_eq!(dx, 0.0);
    }

    /// Registry must shrink back to empty after a register +
    /// deregister round-trip. The leak-equivalent regression
    /// would surface as a non-empty registry after deregister and
    /// would leave stale `natural` values pinned to a since-
    /// removed node id (which the renderer would then read every
    /// frame, producing ghost translates on whatever node Rc
    /// happens to reuse the slot).
    ///
    /// We exercise the registry's `HashMap` behaviour directly —
    /// `register` requires a `WgpuBackend` with a populated tree
    /// (it walks Taffy parents to find the scroll ancestor), which
    /// pulls in the text layer + wgpu Device dependencies. Constructing
    /// that for a unit test would be ~50 lines of setup. The
    /// HashMap behaviour IS the regression we care about; the
    /// "walks parents to find scroll" path is covered by
    /// `regression_sticky_registered_before_insert_resolves_its_scroller`.
    #[test]
    fn regression_sticky_registry_unregisters_on_node_removal() {
        let mut registry: StickyRegistry = HashMap::new();
        assert_eq!(registry.len(), 0);

        // Two distinct pointer ids stand in for two sticky nodes.
        let key_a = 0x1000_usize;
        let key_b = 0x2000_usize;

        // We can't build a `LayoutNode` from outside `runtime_layout`
        // (the inner SlotMap key isn't pub-constructable), so we
        // hand-craft a `StickyChild` via the same field-by-field
        // shape `register` produces — except for `child_layout` /
        // `scroll_layout`, which we leave at a dummy value pulled
        // from a fresh `LayoutTree`. The test only inspects
        // `registry.len()`, `contains_key`, and the `insets`
        // round-trip, so the layout-id values are inert.
        let mut layout = LayoutTree::new();
        let dummy_a = layout.new_node();
        let dummy_b = layout.new_node();

        registry.insert(
            key_a,
            StickyChild {
                insets: StickyInsets { top: Some(12.0), ..Default::default() },
                child_layout: dummy_a,
                scroll_layout: None,
                natural: (0.0, 0.0),
                size: (0.0, 0.0),
            },
        );
        registry.insert(
            key_b,
            StickyChild {
                insets: StickyInsets { top: Some(16.0), ..Default::default() },
                child_layout: dummy_b,
                scroll_layout: None,
                natural: (0.0, 0.0),
                size: (0.0, 0.0),
            },
        );
        assert_eq!(registry.len(), 2);
        assert!(registry.contains_key(&key_a));
        assert!(registry.contains_key(&key_b));
        assert_eq!(registry.get(&key_a).unwrap().insets.top, Some(12.0));

        // Simulate one node being removed via `drop_subtree` → the
        // `deregister_by_ptr` path. The OTHER entry must survive.
        deregister_by_ptr(&mut registry, key_a);
        assert_eq!(registry.len(), 1);
        assert!(!registry.contains_key(&key_a));
        assert!(registry.contains_key(&key_b));

        // Removing the last entry empties the registry.
        deregister_by_ptr(&mut registry, key_b);
        assert_eq!(registry.len(), 0);

        // Removing a key that isn't there is a no-op (matches the
        // HashMap::remove contract; defends against a re-fire of
        // `drop_subtree` on the same node).
        deregister_by_ptr(&mut registry, key_a);
        assert_eq!(registry.len(), 0);
    }

    /// A sticky child with no scrolling ancestor must not apply a
    /// pin transform. The registry entry's `scroll_layout` is
    /// `None` in that case; `refresh_layout_positions` skips the
    /// recompute and the render walker (which keys the translate
    /// off `EnclosingScroll`) won't have a matching scroll context
    /// to pin against. The observable result is "renders like
    /// `Position::Relative`," matching CSS.
    ///
    /// We verify the registry- and refresh-side invariants
    /// directly. The walker-side check (no `EnclosingScroll` ⇒ no
    /// translate) is structural: the walker's sticky branch reads
    /// the registry entry and uses `scroll_layout` to validate
    /// against the current scroll context — if `scroll_layout`
    /// is `None`, no validation succeeds.
    #[test]
    fn regression_sticky_falls_back_to_relative_without_scroll_ancestor() {
        let mut registry: StickyRegistry = HashMap::new();
        let mut layout = LayoutTree::new();
        let dummy = layout.new_node();
        let key = 0xDEAD_BEEF_usize;

        registry.insert(
            key,
            StickyChild {
                insets: StickyInsets { top: Some(20.0), ..Default::default() },
                child_layout: dummy,
                scroll_layout: None,
                natural: (0.0, 0.0),
                size: (0.0, 0.0),
            },
        );

        // refresh_layout_positions must NOT panic and must NOT
        // touch `natural` for an entry with no scroll ancestor.
        refresh_layout_positions(&mut registry, &layout);
        let entry = registry.get(&key).unwrap();
        assert_eq!(
            entry.natural,
            (0.0, 0.0),
            "natural must stay at its initial value when scroll_layout is None",
        );
        assert!(
            entry.scroll_layout.is_none(),
            "scroll_layout must remain None — no ancestor was found at register time",
        );

        // The pure-function path is symmetric: zero scroll means
        // no pin even with a registered entry. (Combined with
        // `scroll_layout: None` blocking the walker's lookup,
        // this is the structural fall-back-to-relative property.)
        assert_eq!(
            translate(
                StickyInsets { top: Some(20.0), left: Some(20.0), ..Default::default() },
                (100.0, 100.0),
                (80.0, 40.0),
                (0.0, 0.0),
                (800.0, 600.0),
            ),
            (0.0, 0.0),
            "zero scroll implies no pin on either axis, regardless of threshold",
        );
    }

    /// Realize styles a node before inserting it, so a sticky child
    /// mounted together with its scroll view registers with no scroll
    /// ancestor. It must pick one up once the subtree is attached
    /// under the scroller — before `resolve_pending`, the entry stayed
    /// `scroll_layout: None` and the child never pinned on first
    /// mount. A sticky whose subtree never reaches a scroller stays
    /// unresolved (relative).
    #[test]
    fn regression_sticky_registered_before_insert_resolves_its_scroller() {
        let mut layout = LayoutTree::new();
        let scroll = layout.new_node();
        let content = layout.new_node();
        let sticky = layout.new_node();
        let outside = layout.new_node();
        let scroll_views: ScrollViewLayouts = [scroll].into_iter().collect();
        let entry = |child_layout| StickyChild {
            insets: StickyInsets { top: Some(0.0), left: Some(0.0), ..Default::default() },
            child_layout,
            scroll_layout: None,
            natural: (0.0, 0.0),
            size: (0.0, 0.0),
        };
        let mut registry: StickyRegistry = HashMap::new();
        registry.insert(1, entry(sticky));
        registry.insert(2, entry(outside));

        // Bottom-up, the order realize inserts in.
        layout.add_child(content, sticky);
        resolve_pending(&mut registry, &layout, &scroll_views);
        assert_eq!(registry[&1].scroll_layout, None, "not under the scroller yet");

        layout.add_child(scroll, content);
        resolve_pending(&mut registry, &layout, &scroll_views);
        assert_eq!(registry[&1].scroll_layout, Some(scroll), "attached under the scroller");
        assert_eq!(registry[&2].scroll_layout, None, "no scroll ancestor → stays relative");
    }
}
