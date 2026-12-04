//! [`TableScroller`]: scroll a table, in either form, to a row, and keep a
//! built table's scroll offset across a rebuild.
//!
//! The wide `Table` and the narrow `TableCards` reach a row differently, and
//! an app holds one of these across the breakpoint switch that swaps them, so
//! it doesn't care which is on screen.
//!
//! - `TableCards` is a virtualizer, so a row that isn't mounted yet is still
//!   reachable by index (`VirtualizerHandle::scroll_to_index`).
//! - `Table(scroll_y = true)` moves its own scroller. The row's place in the
//!   scrolled content is its window `y` less the first body row's, both read
//!   from the rows' proxy surfaces (`table::bind_row`): a difference, so it
//!   holds whatever the scroller's current offset is, and it puts the row
//!   directly under a pinned head.
//!
//! A `Table` without `scroll_y` has no vertical scroller of its own: the page
//! scrolls it, and the runtime offers no app-facing way to move an ancestor
//! scroller to a node. There the call does nothing.
//!
//! # The offset across a rebuild
//!
//! A built `Table` takes its rows at mount, so an app showing changed data
//! builds a new table, and a new scroller starts at 0. A `Table(scroll_x
//! and/or scroll_y)` handed a scroller records its scroller's offset into
//! it, and a table that mounts with a scroller another table recorded into
//! starts at that offset. The scroll is applied when the table's first row
//! first lays out, since a scroller whose content has no size yet clamps
//! any offset to 0. Until then the new scroller's reports are not
//! recorded, so its starting 0 does not overwrite the offset it is about to
//! take. Only the latest table to mount records: the old one's scroller,
//! still alive until its cleanup runs, can't write over the new one's.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use runtime_core::primitives::portal::ViewportRect;
use runtime_core::{Ref, ScrollViewHandle};

use super::RowId;

type ScrollFn = Rc<dyn Fn(&RowId)>;

/// Scrolls the `Table` or `TableCards` it is handed to, to a row:
///
/// ```ignore
/// let scroller = TableScroller::new();
/// ui! {
///     if wide { Table(scroll_y = true, scroller = Some(scroller.clone())) { … } }
///     else { TableCards(columns = columns, cell = cell, scroller = Some(scroller.clone())) }
/// }
/// // later
/// scroller.scroll_to_row(&RowId::from("row-42"));
/// ```
///
/// The row lands at the top of the scroller, as far as its offset range allows.
/// Nothing happens for an unknown id or while no table is mounted. Rows
/// are matched by `TableRow(id = …)` on the wide form and `row_id` on the cards.
///
/// It also keeps a built `Table`'s place. A `Table(scroll_x)` or
/// `Table(scroll_y)` holding a scroller records its scroll offset into it, and
/// a table that mounts later with the same scroller starts where the last one
/// was. So a table rebuilt from new rows (after a save, a filter) keeps its
/// horizontal and vertical scroll, as long as the scroller is made outside
/// the part of the tree that rebuilds:
///
/// ```ignore
/// let scroller = TableScroller::new();
/// ui! {
///     match rows.get() {
///         rows => {
///             Table(scroll_x = true, scroller = Some(scroller.clone())) {
///                 for r in rows { … }
///             }
///         }
///     }
/// }
/// ```
///
/// [`offset`](Self::offset) reads the place and [`set_offset`](Self::set_offset)
/// moves it: `set_offset(0.0, 0.0)` before showing unrelated rows starts the
/// next table at the top. A new scroller for each table also starts it at the
/// top. The virtualized form and `TableCards` neither record nor restore an
/// offset; they keep their own scroll across a change of rows.
#[derive(Clone, Default, runtime_core::Remote)]
pub struct TableScroller(Rc<TableScrollerInner>);

#[derive(Default)]
struct TableScrollerInner {
    target: RefCell<Option<(u64, ScrollFn)>>,
    port: RefCell<Option<Port>>,
    offset: Cell<(f32, f32)>,
    next_token: Cell<u64>,
}

/// The scroller of the built `Table` that mounted last with this
/// `TableScroller`.
struct Port {
    token: u64,
    handle: Ref<ScrollViewHandle>,
    /// Whether the table has taken the recorded offset (or had none to take).
    /// Its scroller's reports are recorded only from then on.
    settled: bool,
}

impl TableScroller {
    /// A scroller no table is using yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// Scroll the mounted table to the row with this id.
    pub fn scroll_to_row(&self, id: &RowId) {
        // Cloned out: the host call must not run with the slot borrowed.
        let target = self.0.target.borrow().as_ref().map(|(_, f)| f.clone());
        if let Some(scroll) = target {
            scroll(id);
        }
    }

    /// The scroll offset `(x, y)` of the built `Table` using this scroller:
    /// the last one its scroller reported, or the one a table will start at.
    /// `(0, 0)` until a table has scrolled.
    pub fn offset(&self) -> (f32, f32) {
        self.0.offset.get()
    }

    /// Move the built `Table` using this scroller to the offset `(x, y)`, and
    /// make it the offset the next table to mount with this scroller starts at.
    /// The scroller clamps it to its range.
    pub fn set_offset(&self, x: f32, y: f32) {
        self.0.offset.set((x, y));
        // Cloned out: the host call must not run with the slot borrowed.
        let handle = self.0.port.borrow_mut().as_mut().map(|port| {
            port.settled = true;
            port.handle
        });
        if let Some(handle) = handle {
            handle.with(|h| h.scroll_to(x, y));
        }
    }

    /// Point this scroller at a newly mounted table. The token keeps a table
    /// leaving later from clearing the one that replaced it (a breakpoint
    /// switch mounts one form before the other's cleanup runs).
    pub(super) fn attach(&self, scroll: ScrollFn) -> u64 {
        let token = self.mint();
        *self.0.target.borrow_mut() = Some((token, scroll));
        token
    }

    /// Make `handle`, a newly built `Table`'s scroller, the one whose offset
    /// this records. It starts recording once it has taken the current
    /// offset ([`restore`](Self::restore)), or at once when that is `(0, 0)`.
    pub(super) fn attach_port(&self, handle: Ref<ScrollViewHandle>) -> u64 {
        let token = self.mint();
        let settled = self.0.offset.get() == (0.0, 0.0);
        *self.0.port.borrow_mut() = Some(Port { token, handle, settled });
        token
    }

    /// Scroll the table `token` names to the recorded offset, once: its
    /// content has laid out. Nothing when a later table took the port.
    pub(super) fn restore(&self, token: u64) {
        let handle = {
            let mut port = self.0.port.borrow_mut();
            match port.as_mut() {
                Some(port) if port.token == token && !port.settled => {
                    port.settled = true;
                    port.handle
                }
                _ => return,
            }
        };
        let (x, y) = self.0.offset.get();
        handle.with(|h| h.scroll_to(x, y));
    }

    /// A scroll report from the table `token` names.
    pub(super) fn record(&self, token: u64, x: f32, y: f32) {
        let current = self.0.port.borrow().as_ref().is_some_and(|port| port.token == token && port.settled);
        if current {
            self.0.offset.set((x, y));
        }
    }

    fn mint(&self) -> u64 {
        let token = self.0.next_token.get();
        self.0.next_token.set(token + 1);
        token
    }

    fn detach(&self, token: u64) {
        let mut target = self.0.target.borrow_mut();
        if target.as_ref().is_some_and(|(t, _)| *t == token) {
            *target = None;
        }
    }

    /// Drop the port the table `token` names, keeping the recorded offset for
    /// the next table.
    fn detach_port(&self, token: u64) {
        let mut port = self.0.port.borrow_mut();
        if port.as_ref().is_some_and(|p| p.token == token) {
            *port = None;
        }
    }
}

/// [`detach_on_cleanup`] for a table's port ([`TableScroller::attach_port`]).
pub(super) fn detach_port_on_cleanup(scroller: TableScroller, token: u64) {
    runtime_core::on_scope_drop(move || scroller.detach_port(token));
}

/// Detach when the calling component's scope ends, so a scroller outliving the
/// table doesn't reach into handles it unmounted.
pub(super) fn detach_on_cleanup(scroller: TableScroller, token: u64) {
    runtime_core::on_scope_drop(move || scroller.detach(token));
}

/// [`detach_on_cleanup`] for a table that attaches later, at mount.
pub(super) fn detach_on_cleanup_cell(scroller: TableScroller, token: Rc<Cell<Option<u64>>>) {
    runtime_core::on_scope_drop(move || {
        if let Some(token) = token.get() {
            scroller.detach(token);
        }
    });
}

/// The fill for a built table's first row (`table::bind_row`) that applies
/// the offset an earlier table recorded ([`TableScroller::restore`]) once
/// the row first lays out with a width: its content then has a size, so the
/// scroller won't clamp the offset to 0. The layout subscription lives
/// until the building scope drops.
pub(super) fn restore_on_first_layout(
    scroller: TableScroller,
    token: u64,
) -> impl FnOnce(runtime_core::ViewHandle) + 'static {
    let sub: Rc<RefCell<Option<runtime_core::LayoutSubscription>>> = Rc::default();
    {
        let sub = sub.clone();
        runtime_core::on_scope_drop(move || drop(sub.borrow_mut().take()));
    }
    move |row| {
        // Seeded from the current frame where the backend has one, so a
        // backend whose layout callback fires only on a change restores too.
        if row.frame().is_some_and(|f| f.width > 0.0) {
            scroller.restore(token);
            return;
        }
        let on_layout = row.on_layout(move |width, _| {
            if width > 0.0 {
                scroller.restore(token);
            }
        });
        *sub.borrow_mut() = Some(on_layout);
    }
}

/// The scroll offset that brings `target` to the top of a table's rows: its
/// window `y` less the first body row's. `rows` is every body row in order;
/// `None` when the row is unknown or isn't laid out.
pub(super) fn row_offset(rows: &[(Option<&RowId>, Option<ViewportRect>)], target: &RowId) -> Option<f32> {
    let first = rows.first()?.1?;
    let (_, frame) = rows.iter().find(|(id, _)| *id == Some(target))?;
    Some(frame.as_ref()?.y - first.y)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(y: f32) -> Option<ViewportRect> {
        Some(ViewportRect { x: 0.0, y, width: 100.0, height: 40.0 })
    }

    /// The frames are window coordinates, which already include whatever the
    /// scroller's current offset is: the difference doesn't move with it.
    #[test]
    fn row_offset_is_the_distance_from_the_first_body_row() {
        let (a, b) = (RowId::from("a"), RowId::from("b"));
        let at_rest = [(Some(&a), rect(100.0)), (Some(&b), rect(180.0))];
        assert_eq!(row_offset(&at_rest, &b), Some(80.0));
        assert_eq!(row_offset(&at_rest, &a), Some(0.0));
        let scrolled = [(Some(&a), rect(40.0)), (Some(&b), rect(120.0))];
        assert_eq!(row_offset(&scrolled, &b), Some(80.0), "already scrolled by 60");
    }

    /// A band has no id, but it is still what the scroller starts with.
    #[test]
    fn row_offset_counts_an_unidentified_leading_row() {
        let b = RowId::from("b");
        assert_eq!(row_offset(&[(None, rect(0.0)), (Some(&b), rect(30.0))], &b), Some(30.0));
    }

    #[test]
    fn row_offset_needs_a_known_laid_out_row() {
        let a = RowId::from("a");
        assert_eq!(row_offset(&[], &a), None);
        assert_eq!(row_offset(&[(None, rect(0.0))], &a), None, "unknown id");
        assert_eq!(row_offset(&[(None, rect(0.0)), (Some(&a), None)], &a), None, "not laid out");
        assert_eq!(row_offset(&[(None, None), (Some(&a), rect(5.0))], &a), None, "no anchor");
    }

    /// One form replacing the other: the old table's late cleanup must not
    /// clear the new one's target.
    #[test]
    fn a_stale_detach_does_not_clear_the_new_target() {
        let scroller = TableScroller::new();
        let hits = Rc::new(Cell::new(0));
        let (a, b) = (hits.clone(), hits.clone());
        let old = scroller.attach(Rc::new(move |_| a.set(a.get() + 1)));
        let new = scroller.attach(Rc::new(move |_| b.set(b.get() + 10)));
        scroller.detach(old);
        scroller.scroll_to_row(&RowId::from("x"));
        assert_eq!(hits.get(), 10);
        scroller.detach(new);
        scroller.scroll_to_row(&RowId::from("x"));
        assert_eq!(hits.get(), 10, "no table mounted: nothing happens");
    }
}
