//! Virtualizer — type-erased windowed/recycled list primitive.
//!
//! Authors don't call this directly. They use the generic
//! `flat_list<T>(...)` wrapper in `primitives::flat_list`, which
//! captures their typed data + closures and feeds the type-erased
//! callbacks Virtualizer needs.
//!
//! # Per-backend strategy
//!
//! - **Web**: a JS-side scroll handler (`backend-web/runtime/js/virtualizer.js`)
//!   owns the scroll listener + visible-range diff. It calls back
//!   into Rust only when items enter/leave the window. Per-item
//!   scopes are dropped on exit, so signals/effects for unmounted
//!   items are freed.
//! - **iOS**: `UICollectionView` with a flow layout that consults
//!   our `item_height` callback. Real cell recycling: `prepareForReuse`
//!   releases the item subtree, `cellForItemAt` builds the next one.
//! - **Android**: `RecyclerView` with a `ListAdapter` + `DiffUtil`.
//!   `onBindViewHolder` calls Rust to build the subtree;
//!   `onViewRecycled` releases it.
//!
//! All three backends see the same Rust contract.
//!
//! # Stable identity
//!
//! Every item carries a stable `u64` key (typically a hash of its
//! database id or content). When the data changes, the framework
//! diffs old keys against new keys to decide what to preserve.
//! Items whose key still exists keep their mounted subtree intact
//! — they may move in the layout, but their internal signals,
//! refs, and mounted state survive.
//!
//! **A surviving row whose ITEM changed is re-rendered; an unchanged
//! survivor keeps its node** (FRAMEWORK-NOTES #50). `flat_list<T>`
//! snapshots the item each live row was rendered from (via
//! [`ItemDiff`], using `T: PartialEq`) and the backend asks
//! `VirtualizerCallbacks::item_changed` for every surviving key on a data
//! change:
//!
//! - item `==` its snapshot → the row is kept: same native node, so focus,
//!   scroll position and row-local signals survive unrelated edits;
//! - item `!=` → the row is released and mounted again from the new item.
//!   Row-local state (a signal created in `render_item`, a focused input
//!   inside the row) does NOT survive its own item changing. A row that
//!   edits its own item — a `text_input` writing back into `data` —
//!   therefore remounts on each edit; keep such fields as signals inside
//!   the item (`title: Signal<String>`) so the `Vec` itself does not
//!   change.
//!
//! The raw `virtualizer()` builder has no `T` to compare: without
//! `.item_diff(..)` it keeps every survivor as mounted, so there the key
//! must change whenever the row's content should.
//!
//! The default key (`flat_list`'s, and `ui!`'s when `key` is omitted) is
//! the **index**. Content is still correct with it (a replaced item is
//! detected and re-rendered), but any insert or reorder shifts every
//! index and re-renders every visible row — use a stable id.
//!
//! Per backend: web, Android, macOS and iOS do the keyed diff above (macOS
//! and iOS apply it as one `performBatchUpdates`, built by
//! [`super::virtualizer_diff::diff_keys`], and reload when the diff is
//! unusable: no prior load, repeated keys, no survivor, too many ops).
//! GTK and the wgpu engine remount every visible row on each data
//! change (full refill): content is always fresh, but row
//! state never survives a data change there, even for unchanged items.
//! That is a known divergence, not a contract — don't rely on either side
//! of it.

//! # Size resolution
//!
//! Two modes per `ItemSize`:
//! - `Known`: author provides exact size per item before mount.
//!   Layout is deterministic. Cheapest.
//! - `Measured`: author provides an *estimate* per item; backend
//!   measures the actual rendered size on mount and stores it.
//!   Subsequent layout uses the measured value. If the item's
//!   rendered size changes later (its content updated), the backend
//!   refreshes the stored size: web through a `ResizeObserver`, Android
//!   through `OnLayoutChangeListener`, and the Taffy backends (iOS,
//!   macOS, Linux, Windows) in their layout pass, which re-lays out and
//!   re-measures (`LayoutTree::measure_main`) a mounted row whose subtree
//!   changed and reports it through `set_measured_size`.
//!
//! # Scroll position across size and data changes
//!
//! On web and the wgpu engine the list keeps what is in view where it is:
//! when a row above the viewport is measured or changes size, or rows are
//! inserted or removed above it, the scroll offset moves by the same amount, so the
//! first row in view stays at the same place on screen (a list at its end
//! stays at its end when rows above it change). Content added below, or a
//! row in view that grows, still pushes what follows it. A `Measured` row
//! is measured and placed before the frame that shows it paints, after
//! `scroll_to_index` too, so it is not painted at its estimate (content
//! that arrives later, such as an image loading, is measured when it
//! arrives). In this default `ListAnchor::Start` mode the native backends
//! are not yet held to this: their scroll offset across these changes is
//! whatever their toolkit does.
//!
//! ## `ListAnchor::End`: chat lists
//!
//! An end-anchored list keeps its end still instead, with the same rules on
//! every backend (web, iOS, Android, macOS, Linux, Windows and the wgpu
//! engine). They run on every geometry change (data, a measured or resized
//! row, a viewport resize), never on the reader's own scrolls:
//!
//! 1. It opens at its end, in the first painted frame.
//! 2. A reader within [`AT_END_TOLERANCE`](super::virtualizer_anchor::AT_END_TOLERANCE)
//!    of the end stays at the end: rows arriving, the last row growing,
//!    the viewport shrinking.
//! 3. Otherwise the last row in view keeps its distance from the
//!    viewport's trailing edge: a prepended page or a row above growing
//!    moves content upward, and what the reader sees stays still.
//! 4. Content shorter than the viewport sits at its end. The pad adds no
//!    scroll range.
//! 5. Scrolling away unpins; scrolling back to the end pins again.
//!
//! `VirtualizerHandle::hold_leading(key)` sets these aside for one row:
//! called just before a row grows (the reader expanded it), it keeps that
//! row's leading edge still until the reader scrolls, so the rows below it
//! move down and nothing above moves. A change that leaves the list at its
//! end ends the hold and pins the list again. It works in either mode.
//!
//! Coordinates stay start-relative in both modes (`scroll_offset`,
//! `on_scroll`, `scroll_to`, `scroll_to_index`). The end is reached through
//! `VirtualizerHandle::scroll_to_end` / `is_at_end` and the `on_at_end` and
//! `on_start_reached` observers. The rules live in
//! [`virtualizer_anchor`](super::virtualizer_anchor).

use std::any::Any;
use std::rc::Rc;

/// Stable identity for an item. The user-facing API takes a closure
/// `Fn(usize, &T) -> u64`; the framework keeps `MountedItem`s keyed
/// by this u64 across data updates. Two distinct items with the
/// same key are a user bug — the framework treats them as the same
/// identity and will silently drop one.
pub type ItemKey = u64;

/// Type-erased item-change detection a typed wrapper (`flat_list<T>`)
/// supplies so the virtualizer can tell a surviving row whose ITEM
/// changed from one whose item is identical (FRAMEWORK-NOTES #50).
///
/// The handler calls [`capture`](Self::capture) when it mounts a row
/// (snapshot of the item the row renders from, kept in the row's scope
/// so it dies on release) and [`differs`](Self::differs) when a backend
/// asks whether a surviving key's row is stale. Type-erased because the
/// virtualizer core never sees `T`; the wrapper that does owns the
/// `PartialEq`.
#[derive(Clone)]
pub struct ItemDiff {
    /// Snapshot the item currently at `idx`, or `None` for an index
    /// past the end.
    pub capture: Rc<dyn Fn(usize) -> Option<Box<dyn Any>>>,
    /// Whether the item now at `idx` differs from `snapshot` (a value
    /// [`capture`](Self::capture) produced). An index past the end, or
    /// a snapshot of the wrong type, counts as different.
    pub differs: Rc<dyn Fn(&dyn Any, usize) -> bool>,
}

/// Size-knowledge strategy. `flat_list<T>` accepts either variant
/// at the typed layer; this is the type-erased form Virtualizer
/// sees.
pub enum ItemSize {
    /// Author tells us the exact size. Backend never measures. The size
    /// is the row's slot: a row root that leaves its main-axis size `auto`
    /// fills it, and one that sets its own keeps that.
    Known(Rc<dyn Fn(usize) -> f32>),
    /// Author provides an estimate; backend measures on mount and
    /// updates. Use this when items have data-driven content
    /// whose size you can't predict from data alone (e.g. wrapped
    /// text where the wrap width depends on the container). The row root
    /// stays at its content's size, which then becomes its slot.
    Measured(Rc<dyn Fn(usize) -> f32>),
}

impl ItemSize {
    /// Get the size for an index — either the author's known value
    /// or their estimate. Backends call this for the initial layout
    /// before any measurement.
    pub fn initial(&self, idx: usize) -> f32 {
        match self {
            ItemSize::Known(f) | ItemSize::Measured(f) => f(idx),
        }
    }

    /// True if this is `Measured` — backends use this to decide
    /// whether to install a layout observer on each mounted item.
    pub fn is_measured(&self) -> bool {
        matches!(self, ItemSize::Measured(_))
    }
}

/// Scroll / primary axis of a virtualizer.
///
/// The *main axis* is the scroll direction; the *cross axis* is
/// perpendicular to it. In a list the cross axis holds a single item
/// (it fills the container); in a grid it's subdivided into `Lanes`.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
#[cfg_attr(feature = "remote-serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Axis {
    /// Scrolls vertically; grid-rows stack top-to-bottom, lanes run
    /// left-to-right. The default.
    #[default]
    Vertical,
    /// Scrolls horizontally; grid-rows stack left-to-right, lanes run
    /// top-to-bottom.
    Horizontal,
}

impl Axis {
    /// True for `Horizontal`. Backends use this to swap their
    /// scroll-direction / size axes.
    pub fn is_horizontal(self) -> bool {
        matches!(self, Axis::Horizontal)
    }
}

/// Cross-axis subdivision — how many lanes (tracks) items pack into.
///
/// `Fixed(1)` is a plain list (one item per main-axis line). `N > 1`
/// lanes is a uniform grid: item `i` lands in lane `i % N` of
/// grid-row `i / N`. `AutoFit` derives `N` from the container's
/// cross-axis extent at layout time.
#[derive(Clone, Copy, PartialEq, Debug)]
#[cfg_attr(feature = "remote-serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Lanes {
    /// A fixed lane count. `Fixed(1)` (the default) is a plain list;
    /// `Fixed(3)` is a three-column grid.
    Fixed(usize),
    /// Responsive lane count: the largest `N` whose lanes are each at
    /// least `min_cross` points along the cross axis, given the
    /// container's measured cross extent and `cross_spacing`. Mirrors
    /// CSS `repeat(auto-fill, minmax(min_cross, 1fr))`. Backends read
    /// their container size in the layout pass to resolve `N`, so a
    /// resize re-lanes the grid.
    AutoFit { min_cross: f32 },
}

impl Default for Lanes {
    fn default() -> Self {
        Lanes::Fixed(1)
    }
}

impl Lanes {
    /// Resolve to a concrete lane count for a given cross-axis extent.
    /// `Fixed` ignores `cross`. `AutoFit` solves the largest `N` with
    /// `N*min_cross + (N-1)*cross_spacing <= cross`. Always returns at
    /// least 1 — a zero/unknown container collapses to a single lane
    /// (list) rather than dividing by zero.
    pub fn resolve(self, cross: f32, cross_spacing: f32) -> usize {
        match self {
            Lanes::Fixed(n) => n.max(1),
            Lanes::AutoFit { min_cross } => {
                if min_cross <= 0.0 || cross <= 0.0 {
                    return 1;
                }
                // N*min + (N-1)*gap <= cross
                //   => N <= (cross + gap) / (min + gap)
                let n = ((cross + cross_spacing) / (min_cross + cross_spacing)).floor();
                (n as usize).max(1)
            }
        }
    }
}

/// Full layout descriptor for a virtualizer: scroll axis, cross-axis
/// lane subdivision, and gaps. This is the low-level layout surface —
/// a list is just `Lanes::Fixed(1)`, a uniform grid is
/// `Lanes::Fixed(N)` or `AutoFit`.
///
/// # Forward-compat
///
/// This is a struct (not an enum of List/Grid) deliberately: a future
/// masonry / shortest-lane packing mode can be added as an extra
/// field (e.g. a `pack: LanePacking` enum) without touching the
/// list/grid range math, which keys off `lanes` alone. Construction
/// goes through builder methods, never a struct literal at author
/// sites, so adding a field stays non-breaking for callers.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
#[cfg_attr(feature = "remote-serde", derive(serde::Serialize, serde::Deserialize))]
pub struct VirtualLayout {
    /// Scroll direction. Items flow + recycle along this axis.
    pub axis: Axis,
    /// Cross-axis lane count. `Fixed(1)` = list.
    pub lanes: Lanes,
    /// Gap between successive grid-rows along the main axis.
    pub main_spacing: f32,
    /// Gap between lanes along the cross axis. Only meaningful when
    /// there is more than one lane.
    pub cross_spacing: f32,
}

impl VirtualLayout {
    /// True when more than one lane is configured — i.e. this is a
    /// grid, not a list. `AutoFit` always reports `true` (it may
    /// resolve to one lane at runtime on a narrow container, but the
    /// author asked for grid behavior).
    pub fn is_grid(self) -> bool {
        !matches!(self.lanes, Lanes::Fixed(1))
    }
}

/// Empty scroll range a list keeps before its first row (`start`) and
/// after its last (`end`), in logical px along its scroll axis: the room a
/// chat leaves under a reply box floating over its bottom edge.
///
/// It is content, not viewport: the scroller still spans its whole box,
/// so rows scroll under whatever covers the inset and the scrollbar runs
/// the full length. A backend counts it everywhere it counts the rows'
/// extent, the anchor rules included (`virtualizer_anchor`): "at the end"
/// means at the end of `end`, so an end-anchored list rests its last row
/// `end` px from the viewport's trailing edge, and the rule-4 pad sits
/// short content there. Scroll offsets count from the start of `start`,
/// so offset `0` is still the top of the scroll range. Added to the
/// safe-area inset, not instead of it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ContentInset {
    pub start: f32,
    pub end: f32,
}

impl ContentInset {
    /// Both edges, never negative: a negative inset would hide rows
    /// outside the scroll range.
    pub fn new(start: f32, end: f32) -> Self {
        Self { start: start.max(0.0), end: end.max(0.0) }
    }

    /// The scroll range the inset adds.
    pub fn total(self) -> f32 {
        self.start + self.end
    }
}

/// Handle for `Ref<VirtualizerHandle>` — the imperative surface on a
/// mounted virtualizer.
///
/// A virtualizer OWNS its scroller (unlike `scroll_view`, where the
/// author supplies the container), so without these methods no sibling
/// can align to it: a sticky header, an edge-triggered fetch, or a
/// second pane synced to the same offset all need to read or write the
/// scroll position of a scroller they don't hold. That surface is
/// deliberately the same shape as
/// [`ScrollViewHandle`](super::scroll_view::ScrollViewHandle) — same
/// coordinate space (CSS px / native points, content-box origin), same
/// `scroll_to(x, y)` signature — so swapping a hand-rolled
/// `scroll_view` for a real virtualizer doesn't rewrite the call sites.
///
/// Pair with the builder's `.on_scroll(..)` for the push direction.
#[derive(Clone)]
pub struct VirtualizerHandle {
    node: Rc<dyn Any>,
    ops: &'static dyn VirtualizerOps,
}

impl VirtualizerHandle {
    pub fn new(node: Rc<dyn Any>, ops: &'static dyn VirtualizerOps) -> Self {
        Self { node, ops }
    }

    /// Scroll the list so the item at `index` starts its viewport: its row
    /// at the leading edge, just past the start inset (`ContentInset`).
    /// Near the end the list stops at its end instead.
    ///
    /// The row stays there until the reader scrolls, while the rows around
    /// it measure (a `Measured` list's rows arrive at their estimates) and
    /// through data changes, in either `ListAnchor` mode: an end-anchored
    /// list holds the row instead of its last row in view
    /// (`virtualizer_anchor::AnchorDriver::hold_row`).
    pub fn scroll_to_index(&self, index: usize) {
        self.ops.scroll_to_index(&*self.node, index);
    }

    /// Keep the leading edge of the row showing `key` where it is now
    /// while the list's geometry changes (the row growing, rows measuring,
    /// items arriving), until the reader scrolls: rows below it move,
    /// nothing above it does. Call it just before the change, e.g. in a
    /// row's press handler before flipping its expanded signal, so an
    /// expanded row grows downward from under the pointer.
    ///
    /// Works in either `ListAnchor` mode. In an end-anchored list it
    /// replaces "pinned stays pinned" and "the last row in view stays put"
    /// while it holds, so items arriving at the end do not pull a held
    /// reader along; once a change leaves the list at its end (a collapse,
    /// or growth that still fits), the hold ends and the list is pinned
    /// again (`virtualizer_anchor::AnchorDriver::hold_in_place`). Nothing
    /// happens when the row is not laid out.
    pub fn hold_leading(&self, key: ItemKey) {
        self.ops.hold_leading(&*self.node, key);
    }

    /// Current scroll offset `(x, y)` of the virtualizer's own
    /// scroller, in the same units the `on_scroll` callback reports.
    /// The off-axis component is always `0.0` — a virtualizer scrolls
    /// on exactly one axis ([`VirtualLayout::axis`]).
    ///
    /// Returns `(0.0, 0.0)` before the scroller exists (a handle read
    /// in the same tick as mount) and on backends with no virtualizer.
    pub fn scroll_offset(&self) -> (f32, f32) {
        self.ops.scroll_offset(&*self.node)
    }

    /// Scroll to an absolute pixel offset within the content box. The
    /// off-axis component is ignored. Mirrors
    /// [`ScrollViewHandle::scroll_to`](super::scroll_view::ScrollViewHandle::scroll_to)
    /// so an app that hand-rolled virtualization over a `scroll_view`
    /// can retarget without changing its call sites.
    pub fn scroll_to(&self, x: f32, y: f32) {
        self.ops.scroll_to(&*self.node, x, y);
    }

    /// Scroll to the end of the content. An `ListAnchor::End` list is
    /// pinned again from there: it keeps to the end as items arrive.
    pub fn scroll_to_end(&self) {
        self.ops.scroll_to_end(&*self.node);
    }

    /// Whether the reader is at the end, within
    /// [`AT_END_TOLERANCE`](super::virtualizer_anchor::AT_END_TOLERANCE):
    /// the same test `on_at_end` reports. Content that fits its viewport
    /// is at its end. `true` before the scroller exists.
    pub fn is_at_end(&self) -> bool {
        self.ops.is_at_end(&*self.node)
    }
}

/// Backend-side implementation of [`VirtualizerHandle`]'s methods.
///
/// Every method has a no-op default so a backend can adopt the surface
/// incrementally and a backend with no virtualizer at all
/// (`impl VirtualizerOps for FooOps {}`) still compiles. A default
/// `scroll_offset` returning `(0.0, 0.0)` is the same "harmless on a
/// non-scroller" contract `ScrollOps::node_scroll` already uses.
pub trait VirtualizerOps {
    #[allow(unused_variables)]
    fn scroll_to_index(&self, node: &dyn Any, index: usize) {}

    #[allow(unused_variables)]
    fn hold_leading(&self, node: &dyn Any, key: ItemKey) {}

    #[allow(unused_variables)]
    fn scroll_offset(&self, node: &dyn Any) -> (f32, f32) {
        (0.0, 0.0)
    }

    #[allow(unused_variables)]
    fn scroll_to(&self, node: &dyn Any, x: f32, y: f32) {}

    #[allow(unused_variables)]
    fn scroll_to_end(&self, node: &dyn Any) {}

    #[allow(unused_variables)]
    fn is_at_end(&self, node: &dyn Any) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    //! `VirtualLayout` / `Lanes` lane resolution — the gap-aware autofit
    //! algebra, narrow-container degradation, and the always-report-grid
    //! rule.
    //!
    //! The builder itself (`.axis` / `.lanes` / `.spacing` / `.gap`) is
    //! covered by `runtime-vocabulary/tests/virtualizer_graphics.rs`;
    //! what belongs here is the default the builder starts from, pinned
    //! as data below.

    use super::*;

    /// The resting layout a virtualizer starts from: a vertical,
    /// single-lane, gapless list — i.e. NOT a grid.
    #[test]
    fn default_layout_is_a_vertical_single_lane_list() {
        let l = VirtualLayout::default();
        assert_eq!(l.axis, Axis::Vertical);
        assert_eq!(l.lanes, Lanes::Fixed(1));
        assert_eq!(l.main_spacing, 0.0);
        assert_eq!(l.cross_spacing, 0.0);
        assert!(!l.is_grid());
    }

    #[test]
    fn fixed_lanes_ignore_container_extent() {
        // Fixed always returns its count (>=1), regardless of cross size.
        assert_eq!(Lanes::Fixed(3).resolve(1000.0, 8.0), 3);
        assert_eq!(Lanes::Fixed(3).resolve(0.0, 8.0), 3);
        // Zero clamps up to one — never a divide-by-zero grid.
        assert_eq!(Lanes::Fixed(0).resolve(1000.0, 0.0), 1);
    }

    #[test]
    fn autofit_resolves_gap_aware_lane_count() {
        // 5 lanes of 100 + 4 gaps of 10 = 540 <= 540: exactly 5.
        assert_eq!(Lanes::AutoFit { min_cross: 100.0 }.resolve(540.0, 10.0), 5);
        // One pixel short of fitting a 5th lane → 4.
        assert_eq!(Lanes::AutoFit { min_cross: 100.0 }.resolve(539.0, 10.0), 4);
        // No gaps: floor(cross / min).
        assert_eq!(Lanes::AutoFit { min_cross: 160.0 }.resolve(500.0, 0.0), 3);
    }

    #[test]
    fn autofit_degrades_to_one_lane_on_unknown_or_narrow_container() {
        // Container narrower than one min lane → 1 (a list), never 0.
        assert_eq!(Lanes::AutoFit { min_cross: 200.0 }.resolve(150.0, 0.0), 1);
        // Zero/unknown container extent → 1.
        assert_eq!(Lanes::AutoFit { min_cross: 200.0 }.resolve(0.0, 0.0), 1);
        // Nonsense min → 1.
        assert_eq!(Lanes::AutoFit { min_cross: 0.0 }.resolve(500.0, 0.0), 1);
    }

    /// Even though AutoFit can resolve to one lane at runtime, the author
    /// asked for grid behavior, so `is_grid()` is true.
    #[test]
    fn autofit_is_always_reported_as_grid() {
        let l = VirtualLayout {
            lanes: Lanes::AutoFit { min_cross: 120.0 },
            ..VirtualLayout::default()
        };
        assert!(l.is_grid());
    }
}

