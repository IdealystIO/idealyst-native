//! Keyboard focus survives a node being moved.
//!
//! The keyed reconciler moves a mounted row with `Host::insert_at`, and
//! `insert` / `insert_many` of a node already in the document move it too.
//! A DOM `insertBefore` / `appendChild` of a connected node is a remove and
//! an insert, and the remove blurs whatever had focus inside the node: a
//! list reordered from the keyboard (Alt+Up on the focused row) left focus
//! on `<body>`, so the next key did nothing (#3350). Native toolkits move
//! a view without resigning its first responder, so the web alone lost it.
//! It is the focus half of what [`crate::scroll_keep`] does for scroll
//! offsets.
//!
//! Two layers:
//!
//! - [`place`] moves a connected node with `Element.moveBefore` where the
//!   browser has it. That move is atomic: focus, selection, scroll offsets,
//!   animations and iframes all survive, and no blur/focus events fire.
//! - Where `moveBefore` is missing or refuses the move (and for the
//!   fragment path of `insert_many`), [`before_move`] records
//!   `document.activeElement` when it sits inside the node being moved,
//!   with the selection of a text field, and [`restore`] focuses it again
//!   once the insert has landed. The browser fires blur then focus around
//!   the move in this path; the element ends up focused either way.
//!
//! A node not yet in the document has nothing focused inside it, so a fresh
//! insert costs one `isConnected` read.

use web_glue::JsCast;
use web_glue::dom::{Element, HtmlElement, HtmlInputElement, HtmlTextAreaElement, Node};

/// The focused element inside a node about to move, and its text selection.
pub(crate) struct KeptFocus {
    el: HtmlElement,
    selection: Option<(u32, u32)>,
}

#[cfg(test)]
thread_local! {
    /// Tests force the fallback path, which the test browser's
    /// `moveBefore` would otherwise never reach.
    static NO_MOVE_BEFORE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
pub(crate) fn set_move_before_disabled(off: bool) {
    NO_MOVE_BEFORE.with(|c| c.set(off));
}

fn move_before_allowed() -> bool {
    #[cfg(test)]
    if NO_MOVE_BEFORE.with(std::cell::Cell::get) {
        return false;
    }
    true
}

/// Put `child` before `reference` in `parent` (`None` appends), moving it
/// with `moveBefore` when it is already in the document.
pub(crate) fn place(parent: &Node, child: &Node, reference: Option<&Node>) {
    if child.is_connected()
        && parent.is_connected()
        && move_before_allowed()
        && parent.move_before(child, reference)
    {
        return;
    }
    let kept = before_move(child);
    parent.insert_before(child, reference).expect("insert_before failed");
    restore(kept);
}

/// Record the focused element when it is `node` or inside it, while the
/// node is still in the document.
pub(crate) fn before_move(node: &Node) -> Option<KeptFocus> {
    if !node.is_connected() {
        return None;
    }
    let active: Element = web_glue::dom::window()?.document()?.active_element()?;
    if !node.contains(Some(active.as_ref())) {
        return None;
    }
    let selection = if let Some(i) = active.dyn_ref::<HtmlInputElement>() {
        // `selectionStart` is null on inputs without a caret (checkbox,
        // range, …); those keep no selection.
        i.selection_start().ok().flatten().zip(i.selection_end().ok().flatten())
    } else if let Some(t) = active.dyn_ref::<HtmlTextAreaElement>() {
        t.selection_start().ok().flatten().zip(t.selection_end().ok().flatten())
    } else {
        None
    };
    let el = active.dyn_into::<HtmlElement>().ok()?;
    Some(KeptFocus { el, selection })
}

/// The move landed: focus the recorded element again if it is back in the
/// document and lost focus, and put its selection back.
pub(crate) fn restore(kept: Option<KeptFocus>) {
    let Some(KeptFocus { el, selection }) = kept else { return };
    if !el.is_connected() {
        return;
    }
    let still = web_glue::dom::window()
        .and_then(|w| w.document())
        .and_then(|d| d.active_element())
        .is_some_and(|a| a.is_same_node(Some(el.as_ref())));
    if !still {
        // `preventScroll`: the element was where the user was looking
        // before the move; the move must not scroll the page to it.
        let _ = el.focus_prevent_scroll();
    }
    if let Some((start, end)) = selection {
        if let Some(i) = el.dyn_ref::<HtmlInputElement>() {
            let _ = i.set_selection_range(start, end);
        } else if let Some(t) = el.dyn_ref::<HtmlTextAreaElement>() {
            let _ = t.set_selection_range(start, end);
        }
    }
}
