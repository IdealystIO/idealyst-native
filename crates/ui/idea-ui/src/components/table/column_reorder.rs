//! Drag a column's header to move the column — what
//! `Table(on_column_reorder = …)` adds. Built on the `dnd` SDK, like row
//! reorder ([`super::reorder`]):
//!
//! - **What moves.** An author column that is neither frozen
//!   (`ColumnPin`) nor an icon column (`CellPadding::Icon`, the actions
//!   column) is movable. A column only lands among the movable columns of
//!   its own run: a fixed column between two movable ones is never dropped
//!   past. The columns the table adds (selection, grip) are not author
//!   columns and never move.
//! - **The grab.** The header cell takes the drag, composed with what it
//!   already handles (a sort tap): with a mouse the drag starts once the
//!   pointer has moved a few px, so a click still sorts; on a touch screen
//!   it waits for a hold, since a sideways swipe scrolls.
//! - **Feedback.** Every cell of the held column — header and body —
//!   follows the pointer sideways above its neighbours (the cell sheets'
//!   `drag: lifted`), and the columns between its slot and the landing
//!   slot slide aside by its width, as rows do in a row drag.
//! - **The drop.** `on_column_reorder(id, to)`: the column that moved and
//!   its new index among the author's columns — the index the app's
//!   `columns` list moves it to ([`super::move_in_place`]). The app owns
//!   the move and the persist; the table rebuilds from the new order.
//!
//! Drop targets are the header cells, whose rects the drag context
//! snapshots at drag start, so the slide never moves a target under the
//! pointer. A virtualized table, whose cells come and go as it scrolls,
//! does the same from geometry instead ([`super::virtual_column_reorder`]).

use std::cell::RefCell;
use std::rc::Rc;

use dnd::{Activation, DragContext, Draggable, Droppable};
use runtime_core::animation::{AnimProp, AnimatedValue};
use runtime_core::{signal, Element, Ref, Signal, TouchHandler, ViewHandle};

use super::reorder::{slide_offset, slide_spring};
use super::{CellPadding, ColumnId, TableColumn};

/// One movable column's half of the gesture.
struct DragColumn {
    handler: TouchHandler,
    offset_x: AnimatedValue<f32>,
    slide: AnimatedValue<f32>,
}

/// A table's column-reorder wiring: built from the column model, then
/// applied to each row's author cells ([`ColumnReorder::wire_row`]).
pub(super) struct ColumnReorder {
    ctx: DragContext<usize>,
    /// The held column and the slot it would land in, as author indices.
    drag_from: Signal<Option<usize>>,
    /// Per author column: its drag state, when movable.
    columns: Vec<Option<DragColumn>>,
    /// Per author column: which run of movable columns it is in.
    runs: Rc<Vec<Option<usize>>>,
    /// The header cells, the drop targets and what widths are read from.
    heads: Rc<Vec<Ref<ViewHandle>>>,
    ids: Rc<Vec<ColumnId>>,
    on_reorder: Rc<dyn Fn(ColumnId, usize)>,
    over: Signal<Option<usize>>,
}

/// Whether a column can be moved: not frozen, not an icon column.
pub(super) fn is_movable(col: &TableColumn) -> bool {
    col.pinned.is_none() && col.padding != CellPadding::Icon
}

/// The run of movable columns each column belongs to (`None`: fixed). A
/// fixed column ends a run.
pub(super) fn movable_runs(cols: &[TableColumn]) -> Vec<Option<usize>> {
    let mut run = 0usize;
    let mut in_run = false;
    cols.iter()
        .map(|c| {
            if is_movable(c) {
                in_run = true;
                Some(run)
            } else {
                if in_run {
                    run += 1;
                    in_run = false;
                }
                None
            }
        })
        .collect()
}

impl ColumnReorder {
    pub(super) fn new(cols: &[TableColumn], on_reorder: Rc<dyn Fn(ColumnId, usize)>) -> Self {
        let activation =
            if runtime_core::platform().is_mobile() { Activation::long_press() } else { Activation::immediate() };
        let ctx: DragContext<usize> = DragContext::new();
        let drag_from: Signal<Option<usize>> = signal(None);
        let over: Signal<Option<usize>> = signal(None);
        let runs = Rc::new(movable_runs(cols));
        let heads: Rc<Vec<Ref<ViewHandle>>> = Rc::new(cols.iter().map(|_| Ref::new()).collect());
        let widths = Rc::new(RefCell::new(vec![0.0_f32; cols.len()]));
        let columns = (0..cols.len())
            .map(|k| {
                runs[k]?;
                let (start_widths, start_heads) = (widths.clone(), heads.clone());
                let drag = Draggable::new(&ctx, move || k)
                    .activation(activation)
                    .on_start(move || {
                        let mut ws = start_widths.borrow_mut();
                        for (j, h) in start_heads.iter().enumerate() {
                            ws[j] = h.with(|h| h.absolute_frame()).flatten().map(|f| f.width).unwrap_or(0.0);
                        }
                        drag_from.set(Some(k));
                        // No gap until the pointer crosses another column.
                        over.set(Some(k));
                    })
                    .on_release(move |_| {
                        drag_from.set(None);
                        over.set(None);
                    });
                // The gap: the columns between the held one's slot and the
                // landing slot spring aside by its width.
                let e_widths = widths.clone();
                let slide = slide_spring(move || match (drag_from.get(), over.get()) {
                    (Some(f), Some(o)) => slide_offset(k, f, o, &e_widths.borrow()),
                    _ => 0.0,
                });
                Some(DragColumn { handler: drag.handler(), offset_x: drag.offset().0, slide })
            })
            .collect();
        ColumnReorder {
            ctx,
            drag_from,
            columns,
            runs,
            heads,
            ids: Rc::new(cols.iter().map(|c| c.id.clone()).collect()),
            on_reorder,
            over,
        }
    }

    /// Wire one row's author cells — `head` for the header row, whose
    /// cells take the drag and are the drop targets. Spanning cells (a
    /// group's band) belong to no one column and are left alone.
    pub(super) fn wire_row(&self, row: &Element, head: bool) {
        let mut at = 0usize;
        table::visit_row_cells(row, |cell| {
            let span = match table::cell_span(cell) {
                table::ColSpan::Rest => usize::MAX,
                table::ColSpan::Columns(n) => (n as usize).max(1),
            };
            if span == 1 && at < self.columns.len() {
                self.wire_cell(at, cell, head);
            }
            at = at.saturating_add(span);
        });
    }

    fn wire_cell(&self, k: usize, cell: &Element, head: bool) {
        let drag_from = self.drag_from;
        table::map_cell_style(
            cell,
            Rc::new(move |app| match drag_from.get() {
                None => app,
                Some(f) if f == k => app.with("drag", "lifted"),
                Some(_) => app.with("drag", "behind"),
            }),
        );
        let Some(column) = self.columns[k].as_ref() else { return };
        let cell_ref: Ref<ViewHandle> = if head { self.heads[k] } else { Ref::new() };
        table::bind_cell(cell, move |h| cell_ref.fill(h));
        column.offset_x.bind(cell_ref, AnimProp::TranslateX);
        column.slide.bind(cell_ref, AnimProp::TranslateX);
        if !head {
            return;
        }
        // The header cell starts the drag, beside what it already does.
        let drag = column.handler.clone();
        table::map_cell_touch(cell, move |press| {
            Some(match press {
                // Both hear every event; a tap's own slop cancels it once
                // the pointer travels far enough to start the drag.
                Some(press) => Rc::new(move |ev: &runtime_core::TouchEvent| {
                    let (d, p) = (drag(ev), press(ev));
                    runtime_core::TouchResponse { consumed: d.consumed || p.consumed, claim: d.claim || p.claim }
                }) as TouchHandler,
                None => drag,
            })
        });
        let (runs, ids, on_reorder, over) = (self.runs.clone(), self.ids.clone(), self.on_reorder.clone(), self.over);
        let accepts_runs = runs.clone();
        let drop = Droppable::new(&self.ctx)
            .accepts(move |from: &usize| *from != k && accepts_runs[*from] == accepts_runs[k])
            .on_enter(move |_| over.set(Some(k)))
            .on_drop(move |from| {
                if runs[from] == runs[k] {
                    on_reorder(ids[from].clone(), k);
                }
            });
        drop.bind(self.heads[k]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::components::table::ColumnPin;

    #[test]
    fn frozen_and_icon_columns_end_a_run_and_never_move() {
        let cols = vec![
            TableColumn::new("name").pinned(ColumnPin::Left),
            TableColumn::new("a"),
            TableColumn::new("b"),
            TableColumn::new("icon").padding(CellPadding::Icon),
            TableColumn::new("c"),
            TableColumn::actions("menu"),
        ];
        assert_eq!(movable_runs(&cols), vec![None, Some(0), Some(0), None, Some(1), None]);
    }

    /// The landing gap matches `move_in_place` over the author columns: a
    /// column held from slot 1 over slot 3 shifts 2 and 3 left by its
    /// width, and nothing else.
    #[test]
    fn columns_between_the_held_slot_and_the_landing_slot_slide() {
        let widths = [140.0, 100.0, 120.0, 90.0, 52.0];
        let shifts: Vec<f32> = (0..5).map(|i| slide_offset(i, 1, 3, &widths)).collect();
        assert_eq!(shifts, vec![0.0, 0.0, -100.0, -100.0, 0.0]);
    }
}
