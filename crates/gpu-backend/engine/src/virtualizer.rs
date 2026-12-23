//! `flat_list` / `virtualizer` on the GPU engine: a scrolling, windowed
//! list.
//!
//! # Shape
//!
//! `create_virtualizer` returns a `ScrollView` (the node the author
//! styles, the scroller the host's wheel and drag routing, momentum,
//! clipping and scrollbars already serve) holding one content node, a
//! `NodeKind::Virtualizer`, whose explicit main-axis size is the whole
//! list's extent. Only the rows near the viewport are mounted, as the
//! content node's direct children, so a row root's `z_index` orders it
//! against its neighbours and the hit-walks see the rows themselves.
//!
//! The content node is a CSS grid the backend owns. Vertically its
//! columns are the lanes (`Fr(1)` each) and a leading spacer spanning
//! every column stands in for the unmounted lines above the window.
//! Horizontally the grid is transposed: a spacer column, one column per
//! mounted line and a trailing flexible column that takes the rest of the
//! extent, the rows mounted lane by lane, with empty filler cells in the
//! spacer and trailing columns and where the last line is short. A row's main-axis size is its
//! content's (`ItemSize::Measured`) or its slot's
//! (`ItemSize::Known`, [`LayoutTree::set_backend_size`]).
//!
//! # The frame
//!
//! Rows mount and release from the renderer, around its layout pass, with
//! the backend unborrowed (`mount_item` realizes through it):
//!
//! 1. [`before_layout`]: a data change re-reads count, keys and sizes and
//!    remounts every row (a full refill: row state does not survive a data
//!    change here, see the shared virtualizer docs); requested scrolls are
//!    applied; the window `[offset - overscan, offset + viewport +
//!    overscan]` is mounted and the grid written.
//! 2. layout.
//! 3. [`after_layout`]: the viewport and every `Measured` row's size are
//!    read back. A change moves the scroll offset so the reader's place
//!    holds (below), re-windows, and asks for one more layout pass, all
//!    before the frame is drawn: a row is never painted at its estimate.
//!
//! # Keeping the reader's place
//!
//! Around every geometry change (data, a measured size, the lane count, a
//! resize) the list keeps what is in view where it is. A `Start` list
//! keeps the first row in view at its place on screen, and a list at its
//! end stays at its end, as on web. An `End` list
//! (`ListAnchor::End`) follows `runtime_shared::primitives::virtualizer_anchor`
//! through its `AnchorDriver`: open at the end, pinned stays pinned,
//! otherwise the last row in view holds, short content sits at the end.
//! `on_start_reached` / `on_at_end` are sampled after each change and on
//! each frame the reader's scrolling moved the list.
//!
//! [`LayoutTree::set_backend_size`]: runtime_layout::LayoutTree::set_backend_size

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::rc::{Rc, Weak};

use runtime_shared::primitives::virtualizer::{ContentInset, ItemKey, VirtualLayout};
use runtime_shared::primitives::virtualizer_anchor::{
    self as anchor_policy, AnchorDriver, AnchorGeometry, EdgeCallbacks, EdgeEvents, RowSpan,
    VirtualizerAnchor,
};
use runtime_shared::{
    AlignContent, AlignItems, DisplayKind, GridPlacement, JustifyContent, Length, StyleRules,
    Tokenized, TrackSize,
};

use crate::backend_impl::WgpuBackend;
use crate::node::{new_node, NodeData, NodeKind, WgpuNode};

/// The callbacks a mounted list calls; dropped on release, which frees
/// the handler's row registry with them.
#[derive(Clone)]
struct Callbacks {
    count: Rc<dyn Fn() -> usize>,
    key: Rc<dyn Fn(usize) -> ItemKey>,
    size: Rc<dyn Fn(usize) -> f32>,
    measure: bool,
    mount: Rc<dyn Fn(usize) -> (WgpuNode, u64)>,
    release: Rc<dyn Fn(u64)>,
    set_measured: Rc<dyn Fn(ItemKey, f32)>,
}

struct Row {
    node: WgpuNode,
    scope: u64,
}

/// A scroll the author asked for before the list could place it (no
/// data or no viewport yet), applied by the next [`before_layout`].
#[derive(Clone, Copy, Debug, PartialEq)]
enum Pending {
    Offset(f32),
    Index(usize),
    End,
}

/// The reader's place in a `Start` list across one geometry change.
#[derive(Clone, Copy, Debug)]
enum StartAnchor {
    /// At the end of content that scrolls: stay at the end.
    AtEnd,
    /// The first row in view, and how far the viewport's leading edge is
    /// past that row's leading edge.
    Row { key: ItemKey, past: f32 },
}

/// One list's state. Shared (`Rc`) between the content node, the handle
/// and the frame passes, so none of them holds a node borrow across a
/// framework callback.
pub struct VirtState {
    cb: Option<Callbacks>,
    layout: VirtualLayout,
    overscan: f32,
    horizontal: bool,
    /// The `ScrollView` the author holds.
    scroller: Weak<RefCell<NodeData>>,

    // --- data model ---
    count: usize,
    keys: Vec<ItemKey>,
    index_of: HashMap<ItemKey, usize>,
    /// Main-axis size per index: measured, else the author's size.
    sizes: Vec<f32>,
    /// Measured sizes by key, kept across data changes.
    measured: HashMap<ItemKey, f32>,
    lanes: usize,
    /// Leading edge of each line, plus one past the last: `starts[n]` is
    /// the total extent including one trailing `main_spacing`.
    starts: Vec<f32>,
    data_dirty: bool,

    // --- mounted window ---
    rows: BTreeMap<usize, Row>,
    spacer: WgpuNode,
    fillers: Vec<WgpuNode>,
    /// The grid last written, so an unchanged frame writes nothing.
    written: Option<Written>,

    // --- geometry from the last layout ---
    viewport: f32,
    cross: f32,
    /// The content node's leading offset inside the scroller (padding).
    lead: f32,
    laid_out: bool,
    /// Leading pad of an `End` list whose content is shorter than its
    /// viewport (rule 4).
    end_pad: f32,
    /// The author's `ContentInset`: scroll range before the first line
    /// (with the end pad, in the content's leading padding) and after the
    /// last (in its extent).
    inset: ContentInset,
    /// An inset set since the last layout, applied by [`after_layout`]
    /// after it captures the reader's place under the old one.
    pending_inset: Option<ContentInset>,
    /// A live layout and overscan, applied the same way.
    pending_layout: Option<(VirtualLayout, f32)>,
    /// Offset at the last edge sample, to tell the reader's scrolling
    /// from a still frame.
    sampled_offset: f32,

    pending: Option<Pending>,
    driver: Option<AnchorDriver>,
}

#[derive(PartialEq)]
struct Written {
    content: StyleRules,
    spacer: f32,
    children: Vec<*const RefCell<NodeData>>,
}

impl VirtState {
    /// The backend's own grid cells: the spacer and the filler cells.
    pub(crate) fn grid_nodes(&self) -> Vec<WgpuNode> {
        std::iter::once(self.spacer.clone()).chain(self.fillers.iter().cloned()).collect()
    }

    fn lines(&self) -> usize {
        self.count.div_ceil(self.lanes.max(1))
    }

    fn spacing(&self) -> f32 {
        self.layout.main_spacing
    }

    /// The rows' extent along the main axis, without the end pad.
    fn total(&self) -> f32 {
        let n = self.lines();
        if n == 0 {
            0.0
        } else {
            self.starts[n] - self.spacing()
        }
    }

    /// The scroll content's extent in the scroller's own frame: what the
    /// host clamps against (padding before the content counts, as in
    /// `scroll_content_extent`), the insets included.
    fn content_extent(&self) -> f32 {
        self.base() + self.total() + self.inset.end
    }

    /// Where line 0 starts in the scroller's frame: past the padding, the
    /// end pad and the start inset.
    fn base(&self) -> f32 {
        self.lead + self.end_pad + self.inset.start
    }

    fn line_of(&self, index: usize) -> usize {
        index / self.lanes.max(1)
    }

    /// Recompute `starts` from `sizes` (a line is as long as its longest
    /// item).
    fn relay_lines(&mut self) {
        let lanes = self.lanes.max(1);
        let n = self.lines();
        let mut starts = Vec::with_capacity(n + 1);
        let mut at = 0.0_f32;
        for line in 0..n {
            starts.push(at);
            let lo = line * lanes;
            let hi = (lo + lanes).min(self.count);
            let size = self.sizes[lo..hi].iter().copied().fold(0.0_f32, f32::max);
            at += size + self.spacing();
        }
        starts.push(at);
        self.starts = starts;
    }

    /// Where `index`'s row starts, in the scroller's frame.
    fn row_start(&self, index: usize) -> f32 {
        self.base() + self.starts[self.line_of(index)]
    }

    /// Where `scroll_to_index` scrolls: the row just past the start inset,
    /// clear of whatever the inset makes room for, as on every backend.
    fn index_offset(&self, index: usize) -> f32 {
        self.row_start(index) - self.inset.start
    }

    fn max_offset(&self) -> f32 {
        anchor_policy::max_offset(self.viewport, self.content_extent())
    }

    fn start_capture(&self, offset: f32) -> Option<StartAnchor> {
        if self.lines() == 0 || !self.laid_out {
            return None;
        }
        if self.content_extent() > self.viewport
            && anchor_policy::is_at_end(offset, self.viewport, self.content_extent())
            && offset > 0.0
        {
            return Some(StartAnchor::AtEnd);
        }
        let top = offset - self.base();
        // The last line starting at or before the viewport's top.
        let line = self.starts[..self.lines()].partition_point(|s| *s <= top).max(1) - 1;
        let index = line * self.lanes.max(1);
        Some(StartAnchor::Row { key: self.keys[index], past: top - self.starts[line] })
    }

    fn start_restore(&self, anchor: StartAnchor) -> Option<f32> {
        let target = match anchor {
            StartAnchor::AtEnd => self.max_offset(),
            StartAnchor::Row { key, past } => {
                let index = *self.index_of.get(&key)?;
                self.row_start(index) + past
            }
        };
        Some(target.clamp(0.0, self.max_offset()))
    }

    /// The lines to mount for `offset`: the viewport plus `overscan`
    /// viewports either side.
    fn window(&self, offset: f32) -> (usize, usize) {
        let n = self.lines();
        if n == 0 {
            return (0, 0);
        }
        let extra = self.viewport * self.overscan.max(0.0);
        let base = self.base();
        let lo = offset - base - extra;
        let hi = offset - base + self.viewport + extra;
        let first = self.starts[..n].partition_point(|s| *s <= lo).max(1) - 1;
        let last = self.starts[..n].partition_point(|s| *s < hi).max(first + 1);
        (first, last.min(n))
    }
}

/// The scroll geometry the anchor policy reads, from the model.
struct Geometry<'a> {
    s: &'a VirtState,
    offset: f32,
}

impl AnchorGeometry for Geometry<'_> {
    fn offset(&self) -> f32 {
        self.offset
    }
    fn viewport(&self) -> f32 {
        self.s.viewport
    }
    fn content(&self) -> f32 {
        self.s.content_extent()
    }
    fn rows(&self) -> Vec<RowSpan> {
        self.s
            .rows
            .keys()
            .map(|&i| {
                let start = self.s.row_start(i);
                RowSpan { key: self.s.keys[i], start, end: start + self.s.sizes[i] }
            })
            .collect()
    }
    fn row_end(&self, key: ItemKey) -> Option<f32> {
        let i = *self.s.index_of.get(&key)?;
        Some(self.s.row_start(i) + self.s.sizes[i])
    }
    /// From the model, as `row_end`: a held row may be outside the window.
    fn row_start(&self, key: ItemKey) -> Option<f32> {
        let i = *self.s.index_of.get(&key)?;
        Some(self.s.row_start(i))
    }
}

fn state_of(node: &WgpuNode) -> Option<Rc<RefCell<VirtState>>> {
    match &node.borrow().kind {
        NodeKind::Virtualizer { state, .. } => Some(state.clone()),
        NodeKind::ScrollView { .. } => node.borrow().children.first().and_then(state_of),
        _ => None,
    }
}

/// The scroller's offset along the list's axis.
fn main_offset(scroller: &WgpuNode, horizontal: bool) -> f32 {
    match &scroller.borrow().kind {
        NodeKind::ScrollView { offset_x, offset_y, .. } => {
            if horizontal {
                *offset_x
            } else {
                *offset_y
            }
        }
        _ => 0.0,
    }
}

/// Move the scroller to `to` along the list's axis and tell the author's
/// `on_scroll`. Call with no borrow held: `on_scroll` is author code.
fn set_main_offset(scroller: &WgpuNode, horizontal: bool, to: f32) {
    {
        let mut n = scroller.borrow_mut();
        let NodeKind::ScrollView { offset_x, offset_y, .. } = &mut n.kind else { return };
        let slot = if horizontal { offset_x } else { offset_y };
        if (*slot - to).abs() < f32::EPSILON {
            return;
        }
        *slot = to;
    }
    crate::node::fire_on_scroll(scroller);
    crate::scheduler::request_redraw();
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn create(
    b: &mut WgpuBackend,
    callbacks: runtime_shared::VirtualizerCallbacks<WgpuNode>,
    overscan: f32,
    layout: VirtualLayout,
    a11y: &runtime_shared::accessibility::AccessibilityProps,
) -> WgpuNode {
    let horizontal = layout.axis.is_horizontal();
    let axis = if horizontal {
        runtime_shared::ScrollAxis::Horizontal
    } else {
        runtime_shared::ScrollAxis::Vertical
    };
    let runtime_shared::VirtualizerCallbacks {
        item_count,
        item_key,
        item_size,
        measure_sizes,
        mount_item,
        release_item,
        set_measured_size,
        on_scroll,
        item_changed: _,
    } = callbacks;
    let mut scroller = b.create_scroll_view_impl(axis, on_scroll, a11y);
    let spacer = new_node(NodeKind::View, b.layout.new_node());
    let state = Rc::new(RefCell::new(VirtState {
        cb: Some(Callbacks {
            count: item_count,
            key: item_key,
            size: item_size,
            measure: measure_sizes,
            mount: mount_item,
            release: release_item,
            set_measured: set_measured_size,
        }),
        layout,
        overscan,
        horizontal,
        scroller: Rc::downgrade(&scroller),
        count: 0,
        keys: Vec::new(),
        index_of: HashMap::new(),
        sizes: Vec::new(),
        measured: HashMap::new(),
        lanes: 1,
        starts: vec![0.0],
        data_dirty: true,
        rows: BTreeMap::new(),
        spacer,
        fillers: Vec::new(),
        written: None,
        viewport: 0.0,
        cross: 0.0,
        lead: 0.0,
        laid_out: false,
        end_pad: 0.0,
        inset: ContentInset::default(),
        pending_inset: None,
        pending_layout: None,
        sampled_offset: 0.0,
        pending: None,
        driver: None,
    }));
    let content = new_node(NodeKind::Virtualizer { horizontal, state }, b.layout.new_node());
    b.roots.push(content.clone());
    b.insert_impl(&mut scroller, content.clone());
    b.virtualizers.push(Rc::downgrade(&content));
    crate::scheduler::request_redraw();
    scroller
}

/// The data changed: refill on the next frame.
pub(crate) fn data_changed(scroller: &WgpuNode) {
    if let Some(s) = state_of(scroller) {
        s.borrow_mut().data_dirty = true;
        crate::scheduler::request_redraw();
    }
}

/// `set_virtualizer_content_inset`: applied by the next frame's layout
/// step, which treats it as a geometry change (captured under the old
/// inset, restored under the new one).
pub(crate) fn set_content_inset(scroller: &WgpuNode, inset: ContentInset) {
    if let Some(s) = state_of(scroller) {
        s.borrow_mut().pending_inset = Some(inset);
        crate::scheduler::request_redraw();
    }
}

/// A live `overscan`, `lanes`, `gap` or `spacing` (the axis is fixed at
/// creation): a geometry change for the next frame's layout step, which
/// holds the reader's place across it.
pub(crate) fn set_layout(scroller: &WgpuNode, layout: VirtualLayout, overscan: f32) {
    if let Some(s) = state_of(scroller) {
        s.borrow_mut().pending_layout = Some((layout, overscan));
        crate::scheduler::request_redraw();
    }
}

/// A live `start_reached_threshold`, for a list that watches its start.
pub(crate) fn set_start_threshold(scroller: &WgpuNode, px: f32) {
    if let Some(s) = state_of(scroller) {
        if let Some(driver) = s.borrow_mut().driver.as_mut() {
            driver.set_start_threshold(px);
        }
    }
}

pub(crate) fn configure_anchor(scroller: &WgpuNode, config: VirtualizerAnchor) {
    if let Some(s) = state_of(scroller) {
        s.borrow_mut().driver = Some(AnchorDriver::new(config));
    }
}

/// The list's scope is going away: drop the callbacks (and with them the
/// handler's row registry) so nothing mounts or reports again.
pub(crate) fn release(scroller: &WgpuNode) {
    if let Some(s) = state_of(scroller) {
        let mut s = s.borrow_mut();
        s.cb = None;
        s.driver = None;
        s.rows.clear();
        s.pending = None;
    }
}

/// Every live list of `rc`, pruning the dead.
fn live(rc: &Rc<RefCell<WgpuBackend>>) -> Vec<WgpuNode> {
    let mut b = rc.borrow_mut();
    b.virtualizers.retain(|w| w.strong_count() > 0);
    b.virtualizers.iter().filter_map(Weak::upgrade).collect()
}

/// Step 1 of the frame: refill, apply requested scrolls, mount the
/// window and write the grid. Runs with `rc` unborrowed.
pub(crate) fn before_layout(rc: &Rc<RefCell<WgpuBackend>>) {
    for content in live(rc) {
        let _ = sync(rc, &content);
    }
}

/// Step 3 of the frame: read the layout back. `true` when the frame needs
/// another layout pass (the list re-windowed or moved rows).
pub(crate) fn after_layout(rc: &Rc<RefCell<WgpuBackend>>) -> bool {
    let mut again = false;
    for content in live(rc) {
        again |= read_back(rc, &content);
    }
    again
}

fn sync(rc: &Rc<RefCell<WgpuBackend>>, content: &WgpuNode) -> bool {
    let Some(state) = state_of(content) else { return false };
    let (cb, scroller, horizontal) = {
        let s = state.borrow();
        let Some(cb) = s.cb.clone() else { return false };
        let Some(scroller) = s.scroller.upgrade() else { return false };
        (cb, scroller, s.horizontal)
    };
    let offset = main_offset(&scroller, horizontal);

    // Data: re-read the model and remount every row, keeping the
    // reader's place.
    if state.borrow().data_dirty {
        let start_anchor = {
            let mut s = state.borrow_mut();
            s.data_dirty = false;
            let start = s.start_capture(offset);
            before_change(&mut s, offset);
            start
        };
        let count = (cb.count)();
        let keys: Vec<ItemKey> = (0..count).map(|i| (cb.key)(i)).collect();
        let authored: Vec<f32> = (0..count).map(|i| (cb.size)(i)).collect();
        let released: Vec<Row> = {
            let mut s = state.borrow_mut();
            s.count = count;
            s.index_of = keys.iter().enumerate().map(|(i, k)| (*k, i)).collect();
            s.sizes = keys
                .iter()
                .zip(authored)
                .map(|(k, a)| if cb.measure { s.measured.get(k).copied().unwrap_or(a) } else { a })
                .collect();
            s.keys = keys;
            s.relay_lines();
            std::mem::take(&mut s.rows).into_values().collect()
        };
        for row in released {
            unmount(rc, content, row, &cb);
        }
        restore(&state, &scroller, start_anchor);
    }

    // Requested scrolls, once there is something to place them against.
    let pending = {
        let s = state.borrow();
        if s.laid_out { s.pending } else { None }
    };
    if let Some(p) = pending {
        let target = {
            let mut s = state.borrow_mut();
            s.pending = None;
            let max = s.max_offset();
            match p {
                Pending::Offset(o) => o.clamp(0.0, max),
                Pending::Index(i) if s.count > 0 => s.index_offset(i.min(s.count - 1)).clamp(0.0, max),
                Pending::Index(_) => 0.0,
                Pending::End => max,
            }
        };
        set_main_offset(&scroller, horizontal, target);
    }

    // Mount the window, release what left it.
    let offset = main_offset(&scroller, horizontal);
    let (wanted, leaving) = {
        let mut s = state.borrow_mut();
        let (first, last) = s.window(offset);
        let lanes = s.lanes.max(1);
        let lo = first * lanes;
        let hi = (last * lanes).min(s.count);
        let leaving: Vec<usize> = s.rows.keys().copied().filter(|i| *i < lo || *i >= hi).collect();
        let leaving: Vec<Row> = leaving.into_iter().filter_map(|i| s.rows.remove(&i)).collect();
        let wanted: Vec<usize> = (lo..hi).filter(|i| !s.rows.contains_key(i)).collect();
        (wanted, leaving)
    };
    let moved = !leaving.is_empty() || !wanted.is_empty();
    for row in leaving {
        let _t = crate::phase_timer::PhaseTimer::start("virt_unmount_row");
        unmount(rc, content, row, &cb);
    }
    for index in wanted {
        // Framework callback: backend and state unborrowed.
        let _t = crate::phase_timer::PhaseTimer::start("virt_mount_row");
        let (node, scope) = (cb.mount)(index);
        let size = state.borrow().sizes.get(index).copied();
        {
            let mut b = rc.borrow_mut();
            b.roots.retain(|n| !Rc::ptr_eq(n, &node));
            if !cb.measure {
                let layout = node.borrow().layout;
                b.layout.set_backend_size(layout, horizontal, size);
            }
        }
        state.borrow_mut().rows.insert(index, Row { node, scope });
    }
    write_grid(rc, content, &state) || moved
}

/// `AnchorDriver::before_change` against the model as it is now.
fn before_change(s: &mut VirtState, offset: f32) {
    if let Some(mut d) = s.driver.take() {
        d.before_change(&Geometry { s, offset });
        s.driver = Some(d);
    }
}

/// Restore the reader's place after a geometry change of the model.
fn restore(state: &Rc<RefCell<VirtState>>, scroller: &WgpuNode, start: Option<StartAnchor>) {
    let (horizontal, target) = {
        let s = state.borrow();
        if !s.laid_out {
            (s.horizontal, None)
        } else {
            let offset = main_offset(scroller, s.horizontal);
            let target = match s.driver.as_ref() {
                Some(d) if d.is_end() => d.restore_target(&Geometry { s: &s, offset }),
                // A start list holding a row (`hold_leading`) restores to
                // it, and keeps no first row of its own meanwhile.
                Some(d) if d.holds_row() => d.restore_target(&Geometry { s: &s, offset }),
                _ => start.and_then(|a| s.start_restore(a)),
            };
            (s.horizontal, target.filter(|t| (t - offset).abs() >= 0.5))
        }
    };
    if let Some(t) = target {
        set_main_offset(scroller, horizontal, t);
    }
}

/// Detach a row from the grid, release its scope, free its subtree.
fn unmount(rc: &Rc<RefCell<WgpuBackend>>, content: &WgpuNode, row: Row, cb: &Callbacks) {
    {
        let mut b = rc.borrow_mut();
        let parent = content.borrow().layout;
        let child = row.node.borrow().layout;
        if content.borrow().children.iter().any(|c| Rc::ptr_eq(c, &row.node)) {
            b.layout.remove_child(parent, child);
            content.borrow_mut().children.retain(|c| !Rc::ptr_eq(c, &row.node));
        }
    }
    // Framework callback — backend unborrowed. Release before freeing the
    // Taffy slots: the scope's cleanups unregister theme-cohort entries
    // that point at them.
    (cb.release)(row.scope);
    let b = &mut *rc.borrow_mut();
    crate::backend_impl::drop_subtree(
        &mut b.layout,
        &b.text,
        &mut b.animator,
        &mut b.active_spinner_count,
        &mut b.sticky_registry,
        &mut b.scroll_view_layouts,
        &mut b.released_graphics,
        &row.node,
    );
    b.drop_released_focus();
}

fn px(v: f32) -> Option<Tokenized<Length>> {
    Some(Tokenized::Literal(Length::Px(v.max(0.0))))
}

fn full() -> Option<Tokenized<Length>> {
    Some(Tokenized::Literal(Length::Percent(100.0)))
}

/// Write the content grid, the spacer and the children order for the
/// current window. Writes nothing when nothing changed.
fn write_grid(rc: &Rc<RefCell<WgpuBackend>>, content: &WgpuNode, state: &Rc<RefCell<VirtState>>) -> bool {
    let mut s = state.borrow_mut();
    let lanes = s.lanes.max(1);
    let first_line = s.rows.keys().next().map_or(0, |&i| i / lanes);
    let last_line = s.rows.keys().next_back().map_or(0, |&i| i / lanes + 1);
    let spacer = if s.rows.is_empty() || first_line == 0 {
        0.0
    } else {
        s.starts[first_line] - s.spacing()
    };
    let extent = s.total() + s.end_pad + s.inset.total();
    let gap_main = px(s.layout.main_spacing);
    let gap_cross = px(s.layout.cross_spacing);
    let pad = px(s.end_pad + s.inset.start);

    // Children: vertical in index order; horizontal transposed, lane by
    // lane, so the grid's row-major placement puts each item at
    // (lane, line).
    let mut children: Vec<WgpuNode> = Vec::new();
    let mut fillers_used = 0usize;
    let take_filler = |s: &mut VirtState, fillers_used: &mut usize| -> WgpuNode {
        if *fillers_used == s.fillers.len() {
            let n = new_node(NodeKind::View, rc.borrow_mut().layout.new_node());
            s.fillers.push(n);
        }
        *fillers_used += 1;
        s.fillers[*fillers_used - 1].clone()
    };
    let content_rules = if !s.horizontal {
        if spacer > 0.0 {
            children.push(s.spacer.clone());
        }
        children.extend(s.rows.values().map(|r| r.node.clone()));
        StyleRules {
            display: Some(DisplayKind::Grid),
            grid_template_columns: Some(vec![TrackSize::Fr(1.0); lanes]),
            column_gap: gap_cross,
            row_gap: gap_main,
            align_items: Some(AlignItems::FlexStart),
            align_content: Some(AlignContent::FlexStart),
            width: full(),
            height: px(extent),
            padding_top: pad,
            ..Default::default()
        }
    } else {
        let mut columns = Vec::new();
        if spacer > 0.0 {
            columns.push(TrackSize::Px(spacer));
        }
        columns.extend(std::iter::repeat_n(TrackSize::Auto, last_line.saturating_sub(first_line)));
        // The rest of the extent goes to a trailing flexible column. With
        // no flexible track the grid stretches the `auto` line columns
        // into the free space; `justify_content` does not stop that.
        columns.push(TrackSize::Fr(1.0));
        for lane in 0..lanes {
            if spacer > 0.0 {
                children.push(take_filler(&mut s, &mut fillers_used));
            }
            for line in first_line..last_line {
                let row = s.rows.get(&(line * lanes + lane)).map(|r| r.node.clone());
                match row {
                    Some(r) => children.push(r),
                    None => children.push(take_filler(&mut s, &mut fillers_used)),
                }
            }
            children.push(take_filler(&mut s, &mut fillers_used));
        }
        StyleRules {
            display: Some(DisplayKind::Grid),
            grid_template_columns: Some(columns),
            column_gap: gap_main,
            row_gap: gap_cross,
            justify_content: Some(JustifyContent::FlexStart),
            align_content: Some(AlignContent::Stretch),
            width: px(extent),
            height: full(),
            padding_left: pad,
            ..Default::default()
        }
    };
    let written = Written {
        content: content_rules,
        spacer,
        children: children.iter().map(Rc::as_ptr).collect(),
    };
    if s.written.as_ref() == Some(&written) {
        return false;
    }
    let spacer_node = s.spacer.clone();
    let horizontal = s.horizontal;

    let mut b = rc.borrow_mut();
    let parent = content.borrow().layout;
    b.layout.set_style(parent, &written.content);
    let spacer_rules = if horizontal {
        StyleRules::default()
    } else {
        StyleRules {
            grid_column: Some(GridPlacement::SPAN_ALL),
            height: px(spacer),
            ..Default::default()
        }
    };
    let spacer_layout = spacer_node.borrow().layout;
    b.layout.set_style(spacer_layout, &spacer_rules);
    let old: Vec<WgpuNode> = std::mem::take(&mut content.borrow_mut().children);
    for c in &old {
        let l = c.borrow().layout;
        b.layout.remove_child(parent, l);
    }
    for c in &children {
        let l = c.borrow().layout;
        b.layout.add_child(parent, l);
    }
    content.borrow_mut().children = children;
    b.layout.mark_dirty(parent);
    s.written = Some(written);
    true
}

fn read_back(rc: &Rc<RefCell<WgpuBackend>>, content: &WgpuNode) -> bool {
    let Some(state) = state_of(content) else { return false };
    let (cb, scroller, horizontal) = {
        let s = state.borrow();
        let Some(cb) = s.cb.clone() else { return false };
        let Some(scroller) = s.scroller.upgrade() else { return false };
        (cb, scroller, s.horizontal)
    };
    let offset = main_offset(&scroller, horizontal);

    // The viewport, the lead, the cross extent; each mounted row's size.
    let (viewport, cross, lead, sizes) = {
        let b = rc.borrow();
        let frame = b.layout.frame_of(scroller.borrow().layout);
        let at = b.layout.frame_of(content.borrow().layout);
        let s = state.borrow();
        let sizes: Vec<(usize, f32)> = if cb.measure {
            s.rows
                .iter()
                .map(|(&i, r)| {
                    let f = b.layout.frame_of(r.node.borrow().layout);
                    (i, if horizontal { f.width } else { f.height })
                })
                .collect()
        } else {
            Vec::new()
        };
        if horizontal {
            (frame.width, frame.height, at.x, sizes)
        } else {
            (frame.height, frame.width, at.y, sizes)
        }
    };

    let mut reports: Vec<(ItemKey, f32)> = Vec::new();
    let (geometry_changed, start_anchor, first_open) = {
        let mut s = state.borrow_mut();
        let first_open = !s.laid_out;
        let start = s.start_capture(offset);
        before_change(&mut s, offset);
        let s = &mut *s;
        let mut changed = first_open
            || (viewport - s.viewport).abs() >= 0.5
            || (lead - s.lead).abs() >= 0.5;
        s.viewport = viewport;
        s.cross = cross;
        s.lead = lead;
        s.laid_out = true;
        if let Some(inset) = s.pending_inset.take().filter(|i| *i != s.inset) {
            s.inset = inset;
            changed = true;
        }
        if let Some((layout, overscan)) = s.pending_layout.take() {
            s.layout = layout;
            s.overscan = overscan;
            changed = true;
        }
        let lanes = s.layout.lanes.resolve(cross, s.layout.cross_spacing);
        if lanes != s.lanes {
            s.lanes = lanes;
            changed = true;
        }
        for (i, size) in sizes {
            if i < s.sizes.len() && (s.sizes[i] - size).abs() >= 0.5 {
                s.sizes[i] = size;
                let key = s.keys[i];
                s.measured.insert(key, size);
                reports.push((key, size));
                changed = true;
            }
        }
        if changed {
            s.relay_lines();
            let end = s.driver.as_ref().is_some_and(|d| d.is_end());
            s.end_pad = if end {
                anchor_policy::end_leading_pad(s.viewport - s.lead, s.total() + s.inset.total())
            } else {
                0.0
            };
        }
        (changed, start, first_open)
    };
    for (key, size) in reports {
        (cb.set_measured)(key, size);
    }
    if geometry_changed {
        // The first layout has nothing to keep but an end list's pin.
        restore(&state, &scroller, if first_open { None } else { start_anchor });
    }

    // Edge observers: after a change, or when the reader scrolled.
    let offset = main_offset(&scroller, horizontal);
    let delivery: Option<(EdgeEvents, EdgeCallbacks)> = {
        let mut s = state.borrow_mut();
        let moved = (offset - s.sampled_offset).abs() >= 0.5;
        s.sampled_offset = offset;
        match s.driver.take() {
            Some(mut d) if geometry_changed || moved => {
                let g = Geometry { s: &s, offset };
                let events = if geometry_changed { d.settled(&g) } else { d.scroll_event(&g) };
                let callbacks = d.callbacks();
                s.driver = Some(d);
                Some((events, callbacks))
            }
            d => {
                s.driver = d;
                None
            }
        }
    };
    if let Some((events, callbacks)) = delivery {
        callbacks.deliver(events);
    }

    sync(rc, content) || geometry_changed
}

// ---------------------------------------------------------------------------
// Handle
// ---------------------------------------------------------------------------

pub(crate) struct WgpuVirtualizerOps;

pub(crate) static WGPU_VIRTUALIZER_OPS: WgpuVirtualizerOps = WgpuVirtualizerOps;

fn handle_parts(node: &dyn std::any::Any) -> Option<(WgpuNode, Rc<RefCell<VirtState>>)> {
    let scroller = node.downcast_ref::<WgpuNode>()?.clone();
    let state = state_of(&scroller)?;
    Some((scroller, state))
}

/// Scroll now when the list can place the target, else on the next frame.
fn request(node: &dyn std::any::Any, p: Pending) {
    let Some((scroller, state)) = handle_parts(node) else { return };
    let now = {
        let mut s = state.borrow_mut();
        if p == Pending::End {
            if let Some(d) = s.driver.as_mut() {
                d.pin();
            }
        }
        if s.laid_out && !s.data_dirty {
            let max = s.max_offset();
            Some(match p {
                Pending::Offset(o) => o.clamp(0.0, max),
                Pending::Index(i) if s.count > 0 => s.index_offset(i.min(s.count - 1)).clamp(0.0, max),
                Pending::Index(_) => 0.0,
                Pending::End => max,
            })
        } else {
            s.pending = Some(p);
            None
        }
    };
    let horizontal = state.borrow().horizontal;
    if let Some(t) = now {
        set_main_offset(&scroller, horizontal, t);
    }
    crate::scheduler::request_redraw();
}

impl runtime_shared::primitives::virtualizer::VirtualizerOps for WgpuVirtualizerOps {
    fn scroll_to_index(&self, node: &dyn std::any::Any, index: usize) {
        request(node, Pending::Index(index));
    }

    /// Hold the row showing `key` where it is (`AnchorDriver::hold_in_place`),
    /// from the model as the last layout left it. A list with no anchor
    /// configured gets a driver now: holding the row is its only job there.
    fn hold_leading(&self, node: &dyn std::any::Any, key: ItemKey) {
        let Some((scroller, state)) = handle_parts(node) else { return };
        let mut s = state.borrow_mut();
        if !s.laid_out {
            return;
        }
        let offset = main_offset(&scroller, s.horizontal);
        let mut d = s.driver.take().unwrap_or_else(|| AnchorDriver::new(VirtualizerAnchor::default()));
        d.hold_in_place(key, &Geometry { s: &s, offset });
        s.driver = Some(d);
    }

    fn scroll_offset(&self, node: &dyn std::any::Any) -> (f32, f32) {
        let Some((scroller, state)) = handle_parts(node) else { return (0.0, 0.0) };
        let horizontal = state.borrow().horizontal;
        let o = main_offset(&scroller, horizontal);
        if horizontal {
            (o, 0.0)
        } else {
            (0.0, o)
        }
    }

    fn scroll_to(&self, node: &dyn std::any::Any, x: f32, y: f32) {
        let Some((_, state)) = handle_parts(node) else { return };
        let main = if state.borrow().horizontal { x } else { y };
        request(node, Pending::Offset(main));
    }

    fn scroll_to_end(&self, node: &dyn std::any::Any) {
        request(node, Pending::End);
    }

    fn is_at_end(&self, node: &dyn std::any::Any) -> bool {
        let Some((scroller, state)) = handle_parts(node) else { return true };
        let s = state.borrow();
        if !s.laid_out {
            return true;
        }
        anchor_policy::is_at_end(main_offset(&scroller, s.horizontal), s.viewport, s.content_extent())
    }
}
