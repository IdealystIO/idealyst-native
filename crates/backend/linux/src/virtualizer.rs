//! `VirtualizerPrim` — a `gtk::ScrolledWindow` over a `gtk::Fixed`
//! "document" tall enough for the whole data set, with a scroll handler
//! that realizes/positions only the cells in the viewport (plus an
//! overscan margin) and recycles cells that scroll out of view.
//!
//! ## Windowing model (this IS windowed, not realize-all)
//!
//! - The `Fixed` is sized to `Σ item_size + gaps` along the scroll axis,
//!   so the scrollbar reflects the full content extent even though only a
//!   handful of cells exist as widgets at any moment.
//! - On every scroll / resize we recompute the visible index range
//!   ([`visible_range`]), mount cells that entered it (via
//!   `VirtualizerCallbacks::mount_item`, which builds a fresh per-item
//!   reactive scope), and recycle cells that left it (via `release_item`,
//!   which drops that scope — freeing its signals/effects).
//! - A mounted cell subtree is a Taffy *orphan* (built outside the app
//!   root, parented into the `Fixed` on the GTK side only). The main
//!   layout pass — scoped to nodes reachable from the framework root —
//!   never frames it, so we lay each cell out against its allocated box
//!   via [`super::LinuxBackend::layout_detached_root`] (the same
//!   subtree-scoped pass the portal uses). Without this every widget
//!   inside a cell stays 0×0.
//!
//! ## State ownership
//!
//! Per-virtualizer state lives in a thread-local map keyed by the node
//! id, NOT on `LinuxBackend` — GTK is single-threaded so a thread-local
//! is safe, and it keeps virtualizer wiring self-contained in this module
//! (the backend just forwards `create`/`data_changed`/`release`). The
//! adjustment signal closures hold a clone of the `Rc<RefCell<State>>`;
//! `release` disconnects those signals and drops the map entry, breaking
//! the widget→signal→closure→state cycle.
//!
//! ## Item-size strategy
//!
//! Every pass reads each row's main-axis size from
//! `VirtualizerCallbacks::item_size`. For `ItemSize::Known` that is the
//! author's exact size and nothing is ever measured.
//!
//! For `ItemSize::Measured` (`callbacks.measure_sizes`) `item_size` starts
//! as the author's estimate and is replaced by the row's real size once
//! measured. When a row mounts — and again whenever the cross extent it was
//! measured at changes — [`measure_cell`] asks Taffy for the row's
//! max-content main size at the cell's cross size
//! (`LayoutTree::measure_main`; a row root is a detached Taffy root, so the
//! main layout pass never sizes it). A result more than
//! [`MEASURE_EPSILON`] away from the size this pass used is reported via
//! `set_measured_size`, which the vocabulary stores by item key, and
//! [`resync`] runs the window again: offsets, the document's extent (the
//! `Fixed`'s size request, i.e. the scroll range) and the visible range are
//! all recomputed from the new `item_size`. Re-measuring a row at the size
//! it now has returns the same value, so it reports nothing and the passes
//! stop; each key reports at most once per cross extent.
//!
//! Measuring needs the backend borrowed; a pass that runs while it is held
//! elsewhere leaves the row unmeasured and queues one idle re-pass
//! ([`State::measure_retry_pending`]).
//!
//! ## Rows whose content changes after mount
//!
//! A reactive change inside a mounted row (a restyle, new text, a child
//! added) dirties the row's Taffy subtree, but the main layout pass computes
//! from the framework root and never reaches a detached row root, so the
//! row's inner frames would stay stale until the next scroll. The main pass
//! (`LinuxBackend::run_layout`, which the GTK host drives every frame) calls
//! [`relayout_dirty_rows`] after its own compute: every mounted row whose
//! root is dirty is laid out again at its cell's box, in Known and Measured
//! lists alike, and the main pass then writes the fresh frames.
//!
//! In a Measured list that step first re-measures the row; a size more than
//! [`MEASURE_EPSILON`] off its slot is queued and, from a glib idle (the
//! main pass holds the backend borrowed, and `set_measured_size` plus the
//! re-window must run outside it), reported and followed by a [`resync`],
//! which respaces the row, every row after it, the document extent and the
//! visible window. The row is laid out at its old box until then.
//!
//! ## End anchoring (`ListAnchor::End`) and the edge observers
//!
//! The rules are `runtime_shared::primitives::virtualizer_anchor`'s, run by
//! its `PassAnchor` inside [`resync_pass`], which knows every row's exact
//! offset. A pass whose content or viewport extent differs from the last
//! settled one is a geometry change: the anchor's target is applied to the
//! adjustment before the window is computed. Any other pass that finds the
//! adjustment moved is a scroll: it only recaptures. Content shorter than
//! the viewport is pushed to the end by adding the gap to every row's
//! offset (rule 4); the document then exactly fills the viewport.
//!
//! GTK applies a new document size on the next allocation, so right after
//! a change the adjustment's `upper` is still the old one and clamps the
//! restore. The anchor then stays owed (`PassAnchor::pass`'s
//! `range_ready`): nothing is captured, and the `changed` pass after the
//! allocation restores again.
//! The adjustment moves the anchor makes itself are not scroll events
//! ([`State::restoring`]).
//!
//! ## Row stacking
//!
//! Rows are siblings in the `Fixed`, which paints its children in sibling
//! order and picks them last-sibling-first. On web a virtualized list's
//! rows are plain siblings in one container, so a `z_index` on a row's
//! root orders it against the neighbouring rows. The same holds here: the
//! `Fixed`'s sibling list is kept in `runtime_shared::style::z_paint_order`
//! of the row roots' stacking z, ties in ROW order (not mount order —
//! scrolling back up mounts earlier rows after later ones). The backend
//! reports a row root's z changes through [`cell_z_changed`]; a row root
//! has no `parent_of` entry (it is a detached Taffy root), so the
//! backend's own `reorder_siblings` never sees it.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::{Rc, Weak};

use gtk4::glib;
use gtk4::prelude::*;

use runtime_shared::primitives::virtualizer::{ContentInset, ItemKey};
use runtime_shared::primitives::virtualizer_anchor::{
    end_leading_pad, OffsetsGeometry, PassAnchor, VirtualizerAnchor,
};
use runtime_shared::{VirtualLayout, VirtualizerCallbacks};

use crate::{IdealystView, LinuxBackend, LinuxNode};

// =========================================================================
// Per-cell + per-virtualizer state
// =========================================================================

struct MountedCell {
    node: LinuxNode,
    scope_id: u64,
    /// The row root's stacking z (`StyleRules::stacking_z()` / animated
    /// `ZIndex`), mirrored from the backend so a restack needs no backend
    /// borrow. Read at mount, then updated by [`cell_z_changed`].
    z: f32,
    /// The cross extent this row was last measured at (Measured lists
    /// only). `None` until a measurement succeeds; a pass at a different
    /// cross extent measures it again.
    measured_cross: Option<f32>,
    /// The `(w, h)` box the row was last laid out at, so the main layout
    /// pass can re-lay a dirtied row without the slot math
    /// ([`relayout_dirty_rows`]). `(0, 0)` until first laid out.
    size: (f32, f32),
}

/// How far (px) a measured main size may sit from the size in use before
/// it is reported. Absorbs float noise between Taffy's max-content pass and
/// the stored value so a row at its measured size never re-reports.
const MEASURE_EPSILON: f32 = 0.5;

struct State {
    callbacks: VirtualizerCallbacks<LinuxNode>,
    layout: VirtualLayout,
    overscan: f32,
    horizontal: bool,
    fixed: gtk4::Fixed,
    scrolled: gtk4::ScrolledWindow,
    backend: Weak<RefCell<LinuxBackend>>,
    /// index → mounted cell. Only visible-range cells are present.
    mounted: HashMap<usize, MountedCell>,
    /// Adjustment signal-handler ids, disconnected on release so the
    /// closure (which holds the `Rc<RefCell<State>>`) is freed.
    handlers: Vec<(gtk4::Adjustment, glib::SignalHandlerId)>,
    /// Flipped false by `release`; every queued closure checks it and
    /// bails so a scroll/resize event landing after teardown is inert.
    alive: bool,
    /// A deferred reload (see [`data_changed`]) is queued and has not run
    /// yet; further data changes in the same turn ride on it.
    reload_pending: bool,
    /// A row could not be measured because the backend was borrowed; an
    /// idle re-pass is queued to measure it (see [`measure_cell`]).
    measure_retry_pending: bool,
    /// Re-measured sizes of rows whose content changed after mount,
    /// `(scope_id, size)`, waiting for the idle that reports them (see
    /// [`relayout_dirty_rows`]). Non-empty ⇔ that idle is queued.
    pending_reports: Vec<(u64, f32)>,
    /// End anchoring and the edge observers, when configured (see "End
    /// anchoring").
    anchor: Option<Rc<PassAnchor>>,
    /// The anchor is moving the adjustment: the `value-changed` it fires is
    /// not a scroll.
    restoring: bool,
    /// The author's `ContentInset`: empty scroll range before the first
    /// row and after the last (see [`place`]).
    inset: ContentInset,
}

thread_local! {
    static STATES: RefCell<HashMap<u64, Rc<RefCell<State>>>> =
        RefCell::new(HashMap::new());
}

// =========================================================================
// Pure windowing math (unit-tested — no GTK context)
// =========================================================================

/// Cumulative start offsets for each item along the scroll axis, plus the
/// total extent. `offsets[i]` is the main-axis position of item `i`'s
/// leading edge; successive items are separated by `main_gap`. Total
/// includes the inter-item gaps but no trailing gap.
pub(crate) fn cumulative(sizes: &[f32], main_gap: f32) -> (Vec<f32>, f32) {
    let mut offsets = Vec::with_capacity(sizes.len());
    let mut acc = 0.0f32;
    for (i, &s) in sizes.iter().enumerate() {
        if i > 0 {
            acc += main_gap;
        }
        offsets.push(acc);
        acc += s.max(0.0);
    }
    (offsets, acc)
}

/// Where the rows sit in the scroll range and how long it is: the rows'
/// [`cumulative`] offsets moved past the start inset, with the end inset
/// after the last row, and for an end-anchored list (`end_pad_viewport`
/// set) short content pushed to the end (rule 4). Both insets are scroll
/// range, so the anchor rules, the windowing and the handle all count them
/// through these offsets and this total.
pub(crate) fn place(sizes: &[f32], main_gap: f32, inset: ContentInset, end_pad_viewport: Option<f32>) -> (Vec<f32>, f32) {
    let (mut offsets, rows) = cumulative(sizes, main_gap);
    offsets.iter_mut().for_each(|o| *o += inset.start);
    let mut total = rows + inset.total();
    if let Some(viewport) = end_pad_viewport.filter(|v| *v > 0.0) {
        let pad = end_leading_pad(viewport, total);
        if pad > 0.0 {
            offsets.iter_mut().for_each(|o| *o += pad);
            total += pad;
        }
    }
    (offsets, total)
}

/// The half-open index range `[first, last)` whose items intersect the
/// viewport `[scroll, scroll + viewport)` expanded by `overscan` viewport
/// -extents on each side. Returns `(0, 0)` for an empty / unmeasured list.
///
/// `offsets` + `sizes` are parallel (see [`cumulative`]).
pub(crate) fn visible_range(
    offsets: &[f32],
    sizes: &[f32],
    scroll: f32,
    viewport: f32,
    overscan: f32,
) -> (usize, usize) {
    debug_assert_eq!(offsets.len(), sizes.len());
    if sizes.is_empty() || viewport <= 0.0 {
        return (0, 0);
    }
    let pad = viewport * overscan.max(0.0);
    let top = (scroll - pad).max(0.0);
    let bottom = scroll + viewport + pad;
    let mut first = sizes.len();
    let mut last = 0usize;
    for i in 0..sizes.len() {
        let start = offsets[i];
        let end = start + sizes[i].max(0.0);
        // Intersects the window if it ends after `top` and starts before
        // `bottom`. Zero-size items (end == start) still count if inside.
        if end > top && start < bottom {
            if i < first {
                first = i;
            }
            last = i + 1;
        } else if start >= bottom {
            // Items are monotonically increasing in offset — once one
            // starts past the window, all later ones do too.
            break;
        }
    }
    if first >= last {
        (0, 0)
    } else {
        (first, last)
    }
}

// =========================================================================
// Backend entry points (called from `LinuxBackend`)
// =========================================================================

/// Stand up a virtualizer: register the state and wire scroll/resize
/// handlers. `node_id` is the wrapped `ScrolledWindow` node's id.
pub(crate) fn create(
    node_id: u64,
    scrolled: gtk4::ScrolledWindow,
    fixed: gtk4::Fixed,
    callbacks: VirtualizerCallbacks<LinuxNode>,
    overscan: f32,
    layout: VirtualLayout,
    backend: Weak<RefCell<LinuxBackend>>,
) {
    let horizontal = layout.axis.is_horizontal();
    let state = Rc::new(RefCell::new(State {
        callbacks,
        layout,
        overscan,
        horizontal,
        fixed,
        scrolled: scrolled.clone(),
        backend,
        mounted: HashMap::new(),
        handlers: Vec::new(),
        alive: true,
        reload_pending: false,
        measure_retry_pending: false,
        pending_reports: Vec::new(),
        anchor: None,
        restoring: false,
        inset: ContentInset::default(),
    }));

    // Re-window on scroll (value-changed) and on viewport/content resize
    // (changed → page_size/upper updated). Connect the main-axis
    // adjustment for both; the cross axis only affects cell width, which
    // a `changed` on either axis picks up, so wiring the main axis covers
    // scroll + the common resize case.
    let adj = if horizontal {
        scrolled.hadjustment()
    } else {
        scrolled.vadjustment()
    };
    {
        let st = state.clone();
        let id = adj.connect_value_changed(move |_| {
            if !st.borrow().restoring {
                resync(&st);
            }
        });
        state.borrow_mut().handlers.push((adj.clone(), id));
    }
    {
        let st = state.clone();
        let id = adj.connect_changed(move |_| resync(&st));
        state.borrow_mut().handlers.push((adj.clone(), id));
    }
    // Also cover a cross-axis-only resize (viewport width changes for a
    // vertical list): the cross adjustment's `changed` re-lays cell widths.
    let cross_adj = if horizontal {
        scrolled.vadjustment()
    } else {
        scrolled.hadjustment()
    };
    {
        let st = state.clone();
        let id = cross_adj.connect_changed(move |_| resync(&st));
        state.borrow_mut().handlers.push((cross_adj.clone(), id));
    }

    STATES.with(|m| m.borrow_mut().insert(node_id, state.clone()));

    // Kick an initial pass once GTK has allocated the scroll view (the
    // adjustments read 0 until then). `idle_add_local_once` runs on the
    // main loop after the current mount unwinds.
    let st = state.clone();
    glib::idle_add_local_once(move || resync(&st));
}

/// Re-sync after a data change: full reload (recycle every mounted cell,
/// then re-window). Keyed identity preservation is a future optimization
/// — mirrors the macOS/iOS `reloadData` shape.
///
/// **The reload is deferred, never run inside this call.** The vocabulary
/// invokes `virtualizer_data_changed` from its data effect while holding
/// `backend.borrow_mut()`, and the reload re-enters the backend twice:
/// `release_item` drops each row's scope (a styled row's teardown
/// re-borrows the backend to unstyle its node) and `mount_item` realizes
/// the new rows (realize borrows the backend). Run synchronously, either
/// one panics "already borrowed" the first time the data changes while
/// rows are mounted. Every other backend defers the same way (web and iOS
/// hop a microtask; Android's `RecyclerView` and macOS's
/// `NSCollectionView` re-bind on their next layout pass), so the
/// vocabulary's contract is that `data_changed` never realizes in-call.
///
/// The hop is a glib idle at `HIGH_IDLE` priority, not
/// `runtime_shared::scheduling::schedule_microtask` — that one runs
/// SYNCHRONOUSLY when no scheduler is installed (see `newcore.rs`), which
/// would reintroduce the panic. `HIGH_IDLE` (100) runs ahead of GTK's
/// resize/redraw sources (`GDK_PRIORITY_REDRAW` = `HIGH_IDLE + 20`), so the
/// next painted frame already shows the new rows. Data changes landing in
/// the same turn coalesce onto one pending reload (each reload re-reads
/// count/keys/sizes, so only the last state matters).
pub(crate) fn data_changed(node_id: u64) {
    let state = STATES.with(|m| m.borrow().get(&node_id).cloned());
    let Some(state) = state else { return };
    {
        let mut s = state.borrow_mut();
        if !s.alive || s.reload_pending {
            return;
        }
        s.reload_pending = true;
    }
    glib::idle_add_local_full(glib::Priority::HIGH_IDLE, move || {
        reload(&state);
        glib::ControlFlow::Break
    });
}

/// `configure_virtualizer_anchor`: install the list's anchor, which the
/// first windowing pass (an idle after `create`) runs. The observers are delivered from a glib idle: they are sampled
/// inside a windowing pass, which may run in a GTK signal or a layout.
pub(crate) fn configure_anchor(node_id: u64, mut anchor: VirtualizerAnchor) {
    let state = STATES.with(|m| m.borrow().get(&node_id).cloned());
    let Some(state) = state else { return };
    anchor.on_start_reached = anchor.on_start_reached.map(|f| -> Rc<dyn Fn()> {
        Rc::new(move || {
            let f = f.clone();
            glib::idle_add_local_once(move || f());
        })
    });
    anchor.on_at_end = anchor.on_at_end.map(|f| -> Rc<dyn Fn(bool)> {
        Rc::new(move |v| {
            let f = f.clone();
            glib::idle_add_local_once(move || f(v));
        })
    });
    state.borrow_mut().anchor = Some(Rc::new(PassAnchor::new(anchor)));
}

/// `set_virtualizer_content_inset`: store the inset for [`place`] and
/// re-run the windowing pass on an idle, as [`data_changed`] does. The
/// pass sees a new content extent, so an end-anchored list's `PassAnchor`
/// restores through it: pinned stays pinned, a scrolled-up reader's rows
/// stay put.
pub(crate) fn set_content_inset(node_id: u64, inset: ContentInset) {
    let state = STATES.with(|m| m.borrow().get(&node_id).cloned());
    let Some(state) = state else { return };
    {
        let mut s = state.borrow_mut();
        if !s.alive || s.inset == inset {
            return;
        }
        s.inset = inset;
    }
    glib::idle_add_local_full(glib::Priority::HIGH_IDLE, move || {
        resync(&state);
        glib::ControlFlow::Break
    });
}

/// A live `overscan` / `gap` / `spacing`: store it and re-run the windowing
/// pass on an idle, as [`data_changed`] does (the caller holds the backend).
/// `lanes` and cross spacing are not drawn by this backend at creation
/// either.
pub(crate) fn set_layout(node_id: u64, overscan: f32, layout: VirtualLayout) {
    let state = STATES.with(|m| m.borrow().get(&node_id).cloned());
    let Some(state) = state else { return };
    {
        let mut s = state.borrow_mut();
        s.overscan = overscan;
        s.layout = layout;
    }
    glib::idle_add_local_full(glib::Priority::HIGH_IDLE, move || {
        resync(&state);
        glib::ControlFlow::Break
    });
}

/// A live `start_reached_threshold`: move the anchor's zone. The next
/// scroll or geometry change is judged against it, as on web.
pub(crate) fn set_start_threshold(node_id: u64, px: f32) {
    let state = STATES.with(|m| m.borrow().get(&node_id).cloned());
    let Some(state) = state else { return };
    let anchor = state.borrow().anchor.clone();
    let Some(anchor) = anchor else { return };
    anchor.set_start_threshold(px);
}

/// `VirtualizerOps` for the handle: the node is the list's node id.
pub(crate) struct LinuxVirtualizerOps;

pub(crate) static LINUX_VIRTUALIZER_OPS: LinuxVirtualizerOps = LinuxVirtualizerOps;

fn state_of(node: &dyn std::any::Any) -> Option<Rc<RefCell<State>>> {
    let id = node.downcast_ref::<u64>()?;
    STATES.with(|m| m.borrow().get(id).cloned())
}

/// The main-axis adjustment, the row offsets ([`place`]: insets and end
/// pad included) and the start inset of the list, read with no borrow held
/// afterwards.
fn adjustment_and_offsets(state: &Rc<RefCell<State>>) -> (gtk4::Adjustment, Vec<f32>, f32) {
    let s = state.borrow();
    let adj = if s.horizontal { s.scrolled.hadjustment() } else { s.scrolled.vadjustment() };
    let sizes: Vec<f32> = (0..(s.callbacks.item_count)()).map(|i| (s.callbacks.item_size)(i)).collect();
    let end_pad = s.anchor.as_ref().is_some_and(|a| a.is_end()).then_some(adj.page_size() as f32);
    let (offsets, _) = place(&sizes, s.layout.main_spacing, s.inset, end_pad);
    (adj, offsets, s.inset.start)
}

impl runtime_shared::primitives::virtualizer::VirtualizerOps for LinuxVirtualizerOps {
    fn scroll_to_index(&self, node: &dyn std::any::Any, index: usize) {
        let Some(state) = state_of(node) else { return };
        let (adj, offsets, start_inset) = adjustment_and_offsets(&state);
        // The row lands just past the start inset, clear of whatever the
        // inset makes room for, as on every backend.
        let Some(&at) = offsets.get(index) else { return };
        adj.set_value((at - start_inset).max(0.0) as f64);
        // Held there while rows measure (`AnchorDriver::hold_row`): an
        // end-anchored list would keep its last row in view still instead.
        // A list with no anchor configured (start-anchored, no edge
        // observers) gets one now: holding the row is its only job there.
        let anchor = state
            .borrow_mut()
            .anchor
            .get_or_insert_with(|| Rc::new(PassAnchor::new(VirtualizerAnchor::default())))
            .clone();
        let key = (state.borrow().callbacks.item_key)(index);
        anchor.hold_row(key, at - adj.value() as f32, Some(adj.value() as f32));
    }

    /// Hold the row showing `key` where it is (`AnchorDriver::hold_in_place`),
    /// from the same row offsets the windowing pass places.
    fn hold_leading(&self, node: &dyn std::any::Any, key: ItemKey) {
        let Some(state) = state_of(node) else { return };
        let index = {
            let s = state.borrow();
            (0..(s.callbacks.item_count)()).find(|&i| (s.callbacks.item_key)(i) == key)
        };
        let Some(index) = index else { return };
        let (adj, offsets, _) = adjustment_and_offsets(&state);
        let Some(&start) = offsets.get(index) else { return };
        let size = (state.borrow().callbacks.item_size)(index);
        let anchor = state
            .borrow_mut()
            .anchor
            .get_or_insert_with(|| Rc::new(PassAnchor::new(VirtualizerAnchor::default())))
            .clone();
        anchor.hold_in_place(
            key,
            &OffsetsGeometry {
                offsets: &[start],
                sizes: &[size],
                keys: &[key],
                offset: adj.value() as f32,
                viewport: adj.page_size() as f32,
                content: adj.upper() as f32,
            },
        );
    }

    fn scroll_offset(&self, node: &dyn std::any::Any) -> (f32, f32) {
        let Some(state) = state_of(node) else { return (0.0, 0.0) };
        let s = state.borrow();
        (s.scrolled.hadjustment().value() as f32, s.scrolled.vadjustment().value() as f32)
    }

    fn scroll_to(&self, node: &dyn std::any::Any, x: f32, y: f32) {
        let Some(state) = state_of(node) else { return };
        let (h, v) = {
            let s = state.borrow();
            (s.scrolled.hadjustment(), s.scrolled.vadjustment())
        };
        h.set_value(x as f64);
        v.set_value(y as f64);
    }

    fn scroll_to_end(&self, node: &dyn std::any::Any) {
        let Some(state) = state_of(node) else { return };
        if let Some(anchor) = state.borrow().anchor.clone() {
            // Restored by the next pass even if the adjustment is behind.
            anchor.pin();
        }
        let (adj, _, _) = adjustment_and_offsets(&state);
        adj.set_value(adj.upper() - adj.page_size());
    }

    fn is_at_end(&self, node: &dyn std::any::Any) -> bool {
        let Some(state) = state_of(node) else { return true };
        let (adj, _, _) = adjustment_and_offsets(&state);
        runtime_shared::primitives::virtualizer_anchor::is_at_end(
            adj.value() as f32,
            adj.page_size() as f32,
            adj.upper() as f32,
        )
    }
}

/// The deferred body of [`data_changed`]: recycle every mounted cell, free
/// what the backend kept for each, then re-window. Runs with no backend
/// borrow held; a released virtualizer (`alive == false`) is left alone —
/// `release` already recycled its cells.
fn reload(state: &Rc<RefCell<State>>) {
    {
        let mut s = state.borrow_mut();
        s.reload_pending = false;
        if !s.alive {
            return;
        }
    }
    for cell in recycle_all(state) {
        free_cell(state, cell);
    }
    resync(state);
}

/// Tear down: disconnect signals, recycle mounted cells (dropping their
/// scopes), drop the state entry. Returns the recycled cells' root node
/// ids for the backend to free — the caller holds `&mut LinuxBackend`
/// here, and row teardown is safe under that borrow because the
/// vocabulary drains the row scopes before calling `release_virtualizer`
/// (so `release_item` is a no-op by now).
#[must_use = "recycled cells must be freed by the backend"]
pub(crate) fn release(node_id: u64) -> Vec<u64> {
    let state = STATES.with(|m| m.borrow_mut().remove(&node_id));
    let Some(state) = state else { return Vec::new() };
    {
        let mut s = state.borrow_mut();
        s.alive = false;
        let handlers = std::mem::take(&mut s.handlers);
        for (adj, id) in handlers {
            adj.disconnect(id);
        }
    }
    recycle_all(&state)
}

/// A node's stacking z changed and it has no tracked parent: if it is a
/// mounted row root of some virtualizer, record the new z and restack that
/// virtualizer's rows. Returns whether the node was a mounted row.
///
/// Called from `apply_style` / `set_animated_f32` with the backend
/// borrowed, so this touches only GTK widgets and virtualizer state.
/// No `State` borrow is ever held across a framework call (every borrow
/// in this module is statement- or block-scoped around plain reads), so
/// the `borrow_mut` here cannot collide.
pub(crate) fn cell_z_changed(node_id: u64, z: f32) -> bool {
    let states: Vec<Rc<RefCell<State>>> =
        STATES.with(|m| m.borrow().values().cloned().collect());
    for state in states {
        let found = {
            let mut s = state.borrow_mut();
            match s.mounted.values_mut().find(|c| c.node.id == node_id) {
                Some(cell) => {
                    cell.z = z;
                    true
                }
                None => false,
            }
        };
        if found {
            restack(&state);
            return true;
        }
    }
    false
}

/// Put the `Fixed`'s row widgets in `z_paint_order` of their z, ties in
/// row-index order — paint order AND pick order, since `GtkFixed` does
/// both by sibling order.
fn restack(state: &Rc<RefCell<State>>) {
    let (fixed, order) = {
        let s = state.borrow();
        let mut rows: Vec<(usize, f32, gtk4::Widget)> = s
            .mounted
            .iter()
            .map(|(idx, c)| (*idx, c.z, c.node.widget.clone()))
            .collect();
        rows.sort_by_key(|r| r.0);
        let zs: Vec<f32> = rows.iter().map(|r| r.1).collect();
        let order: Vec<gtk4::Widget> = runtime_shared::style::z_paint_order(&zs)
            .into_iter()
            .map(|i| rows[i].2.clone())
            .collect();
        (s.fixed.clone(), order)
    };
    crate::view::restack_widgets(fixed.upcast_ref(), &order);
}

/// How many virtualizers hold live state — the per-node-state test seam
/// (`LinuxBackend::per_node_state_counts_for_test`).
pub(crate) fn live_count() -> usize {
    STATES.with(|m| m.borrow().len())
}

/// Free a cell that scrolled out of the window, from a GTK signal callback.
///
/// The backend is usually not borrowed here, but a scroll/resize signal can
/// fire inside a layout pass that holds it; then the free waits for an idle
/// rather than being dropped (a dropped free is exactly the leak this
/// exists to close). The cell is already out of the document and its scope
/// is gone, so nothing observes the delay.
fn free_cell(state: &Rc<RefCell<State>>, cell_id: u64) {
    let backend = state.borrow().backend.clone();
    free_cell_via(backend, cell_id);
}

fn free_cell_via(backend: Weak<RefCell<LinuxBackend>>, cell_id: u64) {
    let Some(rc) = backend.upgrade() else { return };
    let Ok(mut b) = rc.try_borrow_mut() else {
        glib::idle_add_local_once(move || free_cell_via(backend, cell_id));
        return;
    };
    b.free_subtree(cell_id);
}

// =========================================================================
// Internals
// =========================================================================

/// Recycle every mounted cell: detach its widget and drop its scope.
/// Returns the cells' root node ids so the caller can free their state.
fn recycle_all(state: &Rc<RefCell<State>>) -> Vec<u64> {
    let mut s = state.borrow_mut();
    let fixed = s.fixed.clone();
    let release_item = s.callbacks.release_item.clone();
    let mounted = std::mem::take(&mut s.mounted);
    drop(s); // release_item may re-enter the framework; hold no State borrow
    let mut recycled = Vec::with_capacity(mounted.len());
    for (_, cell) in mounted {
        if cell.node.widget.parent().as_ref() == Some(fixed.upcast_ref::<gtk4::Widget>()) {
            fixed.remove(&cell.node.widget);
        }
        (release_item)(cell.scope_id);
        recycled.push(cell.node.id);
    }
    recycled
}

/// Recompute the visible window and reconcile mounted cells against it,
/// repeating while a pass reports a measured row size (Measured lists).
///
/// A reporting pass laid out offsets, the document extent and the window
/// from sizes that no longer hold; the next pass redoes them with the
/// updated `item_size`. Each pass that reports measured some row for the
/// first time at this cross extent, and a row measured at its stored size
/// reports nothing, so this ends within `item_count + 1` passes — the bound
/// only turns a broken invariant into a loud failure instead of a hung UI.
fn resync(state: &Rc<RefCell<State>>) {
    let max_passes = {
        let s = state.borrow();
        if !s.alive {
            return;
        }
        (s.callbacks.item_count)() + 1
    };
    let mut passes = 0usize;
    while resync_pass(state) {
        passes += 1;
        if passes > max_passes {
            if cfg!(debug_assertions) {
                panic!("virtualizer: measured row sizes did not converge after {passes} passes");
            }
            break;
        }
    }
}

/// One windowing pass. Returns whether it reported a measured row size via
/// `set_measured_size` (so `item_size` changed and the caller re-runs it).
fn resync_pass(state: &Rc<RefCell<State>>) -> bool {
    // ---- Read geometry + item metrics under a short borrow ----
    let (horizontal, overscan, main_gap, count, fixed, scrolled, measure_sizes) = {
        let s = state.borrow();
        if !s.alive {
            return false;
        }
        (
            s.horizontal,
            s.overscan,
            s.layout.main_spacing,
            (s.callbacks.item_count)(),
            s.fixed.clone(),
            s.scrolled.clone(),
            s.callbacks.measure_sizes,
        )
    };

    let sizes: Vec<f32> = {
        let s = state.borrow();
        (0..count).map(|i| (s.callbacks.item_size)(i)).collect()
    };
    let inset = state.borrow().inset;

    // Viewport + scroll from the main-axis adjustment; cross extent from
    // the allocated widget size.
    let adj = if horizontal { scrolled.hadjustment() } else { scrolled.vadjustment() };
    let (mut scroll, viewport) = (adj.value() as f32, adj.page_size() as f32);
    let cross = if horizontal { scrolled.height() as f32 } else { scrolled.width() as f32 };

    let anchor = state.borrow().anchor.clone();
    let end_pad = anchor.as_ref().is_some_and(|a| a.is_end()).then_some(viewport);
    let (offsets, total) = place(&sizes, main_gap, inset, end_pad);

    // Size the document so the scrollbar reflects the full content extent.
    if horizontal {
        fixed.set_size_request(total.max(0.0) as i32, -1);
    } else {
        fixed.set_size_request(-1, total.max(0.0) as i32);
    }

    // Nothing measurable yet (pre-allocation) — wait for the next pass.
    if viewport <= 0.0 || cross <= 0.0 {
        return false;
    }

    if let Some(anchor) = &anchor {
        let keys: Vec<ItemKey> = {
            let s = state.borrow();
            (0..count).map(|i| (s.callbacks.item_key)(i)).collect()
        };
        scroll = anchor_pass(state, anchor, &adj, &offsets, &sizes, &keys, scroll, viewport, total);
    }

    let (first, last) = visible_range(&offsets, &sizes, scroll, viewport, overscan);

    // ---- Unmount cells that left the window ----
    let to_unmount: Vec<usize> = {
        let s = state.borrow();
        s.mounted
            .keys()
            .copied()
            .filter(|i| *i < first || *i >= last || *i >= count)
            .collect()
    };
    for idx in to_unmount {
        let cell = state.borrow_mut().mounted.remove(&idx);
        if let Some(cell) = cell {
            if cell.node.widget.parent().as_ref()
                == Some(fixed.upcast_ref::<gtk4::Widget>())
            {
                fixed.remove(&cell.node.widget);
            }
            let release = state.borrow().callbacks.release_item.clone();
            (release)(cell.scope_id);
            // The row's scope is gone; free what the backend kept for it.
            free_cell(state, cell.node.id);
        }
    }

    // ---- Mount cells that entered the window ----
    let mut mounted_any = false;
    let mut reported = false;
    for idx in first..last {
        let already = state.borrow().mounted.get(&idx).map(|c| {
            let stale = c.measured_cross.map_or(true, |m| (m - cross).abs() > MEASURE_EPSILON);
            (c.node.id, c.scope_id, stale)
        });
        if let Some((node_id, scope_id, stale)) = already {
            // A row measured at another cross extent (the list was resized)
            // may wrap differently: measure it again.
            if measure_sizes && stale {
                let (measured_cross, did_report) =
                    measure_cell(state, node_id, scope_id, horizontal, cross, sizes[idx]);
                if let Some(c) = state.borrow_mut().mounted.get_mut(&idx) {
                    c.measured_cross = measured_cross;
                }
                reported |= did_report;
            }
            // Re-position (offsets can shift when earlier item sizes vary).
            reposition(state, idx, &offsets, &sizes, cross);
            continue;
        }
        // `mount_item` re-enters the framework (borrows the backend), so
        // hold no State/backend borrow across it.
        let mount_item = state.borrow().callbacks.mount_item.clone();
        let (node, scope_id) = (mount_item)(idx);
        // The row was styled during `mount_item`'s realize, before it was
        // a mounted cell, so `cell_z_changed` could not record its z.
        // Read it now: `mount_item` just borrowed the backend mutably and
        // returned, so nothing up the stack holds it.
        let z = state
            .borrow()
            .backend
            .upgrade()
            .map_or(0.0, |b| b.borrow().node_z(node.id));

        // Measure before the box layout below: `measure_main` leaves the
        // subtree framed at its max-content size, and the box layout is what
        // must stand at the end of the pass.
        let measured_cross = if measure_sizes {
            let (measured_cross, did_report) =
                measure_cell(state, node.id, scope_id, horizontal, cross, sizes[idx]);
            reported |= did_report;
            measured_cross
        } else {
            None
        };

        // Parent into the document + lay the cell subtree out.
        let (x, y, w, h) = cell_box(state, idx, &offsets, &sizes, cross);
        fixed.put(&node.widget, x as f64, y as f64);
        size_and_layout(state, &node, (x, y, w, h));

        state
            .borrow_mut()
            .mounted
            .insert(idx, MountedCell { node, scope_id, z, measured_cross, size: (w, h) });
        mounted_any = true;
    }
    if mounted_any {
        restack(state);
    }
    reported
}

/// The anchor's part of a windowing pass (see "End anchoring"); returns
/// the scroll the window is computed at.
#[allow(clippy::too_many_arguments)]
fn anchor_pass(
    state: &Rc<RefCell<State>>,
    anchor: &PassAnchor,
    adj: &gtk4::Adjustment,
    offsets: &[f32],
    sizes: &[f32],
    keys: &[ItemKey],
    scroll: f32,
    viewport: f32,
    content: f32,
) -> f32 {
    let geometry = |offset| OffsetsGeometry { offsets, sizes, keys, offset, viewport, content };
    anchor.pass(
        geometry,
        scroll,
        viewport,
        content,
        |target| {
            state.borrow_mut().restoring = true;
            adj.set_value(target as f64);
            state.borrow_mut().restoring = false;
            adj.value() as f32
        },
        // The adjustment still has the old document's range until GTK
        // allocates the new size: a restore may have been clamped by it.
        || (adj.upper() as f32 - content.max(viewport)).abs() <= 0.5,
    )
}

/// Measure a mounted row's main-axis size at the cross extent `cross` and,
/// if it differs from `in_use` (the size this pass placed it with) by more
/// than [`MEASURE_EPSILON`], report it through `set_measured_size`.
///
/// Returns `(measured_at, reported)`: the cross extent the row was measured
/// at, or `None` when it could not be measured now — the backend was
/// borrowed (a scroll/resize signal fired inside a layout pass), in which
/// case one idle re-pass is queued to measure it.
///
/// `set_measured_size` only stores the size, so calling it here, inside
/// the pass and with no `State` borrow held, is safe; the caller re-runs
/// the window to apply it.
fn measure_cell(
    state: &Rc<RefCell<State>>,
    node_id: u64,
    scope_id: u64,
    horizontal: bool,
    cross: f32,
    in_use: f32,
) -> (Option<f32>, bool) {
    let backend = state.borrow().backend.clone();
    let Some(rc) = backend.upgrade() else { return (None, false) };
    let measured = match rc.try_borrow_mut() {
        Ok(mut b) => {
            let Some(layout) = b.nodes.get(&node_id).map(|n| n.layout) else {
                // Not a backend node: nothing to measure, now or later.
                return (Some(cross), false);
            };
            // Same pre-pass step as every layout pass: a text area whose
            // content changed must re-measure instead of serving its cache.
            b.flush_text_area_dirty();
            b.layout.measure_main(layout, horizontal, cross)
        }
        Err(_) => {
            schedule_measure_retry(state);
            return (None, false);
        }
    };
    if (measured - in_use).abs() <= MEASURE_EPSILON {
        return (Some(cross), false);
    }
    let report = state.borrow().callbacks.set_measured_size.clone();
    (report)(scope_id, measured);
    (Some(cross), true)
}

/// The main layout pass's step for virtualizer rows (see the module docs,
/// "Rows whose content changes after mount"): lay out again, at its cell's
/// box, every mounted row whose Taffy root is dirty, and in a Measured list
/// queue a report for each whose re-measured size left its slot.
///
/// Runs inside `run_layout` with `b` mutably borrowed, so it touches only
/// Taffy and this module's state — no framework callback, no `resync`.
/// A virtualizer whose state is borrowed right now (a pass of its own is
/// on the stack) is skipped; that pass lays its rows out itself.
pub(crate) fn relayout_dirty_rows(b: &mut LinuxBackend) {
    let states: Vec<Rc<RefCell<State>>> =
        STATES.with(|m| m.borrow().values().cloned().collect());
    for state in states {
        let Ok(mut s) = state.try_borrow_mut() else { continue };
        if !s.alive {
            continue;
        }
        let (horizontal, measure_sizes) = (s.horizontal, s.callbacks.measure_sizes);
        let mut reports = Vec::new();
        for cell in s.mounted.values() {
            let (w, h) = cell.size;
            if w <= 0.0 || h <= 0.0 {
                continue;
            }
            let Some(layout) = b.nodes.get(&cell.node.id).map(|n| n.layout) else {
                continue;
            };
            if !b.layout.is_dirty(layout) {
                continue;
            }
            if measure_sizes {
                let (main, cross) = if horizontal { (w, h) } else { (h, w) };
                let measured = b.layout.measure_main(layout, horizontal, cross);
                if (measured - main).abs() > MEASURE_EPSILON {
                    reports.push((cell.scope_id, measured));
                }
            }
            // After `measure_main` too: it leaves the subtree framed at its
            // max-content size, and the frame write that follows this step
            // must see the box layout.
            b.layout.compute(layout, w, h);
        }
        if reports.is_empty() {
            continue;
        }
        let queue = s.pending_reports.is_empty();
        s.pending_reports.extend(reports);
        drop(s);
        if queue {
            let st = state.clone();
            // `HIGH_IDLE`, like `data_changed`: ahead of GTK's next
            // resize/redraw, so the respaced rows are what gets painted.
            glib::idle_add_local_full(glib::Priority::HIGH_IDLE, move || {
                report_remeasured(&st);
                glib::ControlFlow::Break
            });
        }
    }
}

/// The deferred half of [`relayout_dirty_rows`]: report the queued sizes,
/// then re-window so offsets, extent and the visible range use them.
fn report_remeasured(state: &Rc<RefCell<State>>) {
    let (reports, report) = {
        let mut s = state.borrow_mut();
        let reports = std::mem::take(&mut s.pending_reports);
        if !s.alive {
            return;
        }
        (reports, s.callbacks.set_measured_size.clone())
    };
    // A row released since the step queued it is unknown to the vocabulary
    // by now; it ignores that scope id.
    for (scope_id, size) in reports {
        (report)(scope_id, size);
    }
    resync(state);
}

/// Queue one idle [`resync`] to measure rows a pass could not (see
/// [`measure_cell`]). Coalesced: rows left unmeasured meanwhile ride on it.
fn schedule_measure_retry(state: &Rc<RefCell<State>>) {
    {
        let mut s = state.borrow_mut();
        if s.measure_retry_pending {
            return;
        }
        s.measure_retry_pending = true;
    }
    let st = state.clone();
    glib::idle_add_local_once(move || {
        st.borrow_mut().measure_retry_pending = false;
        resync(&st);
    });
}

/// Compute a cell's `(x, y, w, h)` box in the document from the axis.
fn cell_box(
    state: &Rc<RefCell<State>>,
    idx: usize,
    offsets: &[f32],
    sizes: &[f32],
    cross: f32,
) -> (f32, f32, f32, f32) {
    let horizontal = state.borrow().horizontal;
    let main = offsets[idx];
    let extent = sizes[idx].max(0.0);
    if horizontal {
        (main, 0.0, extent, cross)
    } else {
        (0.0, main, cross, extent)
    }
}

/// Move an already-mounted cell to its current box (offsets shift when a
/// preceding variable-size item changes) and re-lay it out.
fn reposition(
    state: &Rc<RefCell<State>>,
    idx: usize,
    offsets: &[f32],
    sizes: &[f32],
    cross: f32,
) {
    let (x, y, w, h) = cell_box(state, idx, offsets, sizes, cross);
    let widget = state
        .borrow()
        .mounted
        .get(&idx)
        .map(|c| c.node.widget.clone());
    let Some(widget) = widget else { return };
    state.borrow().fixed.move_(&widget, x as f64, y as f64);
    let node = state.borrow_mut().mounted.get_mut(&idx).map(|c| {
        c.size = (w, h);
        c.node.clone()
    });
    if let Some(node) = node {
        size_and_layout(state, &node, (x, y, w, h));
    }
}

/// Pin a cell's box size, run the detached layout pass over its subtree so
/// its descendants get framed, then record the cell's slot `(x, y)` as the
/// row root's frame origin.
///
/// The slot must go through the backend, not just `Fixed::put`/`move_`:
/// the layout pass frames the row root at `(0, 0)` (it is its own Taffy
/// root) and writes that frame as the root's `GtkFixed` child transform,
/// which REPLACES the position `put`/`move_` set — every row would land
/// on the first row's slot. `place_detached_root` records the slot as the
/// root's `detached_origin`, so this pass and every later main layout pass
/// (which re-frames detached roots too) compose it with the row root's own
/// transform.
fn size_and_layout(state: &Rc<RefCell<State>>, node: &LinuxNode, (x, y, w, h): (f32, f32, f32, f32)) {
    let (wi, hi) = (w.round().max(0.0) as i32, h.round().max(0.0) as i32);
    if let Some(v) = node.widget.downcast_ref::<IdealystView>() {
        v.set_layout_size(wi, hi);
    } else {
        node.widget.set_size_request(wi, hi);
    }
    let backend = state.borrow().backend.clone();
    if let Some(b) = backend.upgrade() {
        if let Ok(mut b) = b.try_borrow_mut() {
            b.layout_detached_root(node.id, w, h, None);
            b.place_detached_root(node.id, x, y);
        }
    }
}

#[cfg(test)]
mod tests {
    //! Pure windowing-math tests — no GTK context needed.
    use super::*;

    #[test]
    fn cumulative_offsets_include_gaps() {
        let (offs, total) = cumulative(&[10.0, 20.0, 30.0], 5.0);
        // 0 ; 10+5 ; 15+20+5 = 40. total = 40 + 30 = 70.
        assert_eq!(offs, vec![0.0, 15.0, 40.0]);
        assert_eq!(total, 70.0);
    }

    #[test]
    fn cumulative_no_gap_is_prefix_sum() {
        let (offs, total) = cumulative(&[40.0, 40.0, 40.0], 0.0);
        assert_eq!(offs, vec![0.0, 40.0, 80.0]);
        assert_eq!(total, 120.0);
    }

    /// #2866: the insets are scroll range around the rows, and an
    /// end-anchored list's short content sits against the end inset.
    #[test]
    fn place_counts_the_content_inset_and_pads_against_it() {
        let inset = ContentInset::new(10.0, 60.0);
        let (offs, total) = place(&[40.0, 40.0], 4.0, inset, None);
        assert_eq!(offs, vec![10.0, 54.0]);
        assert_eq!(total, 10.0 + 84.0 + 60.0);
        // End-anchored in a 400 viewport: the last row ends 60 above it.
        let (offs, total) = place(&[40.0, 40.0], 4.0, inset, Some(400.0));
        assert_eq!(offs[1] + 40.0, 400.0 - 60.0);
        assert_eq!(total, 400.0, "the pad adds no scroll range");
        // Content longer than the viewport: no pad.
        let (offs, total) = place(&[300.0, 300.0], 0.0, inset, Some(400.0));
        assert_eq!(offs, vec![10.0, 310.0]);
        assert_eq!(total, 670.0);
    }

    #[test]
    fn visible_range_selects_only_intersecting_items() {
        // 100 items of 40px, no gap, no overscan.
        let sizes: Vec<f32> = vec![40.0; 100];
        let (offs, _) = cumulative(&sizes, 0.0);
        // Viewport [0, 200): items 0..5 (0,40,80,120,160 fully or partly in).
        let (first, last) = visible_range(&offs, &sizes, 0.0, 200.0, 0.0);
        assert_eq!((first, last), (0, 5));
        // Scrolled to 400: window [400,600) → items 10..15.
        let (first, last) = visible_range(&offs, &sizes, 400.0, 200.0, 0.0);
        assert_eq!((first, last), (10, 15));
    }

    #[test]
    fn visible_range_expands_by_overscan() {
        let sizes: Vec<f32> = vec![40.0; 100];
        let (offs, _) = cumulative(&sizes, 0.0);
        // overscan 1.0 pads one viewport (200px) each side.
        // scroll 400, viewport 200 → window [200, 800) → items 5..20.
        let (first, last) = visible_range(&offs, &sizes, 400.0, 200.0, 1.0);
        assert_eq!((first, last), (5, 20));
    }

    #[test]
    fn visible_range_clamps_top_at_zero() {
        let sizes: Vec<f32> = vec![40.0; 100];
        let (offs, _) = cumulative(&sizes, 0.0);
        // Near the top with overscan: window can't go negative → starts at 0.
        let (first, _last) = visible_range(&offs, &sizes, 40.0, 200.0, 1.0);
        assert_eq!(first, 0);
    }

    #[test]
    fn visible_range_empty_or_unmeasured_is_zero() {
        assert_eq!(visible_range(&[], &[], 0.0, 200.0, 0.0), (0, 0));
        let sizes = vec![40.0; 3];
        let (offs, _) = cumulative(&sizes, 0.0);
        // Zero viewport → nothing visible yet.
        assert_eq!(visible_range(&offs, &sizes, 0.0, 0.0, 0.0), (0, 0));
    }
}
