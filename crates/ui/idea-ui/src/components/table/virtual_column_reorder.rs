//! Drag a column's header to move the column on a virtualized
//! [`Table`](super::Table) — `Table(on_column_reorder = …, virtualized = …)`.
//!
//! The built table ([`super::column_reorder`]) wires each column's cells
//! once and hit-tests the header cells as drop targets. The grid mounts
//! only the cells in view, and reuses them as it scrolls, so this works
//! from geometry, as the virtualized row drag ([`super::virtual_reorder`])
//! does:
//!
//! - **What moves** is the built table's rule ([`super::column_reorder::is_movable`]):
//!   an author column that is neither frozen nor an icon column, and only
//!   among the movable columns of its own run. The selection and grip
//!   columns never move.
//! - **The held column** follows the pointer: every mounted cell of it,
//!   header and body, translates by the pointer's sideways travel plus how
//!   far the grid has scrolled since the grab. The landing slot is the
//!   column of its run under its centre ([`landing_col`]), measured on the
//!   widths at the grab; the columns between its slot and the landing slot
//!   slide aside by its width ([`super::slide_offset`]).
//! - **Cells are reused within a column** (the column is the reuse class),
//!   so a cell's binding to its column's offset stays right for every row
//!   it is pointed at. A cell that mounts mid-drag takes its column's
//!   offset at once rather than springing to it.
//! - **The held column stays mounted** while it is held
//!   (`VirtualGridHandle::keep_col_mounted`): its header holds the
//!   gesture, and a parked or reused cell would end it.
//! - **Autoscroll.** Held near the left or right edge of the scrolling
//!   columns (inside any frozen ones), the grid scrolls sideways each
//!   frame, as the row drag does vertically.
//! - **The drop.** `on_column_reorder(id, to)`: the column that moved and
//!   its new index among the author's columns, as on the built table. The
//!   app moves it in its `columns` ([`super::move_in_place`]) and the table
//!   is rebuilt in the new order. A drop on its own slot reports nothing.
//!
//! The header keeps its sort tap: both recognizers hear every event, and
//! the tap's slop cancels it once the pointer travels far enough to start
//! the drag. On a touch screen the drag waits for a hold, since a sideways
//! swipe scrolls.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use dnd::{Activation, DragPhase, DragRecognizer};
use runtime_core::animation::{AnimProp, AnimatedValue, SpringTo};
use runtime_core::primitives::virtual_grid::VirtualGridHandle;
use runtime_core::{effect, signal, RafLoop, Ref, Signal, StyleApplication, TouchHandler, TouchPoint, ViewHandle};

use super::column_reorder::is_movable;
use super::reorder::slide_offset;
use super::virtual_reorder::autoscroll_step;
use super::{ColumnId, TableColumn, TableDrag};

/// The springs the columns slide on: the row drag's.
const SLIDE_STIFFNESS: f32 = 460.0;
const SLIDE_DAMPING: f32 = 40.0;

/// The run of movable columns each grid column is in (`None`: it never
/// moves), over the grid's columns — `None` for the added ones.
pub fn grid_movable_runs(cols: &[Option<&TableColumn>]) -> Vec<Option<usize>> {
    let mut run = 0usize;
    let mut in_run = false;
    cols.iter()
        .map(|c| match c {
            Some(c) if is_movable(c) => {
                in_run = true;
                Some(run)
            }
            _ => {
                if in_run {
                    run += 1;
                    in_run = false;
                }
                None
            }
        })
        .collect()
}

/// The column a held column lands in: the column of its run under its
/// centre. `from` is the held column, `lift` how far it has moved from its
/// slot (px, right is positive), `widths` every column's width at the grab
/// and `runs` [`grid_movable_runs`]. Past either end of the run it is the
/// run's first or last column.
pub fn landing_col(from: usize, lift: f32, widths: &[f32], runs: &[Option<usize>]) -> usize {
    let Some(run) = runs.get(from).copied().flatten() else { return from };
    let left: f32 = widths[..from].iter().sum();
    let centre = left + widths[from] / 2.0 + lift;
    let mut x = 0.0_f32;
    let mut last = from;
    for (k, w) in widths.iter().enumerate() {
        let right = x + w;
        if runs[k] == Some(run) {
            if centre < right {
                return k;
            }
            last = k;
        }
        x = right;
    }
    last
}

/// The gesture in flight.
#[derive(Clone, Copy, Debug)]
struct Session {
    from: usize,
    /// The pointer's window x at the grab, and its travel since.
    window_x0: f32,
    pointer_dx: f32,
    /// The pointer's x in the scrollport at the grab.
    port_x0: f32,
    /// The grid's scroll at the grab, and now (from its scroll callback).
    scroll_x0: f32,
    scroll: (f32, f32),
}

impl Session {
    /// How far the held column is from its slot: the pointer's travel plus
    /// the scroll since the grab.
    fn lift(&self) -> f32 {
        self.pointer_dx + (self.scroll.0 - self.scroll_x0)
    }
}

/// A virtualized table's column-drag state — one per table, shared by
/// every cell the grid mounts.
pub(super) struct VirtualColumnReorder {
    test_id: crate::testing::Id,
    on_reorder: Rc<dyn Fn(ColumnId, usize)>,
    /// Per grid column: the author column's id, `None` for an added one.
    ids: Vec<Option<ColumnId>>,
    /// The grid columns before the first author column.
    lead: usize,
    runs: Vec<Option<usize>>,
    /// Every grid column's width now, read untracked at the grab.
    widths: Rc<dyn Fn() -> Vec<f32>>,
    /// `(left, right)` frozen grid columns: the autoscroll band lies
    /// between them.
    frozen: (usize, usize),
    grid: Rc<RefCell<Option<VirtualGridHandle>>>,
    /// The held grid column, and the slot it would land in.
    pub(super) from: Signal<Option<usize>>,
    over: Signal<Option<usize>>,
    /// How far the held column is from its slot, px.
    lift: Signal<f32>,
    /// The widths at the grab: what the slots and slides are measured on.
    grabbed: RefCell<Vec<f32>>,
    session: Cell<Option<Session>>,
    autoscroll: RefCell<Option<RafLoop>>,
    activation: Activation,
    me: Weak<VirtualColumnReorder>,
}

impl VirtualColumnReorder {
    /// Column-drag state for a grid whose columns are `cols` (`None` for
    /// the added ones), laid out on the grid `grid` fills at mount. Create
    /// it in the table's scope.
    pub(super) fn new(
        test_id: crate::testing::Id,
        cols: &[Option<&TableColumn>],
        frozen: (usize, usize),
        widths: Rc<dyn Fn() -> Vec<f32>>,
        grid: Rc<RefCell<Option<VirtualGridHandle>>>,
        on_reorder: Rc<dyn Fn(ColumnId, usize)>,
    ) -> Rc<Self> {
        let activation =
            if runtime_core::platform().is_mobile() { Activation::long_press() } else { Activation::immediate() };
        let me = Rc::new_cyclic(|me| VirtualColumnReorder {
            test_id,
            on_reorder,
            ids: cols.iter().map(|c| c.map(|c| c.id.clone())).collect(),
            lead: cols.iter().position(Option::is_some).unwrap_or(cols.len()),
            runs: grid_movable_runs(cols),
            widths,
            frozen,
            grid,
            from: signal(None),
            over: signal(None),
            lift: signal(0.0),
            grabbed: RefCell::new(Vec::new()),
            session: Cell::new(None),
            autoscroll: RefCell::new(None),
            activation,
            me: me.clone(),
        });
        // A table unmounted mid-drag stops its frame loop with it: the loop
        // would otherwise write its disposed signals.
        let weak = Rc::downgrade(&me);
        runtime_core::on_scope_drop(move || {
            if let Some(me) = weak.upgrade() {
                drop(me.autoscroll.borrow_mut().take());
            }
        });
        me
    }

    /// Whether grid column `col` can be dragged.
    pub(super) fn movable(&self, col: usize) -> bool {
        self.runs.get(col).copied().flatten().is_some()
    }

    /// The `drag` arm for a cell of grid column `col`: `lifted` for the
    /// held column, `behind` for the rest while one is held.
    pub(super) fn drag_arm(&self, col: usize, app: StyleApplication) -> StyleApplication {
        match self.from.get() {
            None => app,
            Some(f) if f == col => app.set_axis(TableDrag::Lifted),
            Some(_) => app.set_axis(TableDrag::Behind),
        }
    }

    /// Drive the sideways translate of a cell of grid column `col` (bound
    /// through `cell`): the held column follows the pointer and the columns
    /// it passes slide aside. Only the held column's cells read the lift,
    /// so a pointer move re-runs those and no others.
    pub(super) fn bind_cell(&self, col: usize, cell: Ref<ViewHandle>) {
        let test_id = self.test_id;
        if !self.movable(col) {
            return;
        }
        let offset = AnimatedValue::new(0.0_f32);
        offset.bind(cell, AnimProp::TranslateX);
        let (from, over, lift) = (self.from, self.over, self.lift);
        let me = self.me.clone();
        // The first run places the cell where its column is now: a cell
        // mounted mid-drag must not spring in from 0.
        let first = Cell::new(true);
        let aimed = Cell::new(0.0_f32);
        let _ = effect(move || {
            let to = match from.get() {
                Some(f) if f == col => {
                    let l = lift.get();
                    offset.set(l);
                    aimed.set(l);
                    first.set(false);
                    return;
                }
                Some(f) => match (over.get(), me.upgrade()) {
                    (Some(o), Some(me)) => slide_offset(col, f, o, &me.grabbed.borrow()),
                    _ => 0.0,
                },
                None => 0.0,
            };
            if first.replace(false) {
                offset.set(to);
            } else if aimed.replace(to) != to {
                let animation = SpringTo::new(to).stiffness(SLIDE_STIFFNESS).damping(SLIDE_DAMPING);
                offset.animate(crate::testing::tracked(test_id, "header", animation));
            }
        });
    }

    /// The drag recognizer a header cell of grid column `col` installs.
    /// The drag commits once the pointer has travelled the activation slop
    /// (or after a hold), but the column is measured from the PRESS: from
    /// the commit point it would trail the pointer by the slop.
    pub(super) fn header_handler(&self, col: usize) -> TouchHandler {
        let me = self.me.clone();
        let pressed: Rc<Cell<(TouchPoint, f32)>> = Rc::new(Cell::new((TouchPoint::new(0.0, 0.0), 0.0)));
        let at = pressed.clone();
        let recognizer = DragRecognizer::new(self.activation, move |phase| {
            let Some(me) = me.upgrade() else { return };
            match phase {
                DragPhase::Began(s) => {
                    let (window, grab_x) = at.get();
                    me.begin(col, window, grab_x);
                    me.moved(s.window_position);
                }
                DragPhase::Moved(s) => me.moved(s.window_position),
                DragPhase::Ended { window_position, .. } => {
                    me.moved(window_position);
                    me.finish(true);
                }
                DragPhase::Cancelled => me.finish(false),
            }
        })
        .into_handler();
        Rc::new(move |ev: &runtime_core::TouchEvent| {
            if ev.phase == runtime_core::TouchPhase::Began {
                pressed.set((ev.window_position, ev.position.x));
            }
            recognizer(ev)
        })
    }

    /// The grid scrolled to `(x, y)` — its own scroll callback, so this sees
    /// a wheel or a native fling as well as the autoscroll.
    pub(super) fn scrolled(&self, x: f32, y: f32) {
        let Some(mut s) = self.session.get() else { return };
        s.scroll = (x, y);
        self.session.set(Some(s));
        self.update(s);
    }

    /// Pick up grid column `from`, pressed at window point `window`,
    /// `grab_x` px into its header cell.
    fn begin(&self, from: usize, window: TouchPoint, grab_x: f32) {
        let widths = (self.widths)();
        let scroll = self.grid.borrow().as_ref().map_or((0.0, 0.0), |g| g.scroll_offset());
        // A movable column is never frozen, so its left edge in the
        // scrollport is its content left less the scroll.
        let left: f32 = widths[..from].iter().sum();
        let port_x0 = left - scroll.0 + grab_x;
        *self.grabbed.borrow_mut() = widths;
        self.session.set(Some(Session {
            from,
            window_x0: window.x,
            pointer_dx: 0.0,
            port_x0,
            scroll_x0: scroll.0,
            scroll,
        }));
        if let Some(g) = self.grid.borrow().as_ref() {
            g.keep_col_mounted(Some(from));
        }
        self.lift.set(0.0);
        self.over.set(Some(from));
        self.from.set(Some(from));
        let me = self.me.clone();
        *self.autoscroll.borrow_mut() = Some(runtime_core::raf_loop(move || {
            if let Some(me) = me.upgrade() {
                me.autoscroll_frame();
            }
        }));
    }

    fn moved(&self, window: TouchPoint) {
        let Some(mut s) = self.session.get() else { return };
        s.pointer_dx = window.x - s.window_x0;
        self.session.set(Some(s));
        self.update(s);
    }

    /// The held column's landing slot for session `s` — computed from the
    /// session, not read back from `over`: a move and a release can arrive
    /// in one turn, before the signal write has flushed.
    fn slot(&self, s: Session) -> usize {
        landing_col(s.from, s.lift(), &self.grabbed.borrow(), &self.runs)
    }

    fn update(&self, s: Session) {
        self.lift.set(s.lift());
        self.over.set(Some(self.slot(s)));
    }

    /// One frame of autoscroll: scroll toward the edge the pointer is near,
    /// within the scrolling columns.
    fn autoscroll_frame(&self) {
        let Some(mut s) = self.session.get() else { return };
        let Some(grid) = self.grid.borrow().clone() else { return };
        let Some(port) = grid.scrollport() else { return };
        let widths = self.grabbed.borrow();
        let n = widths.len();
        let (left, right) = self.frozen;
        let band_left: f32 = widths[..left.min(n)].iter().sum();
        let band_right = port.width - widths[n.saturating_sub(right)..].iter().sum::<f32>();
        let step = autoscroll_step(s.port_x0 + s.pointer_dx, band_left, band_right);
        if step == 0.0 {
            return;
        }
        let content: f32 = widths.iter().sum();
        drop(widths);
        let max = (content - port.width).max(0.0);
        let x = (s.scroll.0 + step).clamp(0.0, max);
        if x == s.scroll.0 {
            return;
        }
        // Ahead of the grid's scroll callback (the web's arrives a frame
        // later), so the next frame steps on from here.
        s.scroll.0 = x;
        self.session.set(Some(s));
        self.update(s);
        grid.scroll_to(x, s.scroll.1);
    }

    /// End the drag, reporting the move when it `landed` somewhere new (a
    /// cancelled drag goes back to its own slot).
    fn finish(&self, landed: bool) {
        drop(self.autoscroll.borrow_mut().take());
        let Some(s) = self.session.take() else { return };
        if let Some(g) = self.grid.borrow().as_ref() {
            g.keep_col_mounted(None);
        }
        let to = if landed { self.slot(s) } else { s.from };
        self.over.set(None);
        self.from.set(None);
        self.lift.set(0.0);
        if to != s.from {
            if let Some(id) = self.ids[s.from].clone() {
                (self.on_reorder)(id, to - self.lead);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::components::table::{CellPadding, ColumnPin};

    fn grid_cols(cols: &[TableColumn], lead: usize) -> Vec<Option<&TableColumn>> {
        std::iter::repeat_n(None, lead).chain(cols.iter().map(Some)).collect()
    }

    /// The added columns and frozen and icon columns never move, and each
    /// ends a run, as on the built table.
    #[test]
    fn grid_runs_skip_added_frozen_and_icon_columns() {
        let cols = vec![
            TableColumn::new("name").pinned(ColumnPin::Left),
            TableColumn::new("a"),
            TableColumn::new("b"),
            TableColumn::new("icon").padding(CellPadding::Icon),
            TableColumn::new("c"),
        ];
        let runs = grid_movable_runs(&grid_cols(&cols, 2));
        assert_eq!(runs, vec![None, None, None, Some(0), Some(0), None, Some(1)]);
    }

    /// The landing slot is the run's column under the held column's centre,
    /// on columns of different widths, clamped to the run.
    #[test]
    fn a_held_column_lands_under_its_centre_within_its_run() {
        // [fixed 100] [a 80] [b 120] [c 60] [icon 40]
        let widths = [100.0, 80.0, 120.0, 60.0, 40.0];
        let runs = [None, Some(0), Some(0), Some(0), None];
        // `a`'s centre at 140: unmoved it stays.
        assert_eq!(landing_col(1, 0.0, &widths, &runs), 1);
        // Centre at 140 + 50 = 190, inside `b` (180..300).
        assert_eq!(landing_col(1, 50.0, &widths, &runs), 2);
        // Centre at 310, inside `c` (300..360).
        assert_eq!(landing_col(1, 170.0, &widths, &runs), 3);
        // Far past the run's end: its last column, never the icon column.
        assert_eq!(landing_col(1, 900.0, &widths, &runs), 3);
        // Far left, over the fixed column: the run's first column.
        assert_eq!(landing_col(3, -400.0, &widths, &runs), 1);
        // A column that can't move stays put.
        assert_eq!(landing_col(0, 300.0, &widths, &runs), 0);
    }

    /// A drag from `a` to `c` reports the author index `c` sits at, past
    /// the added columns, and a cancelled one reports nothing.
    #[test]
    fn a_drop_reports_the_author_index_and_a_cancel_nothing() {
        idea_theme::testing::with_test_world(|| {
            let cols = vec![TableColumn::new("a"), TableColumn::new("b"), TableColumn::new("c")];
            let grid = grid_cols(&cols, 1);
            let moved = Rc::new(RefCell::new(Vec::new()));
            let out = moved.clone();
            let r = VirtualColumnReorder::new(
                None,
                &grid,
                (1, 0),
                Rc::new(|| vec![40.0, 100.0, 100.0, 100.0]),
                Rc::new(RefCell::new(None)),
                Rc::new(move |id: ColumnId, to| out.borrow_mut().push((id, to))),
            );
            let at = |x: f32| TouchPoint::new(x, 10.0);
            // `a` is grid column 1, held 50 px in; carried 210 px right puts
            // its centre (40 + 50 + 210 = 300) in `c` (240..340).
            r.begin(1, at(90.0), 50.0);
            idea_theme::testing::commit();
            assert_eq!(r.from.get(), Some(1));
            r.moved(at(300.0));
            idea_theme::testing::commit();
            assert_eq!(r.over.get(), Some(3));
            r.finish(true);
            idea_theme::testing::commit();
            assert_eq!(*moved.borrow(), vec![(ColumnId::from("a"), 2)]);
            assert_eq!(r.from.get(), None);

            r.begin(2, at(200.0), 10.0);
            r.moved(at(400.0));
            r.finish(false);
            assert_eq!(moved.borrow().len(), 1, "a cancelled drag reports nothing");
        });
    }
}
