//! `virtual_grid` on the GPU engine: a grid that scrolls on both axes and
//! mounts only the cells near its viewport.
//!
//! # Shape
//!
//! `create_virtual_grid` returns a two-axis `ScrollView` (the node the
//! author styles; the host's wheel, drag and momentum routing, clipping and
//! overlay scrollbars already serve it) holding one content node, a
//! `NodeKind::VirtualGrid`, sized to the whole grid
//! (`GridMetrics::content_size`), so the scroller's range is the grid's.
//!
//! Each mounted cell sits in a SLOT: a backend-owned, absolutely positioned
//! view the size of the cell's column and row, a child of the content node.
//! The slot exists because placing the cell is the backend's job and the
//! cell root's style is the author's: a backend layer on the cell root
//! would reset its `position` and `display` (`LayoutTree::set_style`). The
//! cell root gets the cell's size as a backend size
//! (`LayoutTree::set_backend_size`), which an author `width`/`height`
//! overrides, as a native backend's detached cell root is laid out against
//! its cell box.
//!
//! The window math is `runtime_shared::primitives::virtual_grid` —
//! `GridMetrics::pane_window` (with the kept row and column) for the
//! mounted set, `display_origin` for where each cell draws, `scroll_target`
//! / `landed_offset` for the handle's scrolls — so nothing here re-derives
//! it.
//!
//! # Frozen panes
//!
//! A frozen cell's slot is placed at its `display_origin` for the current
//! scroll, so it is held at the viewport edge in LAYOUT, and every walk
//! (paint, hit-test, the Robot's frames, accessibility) sees it where it is
//! drawn: a sortable header stays clickable however far the rows have
//! scrolled. (The engine's paint-time `Position::Sticky` pin would draw it
//! there, but the hit-walks do not read that pin.) Frozen slots follow
//! the content node's scrolling children, and corners come last, so frozen
//! cells draw and take the pointer above scrolling ones and corners above
//! both, as on every backend.
//!
//! # The frame
//!
//! Cells mount and release from the renderer, around its layout pass, with
//! the backend unborrowed (`mount_cell` realizes through it), exactly as
//! the 1-D virtualizer's rows (`crate::virtualizer`):
//!
//! 1. [`before_layout`]: a data change rebuilds the metrics; a requested
//!    scroll lands; the window at the current scroll is diffed — cells that
//!    left are released (or parked for reuse), cells that entered are
//!    mounted (or rebound from the park), cells whose `cell_key` changed
//!    are rebuilt — and every slot is placed.
//! 2. layout.
//! 3. [`after_layout`]: the scroller's viewport is read back; a new one
//!    re-windows and asks for one more layout pass before the frame draws.
//!
//! Nothing mounts until the first layout gives the grid a viewport.
//!
//! # Cell reuse
//!
//! With a `GridRecycling` (a grid built with a reusable renderer) a cell
//! that leaves the window is parked under its (reuse class, bands) for the
//! rest of the sync, and a cell that enters takes a parked one of the same
//! key: `rebind_cell` points it at the new position and the staged write is
//! flushed before layout, so a reused cell never draws its old row in its
//! new place. Whatever is still parked when the sync ends is released.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::{Rc, Weak};

use runtime_shared::primitives::virtual_grid::{
    Band, CellKey, FrozenPanes, GridCallbacks, GridMetrics, GridOverscan, GridRecycling, MountedWindow,
    Scrollport,
};
use runtime_shared::{Length, Overflow, Position, StyleRules, Tokenized};

use crate::backend_impl::WgpuBackend;
use crate::node::{new_node, NodeData, NodeKind, WgpuNode};

/// The callbacks a mounted grid calls; dropped on release, which frees the
/// handler's cell registry with them.
#[derive(Clone)]
struct Callbacks {
    col_count: Rc<dyn Fn() -> usize>,
    row_count: Rc<dyn Fn() -> usize>,
    col_width: Rc<dyn Fn(usize) -> f32>,
    row_height: Rc<dyn Fn(usize) -> f32>,
    cell_key: Rc<dyn Fn(usize, usize) -> CellKey>,
    mount: Rc<dyn Fn(usize, usize) -> (WgpuNode, u64)>,
    release: Rc<dyn Fn(u64)>,
}

struct Cell {
    /// The backend's absolutely positioned slot; the cell root's parent.
    slot: WgpuNode,
    /// The cell root `mount_cell` returned.
    node: WgpuNode,
    scope: u64,
    /// The content key it was built for: a changed key rebuilds it (a
    /// reusable cell's content follows its data instead).
    key: CellKey,
    /// `(column band, row band)` it was placed for.
    bands: (Band, Band),
    /// The slot rect last written, so an unchanged cell writes nothing.
    rect: Option<[f32; 4]>,
}

/// A scroll the author asked for before the grid could place it (no
/// viewport yet, or metrics about to change), landed by the next sync.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Pending {
    Offset(f32, f32),
    Cell(usize, usize),
}

/// What the last sync placed, so an unchanged frame does nothing.
#[derive(Clone, Copy, PartialEq)]
struct Written {
    window: MountedWindow,
    viewport: (f32, f32),
    /// The scroll the frozen cells were placed for (`None` with nothing
    /// frozen: a scroll inside the same window then moves no slot).
    frozen_at: Option<(f32, f32)>,
    generation: u64,
}

/// One grid's state. Shared (`Rc`) between the content node, the handle and
/// the frame passes, so none of them holds a node borrow across a
/// framework callback.
pub struct GridState {
    cb: Option<Callbacks>,
    overscan: GridOverscan,
    /// The `ScrollView` the author holds.
    scroller: Weak<RefCell<NodeData>>,
    metrics: GridMetrics,
    frozen: FrozenPanes,
    recycling: Option<GridRecycling>,
    kept_row: Option<usize>,
    kept_col: Option<usize>,
    data_dirty: bool,
    /// Bumped on every data change: equal metrics do not mean equal cells
    /// (a sort keeps every count and size), so a data change re-windows.
    generation: u64,
    cells: HashMap<(usize, usize), Cell>,
    /// The scroller's content box from the last layout.
    viewport: (f32, f32),
    laid_out: bool,
    written: Option<Written>,
    pending: Option<Pending>,
    /// The content size last written to the content node.
    content_size: Option<(f32, f32)>,
    /// The content node's children order last written.
    order: Vec<*const RefCell<NodeData>>,
}

impl GridState {
    /// The scroll offset `request` lands at, or `None` before the grid has
    /// a viewport.
    fn target(&self, request: Pending, current: (f32, f32)) -> Option<(f32, f32)> {
        if !self.laid_out {
            return None;
        }
        match request {
            Pending::Offset(x, y) => self.metrics.landed_offset((x, y), self.viewport),
            Pending::Cell(col, row) => {
                let (cols, rows) = self.metrics.counts();
                if cols == 0 || rows == 0 {
                    return Some(current);
                }
                Some(self.metrics.scroll_target(
                    col.min(cols - 1),
                    row.min(rows - 1),
                    current,
                    self.viewport,
                    self.frozen,
                ))
            }
        }
    }
}

fn state_of(node: &WgpuNode) -> Option<Rc<RefCell<GridState>>> {
    match &node.borrow().kind {
        NodeKind::VirtualGrid { state } => Some(state.clone()),
        NodeKind::ScrollView { .. } => node.borrow().children.first().and_then(state_of),
        _ => None,
    }
}

fn offset_of(scroller: &WgpuNode) -> (f32, f32) {
    match &scroller.borrow().kind {
        NodeKind::ScrollView { offset_x, offset_y, .. } => (*offset_x, *offset_y),
        _ => (0.0, 0.0),
    }
}

/// Move the scroller to `to` and tell the author's `on_scroll`. Call with
/// no borrow held: `on_scroll` is author code.
fn set_offset(scroller: &WgpuNode, to: (f32, f32)) {
    {
        let mut n = scroller.borrow_mut();
        let NodeKind::ScrollView { offset_x, offset_y, .. } = &mut n.kind else { return };
        if (*offset_x - to.0).abs() < f32::EPSILON && (*offset_y - to.1).abs() < f32::EPSILON {
            return;
        }
        *offset_x = to.0;
        *offset_y = to.1;
    }
    crate::node::fire_on_scroll(scroller);
    crate::scheduler::request_redraw();
}

pub(crate) fn create(
    b: &mut WgpuBackend,
    callbacks: GridCallbacks<WgpuNode>,
    overscan: GridOverscan,
    a11y: &runtime_shared::accessibility::AccessibilityProps,
) -> WgpuNode {
    let GridCallbacks { col_count, row_count, col_width, row_height, cell_key, mount_cell, release_cell, on_scroll } =
        callbacks;
    let mut scroller = b.create_scroll_view_impl(runtime_shared::ScrollAxis::Both, on_scroll, a11y);
    let state = Rc::new(RefCell::new(GridState {
        cb: Some(Callbacks {
            col_count,
            row_count,
            col_width,
            row_height,
            cell_key,
            mount: mount_cell,
            release: release_cell,
        }),
        overscan,
        scroller: Rc::downgrade(&scroller),
        metrics: GridMetrics::default(),
        frozen: FrozenPanes::NONE,
        recycling: None,
        kept_row: None,
        kept_col: None,
        data_dirty: true,
        generation: 0,
        cells: HashMap::new(),
        viewport: (0.0, 0.0),
        laid_out: false,
        written: None,
        pending: None,
        content_size: None,
        order: Vec::new(),
    }));
    let content = new_node(NodeKind::VirtualGrid { state }, b.layout.new_node());
    b.roots.push(content.clone());
    b.insert_impl(&mut scroller, content.clone());
    b.virtual_grids.push(Rc::downgrade(&content));
    crate::scheduler::request_redraw();
    scroller
}

/// Run `f` on `scroller`'s grid state and ask for a frame.
fn with_state(scroller: &WgpuNode, f: impl FnOnce(&mut GridState)) {
    if let Some(s) = state_of(scroller) {
        f(&mut s.borrow_mut());
        crate::scheduler::request_redraw();
    }
}

/// Counts or sizes changed: rebuild the metrics on the next frame. Called
/// with the backend borrowed (the handler's data effect), so it only flags.
pub(crate) fn data_changed(scroller: &WgpuNode) {
    with_state(scroller, |s| s.data_dirty = true);
}

pub(crate) fn set_frozen(scroller: &WgpuNode, frozen: FrozenPanes) {
    with_state(scroller, |s| {
        s.frozen = frozen;
        s.written = None;
    });
}

pub(crate) fn set_recycling(scroller: &WgpuNode, recycling: GridRecycling) {
    with_state(scroller, |s| s.recycling = Some(recycling));
}

/// The grid's scope is going away. The handler has already released every
/// cell's scope and subtree; drop the callbacks (and with them its cell
/// registry) so nothing mounts or reports again. The slots go with the
/// scroller's subtree.
pub(crate) fn release(scroller: &WgpuNode) {
    with_state(scroller, |s| {
        s.cb = None;
        s.recycling = None;
        s.cells.clear();
        s.pending = None;
    });
}

/// Every live grid's content node, pruning the dead.
fn live(rc: &Rc<RefCell<WgpuBackend>>) -> Vec<WgpuNode> {
    let mut b = rc.borrow_mut();
    b.virtual_grids.retain(|w| w.strong_count() > 0);
    b.virtual_grids.iter().filter_map(Weak::upgrade).collect()
}

/// Step 1 of the frame: rebuild metrics, land requested scrolls, mount the
/// window and place every slot. Runs with `rc` unborrowed. `true` when it
/// changed the tree.
pub(crate) fn before_layout(rc: &Rc<RefCell<WgpuBackend>>) -> bool {
    let mut changed = false;
    for content in live(rc) {
        changed |= sync(rc, &content);
    }
    changed
}

/// Step 3 of the frame: read each grid's viewport back. `true` when a grid
/// re-windowed and the frame needs another layout pass.
pub(crate) fn after_layout(rc: &Rc<RefCell<WgpuBackend>>) -> bool {
    let mut again = false;
    for content in live(rc) {
        let Some(state) = state_of(&content) else { continue };
        let Some(scroller) = state.borrow().scroller.upgrade() else { continue };
        let viewport = {
            let b = rc.borrow();
            let f = b.layout.content_box_of(scroller.borrow().layout);
            (f.width, f.height)
        };
        let moved = {
            let mut s = state.borrow_mut();
            let moved = !s.laid_out
                || (viewport.0 - s.viewport.0).abs() >= 0.5
                || (viewport.1 - s.viewport.1).abs() >= 0.5;
            s.viewport = viewport;
            s.laid_out = viewport.0 > 0.0 && viewport.1 > 0.0;
            moved
        };
        if moved {
            again |= sync(rc, &content);
        }
    }
    again
}

fn px(v: f32) -> Option<Tokenized<Length>> {
    Some(Tokenized::Literal(Length::Px(v)))
}

fn sync(rc: &Rc<RefCell<WgpuBackend>>, content: &WgpuNode) -> bool {
    let Some(state) = state_of(content) else { return false };
    let (cb, scroller) = {
        let s = state.borrow();
        let Some(cb) = s.cb.clone() else { return false };
        let Some(scroller) = s.scroller.upgrade() else { return false };
        (cb, scroller)
    };
    let mut changed = false;

    // Data: re-read counts and sizes (pure reads, unborrowed).
    if state.borrow().data_dirty {
        let metrics = GridMetrics::build((cb.col_count)(), (cb.row_count)(), &*cb.col_width, &*cb.row_height);
        let mut s = state.borrow_mut();
        s.metrics = metrics;
        s.data_dirty = false;
        s.generation += 1;
        s.written = None;
    }

    // The content node carries the scroll range.
    let size = state.borrow().metrics.content_size();
    if state.borrow().content_size != Some(size) {
        state.borrow_mut().content_size = Some(size);
        let mut b = rc.borrow_mut();
        let layout = content.borrow().layout;
        b.layout.set_style(
            layout,
            &StyleRules {
                width: px(size.0),
                height: px(size.1),
                flex_shrink: Some(Tokenized::Literal(0.0)),
                // A frozen slot is held inside the content box; clipping
                // here keeps the scroll range the grid's however a slot is
                // placed (`scroll_content_extent` stops at a clipping box).
                overflow: Some(Overflow::Hidden),
                ..Default::default()
            },
        );
        b.layout.mark_dirty(layout);
        changed = true;
    }

    if !state.borrow().laid_out {
        return changed;
    }

    // A requested scroll lands, or the offset is clamped into a range a
    // data change may have shortened.
    let current = offset_of(&scroller);
    let target = {
        let mut s = state.borrow_mut();
        match s.pending.take() {
            Some(p) => s.target(p, current),
            None => s.metrics.landed_offset(current, s.viewport),
        }
    };
    if let Some(t) = target {
        set_offset(&scroller, t);
    }

    // The window.
    let scroll = offset_of(&scroller);
    let (window, written) = {
        let s = state.borrow();
        let window = s
            .metrics
            .pane_window(scroll, s.viewport, s.overscan, s.frozen)
            .keeping_row(s.kept_row)
            .keeping_col(s.kept_col);
        let written = Written {
            window,
            viewport: s.viewport,
            frozen_at: (!s.frozen.is_none()).then_some(scroll),
            generation: s.generation,
        };
        (window, written)
    };
    if state.borrow().written == Some(written) {
        return changed;
    }

    // Cells that left the window, or whose band changed: parked for reuse,
    // else released.
    let recycling = state.borrow().recycling.clone();
    let mut retiring: Vec<Cell> = Vec::new();
    let mut pool: HashMap<(u64, (Band, Band)), Vec<Cell>> = HashMap::new();
    {
        let mut s = state.borrow_mut();
        let leaving: Vec<(usize, usize)> = s
            .cells
            .iter()
            .filter(|((c, r), cell)| !window.contains(*c, *r) || cell.bands != window.bands(*c, *r))
            .map(|(slot, _)| *slot)
            .collect();
        for at in leaving {
            let Some(cell) = s.cells.remove(&at) else { continue };
            match &recycling {
                // Parked under the class of the position it LEFT: the
                // structure it was built with.
                Some(r) => pool.entry(((r.reuse_class)(at.0, at.1), cell.bands)).or_default().push(cell),
                None => retiring.push(cell),
            }
        }
    }

    // Cells that entered, and live cells whose content changed under them.
    let mut rebound = false;
    for (col, row) in window.cells() {
        let key = (cb.cell_key)(col, row);
        let bands = window.bands(col, row);
        let live_key = state.borrow().cells.get(&(col, row)).map(|c| c.key);
        match live_key {
            Some(k) if k == key => continue,
            // A reusable cell's content follows its data reactively: a new
            // key needs no rebuild (`virtual_grid_recycled`'s contract).
            Some(_) if recycling.is_some() => {
                if let Some(c) = state.borrow_mut().cells.get_mut(&(col, row)) {
                    c.key = key;
                }
                continue;
            }
            Some(_) => {
                if let Some(stale) = state.borrow_mut().cells.remove(&(col, row)) {
                    retiring.push(stale);
                }
            }
            None => {}
        }
        if let Some(r) = &recycling {
            if let Some(mut cell) = pool.get_mut(&((r.reuse_class)(col, row), bands)).and_then(Vec::pop) {
                // Framework callback: stages the slot write, flushed below.
                (r.rebind_cell)(cell.scope, col, row);
                cell.key = key;
                cell.rect = None;
                state.borrow_mut().cells.insert((col, row), cell);
                rebound = true;
                continue;
            }
        }
        // Framework callback: backend and state unborrowed.
        let _t = crate::phase_timer::PhaseTimer::start("grid_mount_cell");
        let (node, scope) = (cb.mount)(col, row);
        let slot = {
            let mut b = rc.borrow_mut();
            b.roots.retain(|n| !Rc::ptr_eq(n, &node));
            let slot = new_node(NodeKind::View, b.layout.new_node());
            let (sl, nl) = (slot.borrow().layout, node.borrow().layout);
            b.layout.add_child(sl, nl);
            slot.borrow_mut().children.push(node.clone());
            slot
        };
        state.borrow_mut().cells.insert((col, row), Cell { slot, node, scope, key, bands, rect: None });
    }
    retiring.extend(pool.into_values().flatten());
    changed |= !retiring.is_empty();
    for cell in retiring {
        let _t = crate::phase_timer::PhaseTimer::start("grid_release_cell");
        unmount(rc, content, cell, &cb);
    }
    if rebound {
        // The rebinds land in one flush, before this frame lays out.
        crate::newcore::flush_sync();
    }

    changed |= place(rc, content, &state, scroll);
    state.borrow_mut().written = Some(written);
    changed
}

/// Place every mounted slot and write the content node's children: the
/// scrolling cells, then the cells frozen on one axis, then the corners,
/// each band in row-major order (module docs, "Frozen panes").
fn place(rc: &Rc<RefCell<WgpuBackend>>, content: &WgpuNode, state: &Rc<RefCell<GridState>>, scroll: (f32, f32)) -> bool {
    let mut changed = false;
    let mut s = state.borrow_mut();
    let s = &mut *s;
    let mut b = rc.borrow_mut();
    let mut ordered: Vec<((u8, usize, usize), WgpuNode)> = Vec::with_capacity(s.cells.len());
    for (&(col, row), cell) in s.cells.iter_mut() {
        let (x, y) = s.metrics.display_origin(col, row, scroll, s.viewport, s.frozen);
        let (w, h) = s.metrics.cell_size(col, row);
        let rect = [x, y, w, h];
        if cell.rect != Some(rect) {
            let resized = cell.rect.is_none_or(|r| r[2] != w || r[3] != h);
            cell.rect = Some(rect);
            let slot = cell.slot.borrow().layout;
            b.layout.set_style(
                slot,
                &StyleRules {
                    position: Some(Position::Absolute),
                    left: px(x),
                    top: px(y),
                    width: px(w),
                    height: px(h),
                    ..Default::default()
                },
            );
            if resized {
                let root = cell.node.borrow().layout;
                b.layout.set_backend_size(root, true, Some(w));
                b.layout.set_backend_size(root, false, Some(h));
            }
            b.layout.mark_dirty(slot);
            changed = true;
        }
        let rank = match cell.bands {
            (Band::Scrolling, Band::Scrolling) => 0,
            (Band::Scrolling, _) | (_, Band::Scrolling) => 1,
            _ => 2,
        };
        ordered.push(((rank, row, col), cell.slot.clone()));
    }
    ordered.sort_by_key(|(k, _)| *k);
    let order: Vec<*const RefCell<NodeData>> = ordered.iter().map(|(_, n)| Rc::as_ptr(n)).collect();
    if order != s.order {
        let parent = content.borrow().layout;
        let old: Vec<WgpuNode> = std::mem::take(&mut content.borrow_mut().children);
        for c in &old {
            let l = c.borrow().layout;
            b.layout.remove_child(parent, l);
        }
        let children: Vec<WgpuNode> = ordered.into_iter().map(|(_, n)| n).collect();
        for c in &children {
            let l = c.borrow().layout;
            b.layout.add_child(parent, l);
        }
        content.borrow_mut().children = children;
        b.layout.mark_dirty(parent);
        s.order = order;
        changed = true;
    }
    changed
}

/// Take a cell out of the grid, release its scope (the handler releases
/// its subtree too), then free its slot.
fn unmount(rc: &Rc<RefCell<WgpuBackend>>, content: &WgpuNode, cell: Cell, cb: &Callbacks) {
    {
        let mut b = rc.borrow_mut();
        let parent = content.borrow().layout;
        let slot = cell.slot.borrow().layout;
        if content.borrow().children.iter().any(|c| Rc::ptr_eq(c, &cell.slot)) {
            b.layout.remove_child(parent, slot);
            content.borrow_mut().children.retain(|c| !Rc::ptr_eq(c, &cell.slot));
        }
        // The cell root leaves its slot while its own subtree stays
        // assembled, which `release_subtree` needs.
        let root = cell.node.borrow().layout;
        b.layout.remove_child(slot, root);
        cell.slot.borrow_mut().children.clear();
    }
    // Framework callback — backend unborrowed. It drops the cell's scope
    // and calls `release_subtree` on the cell root.
    (cb.release)(cell.scope);
    let b = &mut *rc.borrow_mut();
    crate::backend_impl::drop_subtree(
        &mut b.layout,
        &b.text,
        &mut b.animator,
        &mut b.active_spinner_count,
        &mut b.sticky_registry,
        &mut b.scroll_view_layouts,
        &mut b.released_graphics,
        &cell.slot,
    );
}

// ---------------------------------------------------------------------------
// Handle
// ---------------------------------------------------------------------------

pub(crate) struct WgpuVirtualGridOps;

pub(crate) static WGPU_VIRTUAL_GRID_OPS: WgpuVirtualGridOps = WgpuVirtualGridOps;

fn handle_parts(node: &dyn std::any::Any) -> Option<(WgpuNode, Rc<RefCell<GridState>>)> {
    let scroller = node.downcast_ref::<WgpuNode>()?.clone();
    let state = state_of(&scroller)?;
    Some((scroller, state))
}

/// Scroll now when the grid can place the target, else on the next frame.
fn request(node: &dyn std::any::Any, p: Pending) {
    let Some((scroller, state)) = handle_parts(node) else { return };
    let now = {
        let mut s = state.borrow_mut();
        let target = if s.data_dirty { None } else { s.target(p, offset_of(&scroller)) };
        if target.is_none() {
            s.pending = Some(p);
        }
        target
    };
    if let Some(t) = now {
        set_offset(&scroller, t);
    }
    crate::scheduler::request_redraw();
}

/// Overlay scrollbars on this engine: the scrollport is the scroller's
/// content box, which `after_layout` keeps as the viewport.
fn scrollport_of(state: &GridState) -> Option<Scrollport> {
    state.laid_out.then(|| Scrollport::overlay(state.viewport.0, state.viewport.1))
}

impl runtime_shared::primitives::virtual_grid::VirtualGridOps for WgpuVirtualGridOps {
    fn scroll_to_cell(&self, node: &dyn std::any::Any, col: usize, row: usize) {
        request(node, Pending::Cell(col, row));
    }

    fn scroll_offset(&self, node: &dyn std::any::Any) -> (f32, f32) {
        handle_parts(node).map_or((0.0, 0.0), |(scroller, _)| offset_of(&scroller))
    }

    fn scroll_to(&self, node: &dyn std::any::Any, x: f32, y: f32) {
        request(node, Pending::Offset(x, y));
    }

    /// The next frame's window keeps the row; no window runs before it, so
    /// a row the window just left is not released first.
    fn keep_row_mounted(&self, node: &dyn std::any::Any, row: Option<usize>) {
        if let Some((scroller, _)) = handle_parts(node) {
            with_state(&scroller, |s| s.kept_row = row);
        }
    }

    fn keep_col_mounted(&self, node: &dyn std::any::Any, col: Option<usize>) {
        if let Some((scroller, _)) = handle_parts(node) {
            with_state(&scroller, |s| s.kept_col = col);
        }
    }

    fn scrollport(&self, node: &dyn std::any::Any) -> Option<Scrollport> {
        let (_, state) = handle_parts(node)?;
        let s = state.borrow();
        scrollport_of(&s)
    }

    /// Rides `on_layout` delivery (`crate::layout_subs`): the scroller's
    /// content box after each layout that changed it, with the flush
    /// scheduled after the callback.
    fn subscribe_scrollport(
        &self,
        node: &dyn std::any::Any,
        callback: Box<dyn Fn(Scrollport)>,
    ) -> runtime_shared::LayoutSubscription {
        let Some((scroller, _)) = handle_parts(node) else {
            return runtime_shared::LayoutSubscription::noop();
        };
        crate::layout_subs::subscribe(&scroller, Box::new(move |w, h| callback(Scrollport::overlay(w, h))))
    }
}
