//! Scrolling surfaces, safe-area treatment, and the virtualized list.

use std::rc::Rc;

use runtime_shared::accessibility::AccessibilityProps;
use runtime_shared::primitives;
use runtime_shared::{SafeAreaSides, ScrollAxis, VirtualizerCallbacks};
use runtime_scene::Host;

use super::noop;
use super::ExternalOps;

/// The `scroll_view` primitive plus generic node scroll-offset access
/// (a navigator remembers and restores the offset of the scroll view
/// around its outlet, or of the outlet itself, so `node_scroll` /
/// `set_node_scroll` live here with the scrolling capability rather than
/// on the navigator).
pub trait ScrollOps: Host {
    /// A live `end_reached_threshold`, on a node already passed to
    /// [`observe_scroll_end`](Self::observe_scroll_end) (a `scroll_view` or a
    /// `flat_list`). Only sent while that observer exists.
    #[allow(unused_variables)]
    fn update_scroll_end_threshold(&mut self, node: &Self::Node, px: f32) {
        unimplemented!("update_scroll_end_threshold not implemented for this backend")
    }

    /// Create a scrolling container. `axis` selects which axes scroll —
    /// a [`ScrollAxis::Both`] scroller pans freely in two dimensions,
    /// lays its content out unbounded on both (call
    /// `LayoutTree::set_overflow_scroll_axis`), and pins `Position::Sticky`
    /// descendants on both axes. `on_scroll` fires per offset change with
    /// `(x, y)` in CSS px / native points.
    #[allow(unused_variables)]
    fn create_scroll_view(
        &mut self,
        axis: ScrollAxis,
        on_scroll: Option<Rc<dyn Fn(f32, f32)>>,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        unimplemented!("create_scroll_view not implemented for this backend")
    }

    /// Watch `node` for the reader arriving within `threshold` logical
    /// px of the end of its scroll axis, and call `on_end` when they
    /// do. `horizontal` names the watched axis — the handler passes
    /// [`ScrollAxis::end_axis_is_horizontal`], so a two-axis scroller is
    /// watched at its bottom.
    ///
    /// Separate from `create_scroll_view` rather than another argument
    /// to it: this is additive, and a backend that cannot answer it
    /// keeps compiling and simply never fires.
    ///
    /// Implementors must not fire per scroll event — a scroller resting
    /// at its end delivers one per rubber-band twitch. Use
    /// [`runtime_shared::primitives::scroll_view::EndReach`], which
    /// holds the edge-triggering and the re-arm so every backend agrees
    /// on what "arrived" means.
    ///
    /// Default: no-op. `on_end_reached` is silent on a backend that has
    /// not implemented this, which is a REAL gap for a caller relying
    /// on it — see the primitive's docs for which backends answer.
    #[allow(unused_variables)]
    fn observe_scroll_end(
        &mut self,
        node: &Self::Node,
        horizontal: bool,
        threshold: f32,
        on_end: Rc<dyn Fn()>,
    ) {
    }

    /// Read `node`'s scroll offset `(x, y)`; `(0, 0)` when the node
    /// isn't a scroll surface.
    #[allow(unused_variables)]
    fn node_scroll(&self, node: &Self::Node) -> (f32, f32) {
        (0.0, 0.0)
    }

    /// Set `node`'s scroll offset (harmless no-op on non-scrollers,
    /// matching DOM semantics).
    ///
    /// Clamped to the scrollable range, `0` to content size less visible
    /// size on each axis, as a DOM `scrollTop` write is. A navigator
    /// restoring an offset into content that is shorter than when it was
    /// left then lands at the end of the content instead of past it
    /// (blank space on iOS, where `setContentOffset:` doesn't clamp).
    #[allow(unused_variables)]
    fn set_node_scroll(&mut self, node: &Self::Node, x: f32, y: f32) {}

    /// The band at the top of scroll view `node` that an anchor scroll
    /// keeps clear, in logical px (CSS `scroll-padding-top`): the height
    /// of a sticky header drawn over the scroller. Called at mount and
    /// again when a live value changes.
    ///
    /// Default: no-op. The vocabulary applies the band itself when it
    /// scrolls to an anchor (`handlers::nav_anchor`); a document host
    /// writes it as CSS so the browser's own jump to `#name` agrees.
    #[allow(unused_variables)]
    fn set_scroll_padding_top(&mut self, node: &Self::Node, px: f32) {}

    /// Whether the scroller may travel PAST its content and spring
    /// back (iOS rubber-banding, Android's glow/stretch, the browser's
    /// scroll-chaining bounce).
    ///
    /// Only called when the author said something — see
    /// `ScrollViewPrim::bounces`. Default: no-op, which is right for
    /// every backend whose scrollers do not overscroll in the first
    /// place.
    #[allow(unused_variables)]
    fn apply_scroll_view_bounces(&mut self, node: &Self::Node, bounces: bool) {}

    /// Whether the scroller bounces when its content FITS — the
    /// `alwaysBounce*` half of the pair, separate from whether the
    /// spring exists at all.
    ///
    /// Only called when the author said something — see
    /// `ScrollViewPrim::always_bounce`. Default: no-op, right for every
    /// backend that does not bounce an unscrollable pane in the first
    /// place. iOS is the one that does, because the framework asks it
    /// to for every scroller.
    #[allow(unused_variables)]
    fn apply_scroll_view_always_bounce(&mut self, node: &Self::Node, always: bool) {}

    /// The virtualizer counterpart of
    /// [`Self::apply_scroll_view_safe_area_inset`]: inset the windowed
    /// list's CONTENT by the safe area on `sides` while the scroller
    /// itself keeps drawing through it.
    ///
    /// Only called when the author said something — see
    /// `VirtualizerPrim::safe_area`. Default: no-op, right for every
    /// backend with no safe area to speak of.
    #[allow(unused_variables)]
    fn apply_virtualizer_safe_area_inset(&mut self, node: &Self::Node, sides: SafeAreaSides) {}

    /// Imperative-ref handle for a scroll view. Default: no-op.
    #[allow(unused_variables)]
    fn make_scroll_view_handle(&self, node: &Self::Node) -> primitives::scroll_view::ScrollViewHandle {
        primitives::scroll_view::ScrollViewHandle::new(Rc::new(()), &noop::NoopScrollViewOps)
    }
}

/// Safe-area treatment for opted-in containers (`.safe_area(...)`).
/// The style service's safe-area effect picks padding for views and
/// content insets for scroll views.
pub trait SafeAreaOps: Host {
    /// A live `keyboard_avoiding_view` `behavior` / `animated`: replace the
    /// settings of a node already passed to
    /// [`mark_keyboard_avoiding`](Self::mark_keyboard_avoiding).
    #[allow(unused_variables)]
    fn update_keyboard_avoiding(&mut self, node: &Self::Node, avoid: runtime_shared::KeyboardAvoid) {
        unimplemented!("update_keyboard_avoiding not implemented for this backend")
    }

    /// Add the platform's safe-area insets to the flagged sides'
    /// padding (combining with author padding, not clobbering).
    #[allow(unused_variables)]
    fn apply_safe_area_padding(&mut self, node: &Self::Node, sides: SafeAreaSides) {
        // default: no-op
    }

    /// Scroll-view-correct safe area: surface bleeds edge-to-edge,
    /// content origin is inset. Default falls back to
    /// [`apply_safe_area_padding`](Self::apply_safe_area_padding).
    #[allow(unused_variables)]
    fn apply_scroll_view_safe_area_inset(&mut self, node: &Self::Node, sides: SafeAreaSides) {
        self.apply_safe_area_padding(node, sides);
    }

    /// Make `node` a `keyboard_avoiding_view`: from now on (until the node
    /// is released) the backend measures how much of this view the soft
    /// keyboard covers and keeps its content clear of it per `avoid`,
    /// driven by the platform's own keyboard animation. The default is a
    /// no-op — correct for every backend without a soft keyboard (the view
    /// stays a plain view). See `docs/keyboard.md`.
    #[allow(unused_variables)]
    fn mark_keyboard_avoiding(&mut self, node: &Self::Node, avoid: runtime_shared::KeyboardAvoid) {
        // default: no-op
    }
}

/// The `flat_list` / `virtualizer` primitive — backend-owned windowed
/// rendering over framework-mounted rows. Mounted by
/// `handlers/virtualizer.rs`.
pub trait VirtualizerOps: ExternalOps {
    /// A live `overscan`, `lanes`, `gap` or `spacing`. `layout.axis` is
    /// fixed at creation and never changes here.
    ///
    /// Called with the backend borrowed. Dropping a row borrows it again, so
    /// a backend whose relayout releases rows does that part after this
    /// returns (a microtask), as `virtualizer_data_changed` does.
    #[allow(unused_variables)]
    fn update_virtualizer_layout(&mut self, node: &Self::Node, overscan: f32, layout: primitives::virtualizer::VirtualLayout) {
        unimplemented!("update_virtualizer_layout not implemented for this backend")
    }

    /// A live `start_reached_threshold`, on a list configured through
    /// [`configure_virtualizer_anchor`](Self::configure_virtualizer_anchor).
    #[allow(unused_variables)]
    fn update_virtualizer_start_threshold(&mut self, node: &Self::Node, px: f32) {
        unimplemented!("update_virtualizer_start_threshold not implemented for this backend")
    }

    /// Create a virtualized list; the backend owns the visible-window
    /// math and calls the callback bundle to mount/release rows.
    #[allow(unused_variables)]
    fn create_virtualizer(
        &mut self,
        callbacks: VirtualizerCallbacks<Self::Node>,
        overscan: f32,
        layout: primitives::virtualizer::VirtualLayout,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        self.missing_primitive_placeholder("virtualizer (backend compiled without `prim-virtualizer`)")
    }

    /// The data set changed: re-query count/key/size and diff.
    ///
    /// Called with the backend mutably borrowed (from the handler's data
    /// effect), so the backend must NOT call `mount_item` / `release_item`
    /// inside this call — both re-borrow it. Schedule the reload for a
    /// later turn (web/iOS: a microtask; Linux: a `HIGH_IDLE` glib idle;
    /// Android: the toolkit's next layout pass; macOS: a perform request
    /// on the next run-loop turn, in the common modes).
    #[allow(unused_variables)]
    fn virtualizer_data_changed(&mut self, node: &Self::Node) {}

    /// The list's anchor settings: `ListAnchor::End`, `on_start_reached`,
    /// `on_at_end` (`primitives::virtualizer_anchor`). Called once, after
    /// `create_virtualizer` and before the first
    /// `virtualizer_data_changed`, and only when one of them is set.
    ///
    /// A backend with a virtualizer MUST implement it: an end-anchored
    /// list that opens at index 0 on one backend gives the same author
    /// tree a different result there. Follow the rules in
    /// `virtualizer_anchor` (capture an `EndAnchor` before each geometry
    /// change, restore after it; sample an `EdgeWatch` on scroll and
    /// after each restore, delivering its events with no borrow held).
    /// The default is a no-op so a backend without a virtualizer compiles.
    #[allow(unused_variables)]
    fn configure_virtualizer_anchor(
        &mut self,
        node: &Self::Node,
        anchor: primitives::virtualizer_anchor::VirtualizerAnchor,
    ) {
    }

    /// The list's content inset (`primitives::virtualizer::ContentInset`):
    /// empty scroll range before its first row and after its last. Called
    /// before the first `virtualizer_data_changed` and again on each
    /// change, only for a list that sets one.
    ///
    /// Count it wherever the rows' extent is counted, the anchor geometry
    /// included, so an end-anchored list rests its last row `end` from the
    /// trailing edge and a change keeps the reader's place like any other
    /// geometry change (pinned stays pinned). Leave the safe-area inset
    /// alone: the two add. The default is a no-op so a backend without a
    /// virtualizer compiles.
    #[allow(unused_variables)]
    fn set_virtualizer_content_inset(
        &mut self,
        node: &Self::Node,
        inset: primitives::virtualizer::ContentInset,
    ) {
    }

    /// Tear down backend-side state (listeners, closure handles) so
    /// queued platform events can't call into freed per-item scopes.
    #[allow(unused_variables)]
    fn release_virtualizer(&mut self, node: &Self::Node) {
        // default no-op
    }

    /// Imperative-ref handle for a virtualizer. Default: no-op.
    #[allow(unused_variables)]
    fn make_virtualizer_handle(&self, node: &Self::Node) -> primitives::virtualizer::VirtualizerHandle {
        primitives::virtualizer::VirtualizerHandle::new(Rc::new(()), &noop::NoopVirtualizerOps)
    }
}

/// The `virtual_grid` primitive — backend-owned windowed rendering
/// over a TWO-axis grid. Serves `handlers/virtual_grid.rs`.
///
/// Separate from [`VirtualizerOps`] rather than an extra method on it:
/// a backend can have a real 1-D engine (a flow-layout collection
/// view) and no 2-D engine at all, and the split lets it say so by
/// simply not overriding these. Every method defaults, so an existing
/// backend keeps compiling untouched and reports the grid as an
/// unsupported primitive until it opts in.
pub trait GridOps: ExternalOps {
    /// Create a two-axis virtualized grid. The backend owns the
    /// visible-window math — via `runtime_shared::primitives::
    /// virtual_grid::GridMetrics`, which is shared precisely so the
    /// arithmetic doesn't get re-derived per backend — and calls the
    /// bundle to mount/release cells.
    #[allow(unused_variables)]
    fn create_virtual_grid(
        &mut self,
        callbacks: primitives::virtual_grid::GridCallbacks<Self::Node>,
        overscan: primitives::virtual_grid::GridOverscan,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        self.missing_primitive_placeholder(
            "virtual_grid (this backend has no two-axis grid engine)",
        )
    }

    /// Set the grid's frozen panes (rows and columns held at its edges,
    /// `runtime_shared::primitives::virtual_grid::FrozenPanes`). Called once,
    /// right after `create_virtual_grid` and before the first
    /// `virtual_grid_data_changed`. A backend with a grid engine MUST
    /// implement it: frozen cells that scroll away would give the same
    /// author tree a different result on this backend. Place them with
    /// `GridMetrics::pane_window` / `display_origin`.
    #[allow(unused_variables)]
    fn set_virtual_grid_frozen(
        &mut self,
        node: &Self::Node,
        frozen: primitives::virtual_grid::FrozenPanes,
    ) {
    }

    /// Reuse cells (`primitives::virtual_grid::GridRecycling`): park a cell
    /// that leaves the window and rebind it to a position of the same reuse
    /// class that enters it, flushing the rebind before the frame draws.
    /// Called once, after `create_virtual_grid`, for a grid built with a
    /// reusable renderer. Optional: a backend that ignores it mounts fresh
    /// cells, which renders the same thing at a higher cost.
    #[allow(unused_variables)]
    fn set_virtual_grid_recycling(
        &mut self,
        node: &Self::Node,
        recycling: primitives::virtual_grid::GridRecycling,
    ) {
    }

    /// Counts or sizes changed: rebuild metrics and re-diff.
    #[allow(unused_variables)]
    fn virtual_grid_data_changed(&mut self, node: &Self::Node) {}

    /// Tear down backend-side state (listeners, closure handles) so
    /// queued platform events can't call into freed per-cell scopes.
    #[allow(unused_variables)]
    fn release_virtual_grid(&mut self, node: &Self::Node) {}

    /// Imperative-ref handle for a grid. Default: no-op.
    #[allow(unused_variables)]
    fn make_virtual_grid_handle(
        &self,
        node: &Self::Node,
    ) -> primitives::virtual_grid::VirtualGridHandle {
        primitives::virtual_grid::VirtualGridHandle::new(Rc::new(()), &noop::NoopVirtualGridOps)
    }
}
