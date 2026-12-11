//! Selecting read-only text to copy it, as on web: a mouse drag over a
//! text the app lets the reader select picks characters, a double-click a
//! word, a triple-click a paragraph, and the platform's copy shortcut puts
//! the selection on the clipboard.
//!
//! Which texts are selectable follows CSS `user-select`, inherited: walking
//! up from the text, the first answer wins. A `user_select` style decides
//! (`Text` or `All` selects, `None` doesn't); the text's own `selectable`
//! flag (`text(selectable = true)`) counts as its own `user-select: text`,
//! as on web, so it stays selectable inside a `None` ancestor; with neither
//! anywhere it isn't selectable (GPU text, like native labels, opts in).
//! `All` selects the whole text on any click, as a browser does.
//!
//! One selection at a time, inside one text node; a press anywhere else
//! clears it.

use std::ops::Range;

use runtime_shared::UserSelect;

use crate::backend_impl::WgpuBackend;
use crate::node::{NodeKind, WgpuNode};

/// A selection in a read-only text: byte offsets into the text it draws.
pub(crate) struct TextSelection {
    pub node: WgpuNode,
    /// The end that stays put while a drag extends it.
    pub anchor: usize,
    /// The end that follows the pointer.
    pub caret: usize,
}

impl TextSelection {
    pub fn range(&self) -> Range<usize> {
        self.anchor.min(self.caret)..self.anchor.max(self.caret)
    }
}

/// How a text may be selected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Selectable {
    /// By characters, words and paragraphs.
    Text,
    /// Only as a whole (`user_select: All`).
    All,
}

/// Whether the deepest node of `path` (root first) is a text the reader
/// may select, and how. See the module docs for the rule.
pub(crate) fn selectable_text(path: &[WgpuNode]) -> Option<(WgpuNode, Selectable)> {
    let deepest = path.last()?;
    if !matches!(deepest.borrow().kind, NodeKind::Text { .. }) {
        return None;
    }
    for node in path.iter().rev() {
        let n = node.borrow();
        match n.style.as_ref().and_then(|s| s.user_select) {
            Some(UserSelect::None) => return None,
            Some(UserSelect::Text) => return Some((deepest.clone(), Selectable::Text)),
            Some(UserSelect::All) => return Some((deepest.clone(), Selectable::All)),
            Some(UserSelect::Auto) | None => {}
        }
        if std::ptr::eq(node, deepest) && n.selectable {
            return Some((deepest.clone(), Selectable::Text));
        }
    }
    None
}

impl WgpuBackend {
    /// The text `node` draws: its shaped buffer's text, the string the
    /// selection's offsets index.
    pub(crate) fn drawn_text(&self, node: &WgpuNode) -> String {
        let layout = node.borrow().layout;
        let mut text = self.text.borrow_mut();
        text.ensure_shaped(&mut self.font_system.borrow_mut(), layout);
        text.buffers.get(&layout).map(|e| e.buffer.text().to_string()).unwrap_or_default()
    }

    /// The character boundary in `node`'s text nearest the absolute point
    /// `at`, by where the text was laid out (its content box).
    pub(crate) fn text_index_at(&self, node: &WgpuNode, at: (f32, f32)) -> usize {
        let origin = crate::host::absolute_origin(self, node);
        let layout = node.borrow().layout;
        let content = self.layout.content_box_of(layout);
        let mut text = self.text.borrow_mut();
        text.ensure_shaped(&mut self.font_system.borrow_mut(), layout);
        let Some(entry) = text.buffers.get(&layout) else { return 0 };
        entry.buffer.hit(at.0 - origin.0 - content.x, at.1 - origin.1 - content.y).min(entry.buffer.text().len())
    }

    /// The selected text, if a non-empty selection exists.
    pub(crate) fn selected_text(&self) -> Option<String> {
        let sel = self.text_selection.as_ref()?;
        let text = self.drawn_text(&sel.node);
        let range = clamp_to_chars(&text, sel.range());
        (!range.is_empty()).then(|| text[range].to_string())
    }

    /// Set the selection (or clear it with `None`), redrawing when it
    /// changed.
    pub(crate) fn set_text_selection(&mut self, next: Option<TextSelection>) {
        let same = match (&self.text_selection, &next) {
            (None, None) => true,
            (Some(a), Some(b)) => std::rc::Rc::ptr_eq(&a.node, &b.node) && a.range() == b.range(),
            _ => false,
        };
        self.text_selection = next;
        if !same {
            crate::scheduler::request_redraw();
        }
    }
}

/// `range` clamped to `text` and shrunk to character boundaries: the
/// text can change under a selection.
pub(crate) fn clamp_to_chars(text: &str, range: Range<usize>) -> Range<usize> {
    let floor = |mut i: usize| {
        i = i.min(text.len());
        while !text.is_char_boundary(i) {
            i -= 1;
        }
        i
    };
    floor(range.start)..floor(range.end)
}
