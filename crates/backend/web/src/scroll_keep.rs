//! Scroll offsets survive a scroller leaving the document.
//!
//! A browser drops an element's scroll position when the element leaves
//! the document: its box is destroyed, and inserting it again lays it out
//! at the top. Native scroll views keep their offset while detached. The
//! navigators detach a kept screen (`clear_children` on the outlet) and
//! insert the same node when it is shown again, and a keyed list moves a
//! row with `insertBefore` where the browser has no `moveBefore`
//! (`focus_keep::place`), which is a remove and an insert, so without
//! this the web alone brought every scroller inside a kept screen or a
//! moved row back at the top (#2933).
//!
//! The backend therefore keeps the offsets itself:
//!
//! - every scroller the backend makes (`scroll_view`, the virtualizer and
//!   virtual grid containers) carries [`SCROLLER_ATTR`] ([`mark`]);
//! - before a subtree leaves the document ([`before_detach`]), the
//!   scrollers in it with a non-zero offset are recorded while their
//!   offset can still be read;
//! - after any insert ([`after_attach`]), each recorded scroller that is
//!   back in the document gets its offset written again. Web layout is
//!   CSS, so the content size is known as soon as the node is connected
//!   and the write is not clamped;
//! - a recorded scroller whose subtree is released for good is forgotten
//!   ([`released`]), so the record never keeps a discarded subtree alive
//!   (an element handle is a GC root).
//!
//! Nothing is queried until the page has made a scroller, so a tree with
//! none pays one thread-local read per detach.

use std::cell::{Cell, RefCell};

use web_glue::JsCast;
use web_glue::dom::{Element, Node};

/// Marks an element the backend made as a scroll container.
pub(crate) const SCROLLER_ATTR: &str = "data-iscroll";

const SELECTOR: &str = "[data-iscroll]";

thread_local! {
    /// Whether any scroller was ever made: until then there is nothing to
    /// keep and detaches skip the query.
    static ANY_SCROLLER: Cell<bool> = const { Cell::new(false) };
    /// Scrollers out of the document with the offset they left at.
    static DETACHED: RefCell<Vec<(Element, i32, i32)>> = const { RefCell::new(Vec::new()) };
}

/// Stamp `el` as a scroller whose offset survives a detach.
pub(crate) fn mark(el: &Element) {
    let _ = el.set_attribute(SCROLLER_ATTR, "");
    ANY_SCROLLER.with(|c| c.set(true));
}

fn record(el: Element) {
    let (x, y) = (el.scroll_left(), el.scroll_top());
    if (x, y) == (0, 0) {
        return;
    }
    DETACHED.with(|d| {
        let mut d = d.borrow_mut();
        // A scroller recorded earlier and moved again: keep one entry.
        d.retain(|(e, _, _)| !e.is_same_node(Some(el.unchecked_ref::<Node>())));
        d.push((el, x, y));
    });
}

fn record_under(root: &Element) {
    let Ok(list) = root.query_selector_all(SELECTOR) else { return };
    for i in 0..list.length() {
        if let Some(el) = list.item(i).and_then(|n| n.dyn_into::<Element>().ok()) {
            record(el);
        }
    }
}

/// `node` and everything under it is about to leave the document (or be
/// moved, which leaves it for an instant).
pub(crate) fn before_detach(node: &Node) {
    if !ANY_SCROLLER.with(Cell::get) || !node.is_connected() {
        return;
    }
    let Some(el) = node.dyn_ref::<Element>() else { return };
    if el.has_attribute(SCROLLER_ATTR) {
        record(el.clone());
    }
    record_under(el);
}

/// Every child of `node` is about to leave the document; `node` stays.
pub(crate) fn before_detach_children(node: &Node) {
    if !ANY_SCROLLER.with(Cell::get) || !node.is_connected() {
        return;
    }
    if let Some(el) = node.dyn_ref::<Element>() {
        record_under(el);
    }
}

/// Something was inserted: give each recorded scroller that is back in the
/// document the offset it left at.
pub(crate) fn after_attach() {
    let back: Vec<(Element, i32, i32)> = DETACHED.with(|d| {
        let mut d = d.borrow_mut();
        if d.is_empty() {
            return Vec::new();
        }
        let (back, away) = std::mem::take(&mut *d).into_iter().partition(|(e, _, _)| e.is_connected());
        *d = away;
        back
    });
    for (el, x, y) in back {
        el.set_scroll_left(x);
        el.set_scroll_top(y);
    }
}

/// `node`'s subtree is discarded: forget the scrollers recorded in it.
pub(crate) fn released(node: &Node) {
    DETACHED.with(|d| {
        let mut d = d.borrow_mut();
        if d.is_empty() {
            return;
        }
        d.retain(|(e, _, _)| !node.contains(Some(e.unchecked_ref::<Node>())));
    });
}

#[cfg(test)]
pub(crate) fn recorded_len() -> usize {
    DETACHED.with(|d| d.borrow().len())
}
