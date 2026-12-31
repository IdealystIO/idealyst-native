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
//! One selection at a time. It may run across texts, as a drag down a
//! chat message's paragraphs does: its two ends are points in texts, and
//! every selectable text between them in tree order (the order the page
//! reads in) is selected in whole or in part. A press anywhere else
//! clears it. Copying joins the selected parts with line breaks.
//!
//! The selection made last is the current one. Selecting read-only text
//! takes focus from a field (on a mouse press, or at a long press), as a
//! browser, AppKit and UIKit do, and focus or an edit reaching a field
//! afterwards clears the read-only selection. A field that keeps focus
//! anyway (its `on_blur` says so, or the press was in a `preserves_focus`
//! region, or inside the focused view) yields Copy to the newer selection.

use std::ops::Range;

use runtime_shared::UserSelect;

use crate::backend_impl::WgpuBackend;
use crate::node::{NodeKind, WgpuNode};

/// A point in a read-only text: a byte offset into the text it draws.
#[derive(Clone)]
pub(crate) struct TextPoint {
    pub node: WgpuNode,
    pub index: usize,
}

/// A selection in read-only text, from `anchor` to `caret`.
pub(crate) struct TextSelection {
    /// The end that stays put while a drag extends it.
    pub anchor: TextPoint,
    /// The end that follows the pointer.
    pub caret: TextPoint,
    /// The selected part of each text it covers, in tree order. Filled by
    /// [`WgpuBackend::set_text_selection`].
    parts: Vec<(WgpuNode, Range<usize>)>,
}

impl TextSelection {
    /// A selection from `anchor` to `caret`.
    pub fn new(anchor: TextPoint, caret: TextPoint) -> Self {
        TextSelection { anchor, caret, parts: Vec::new() }
    }

    /// A selection inside one text.
    pub fn within(node: &WgpuNode, anchor: usize, caret: usize) -> Self {
        Self::new(TextPoint { node: node.clone(), index: anchor }, TextPoint { node: node.clone(), index: caret })
    }

    /// The part of `node`'s text this selection covers, if any.
    pub fn range_in(&self, node: &WgpuNode) -> Option<Range<usize>> {
        self.parts.iter().find(|(n, _)| std::rc::Rc::ptr_eq(n, node)).map(|(_, r)| r.clone())
    }

    /// Whether `node` holds the selection's start (its first part in
    /// reading order) and its end (its last), where the touch handles
    /// stand.
    pub fn holds_ends(&self, node: &WgpuNode) -> (bool, bool) {
        let is = |part: Option<&(WgpuNode, Range<usize>)>| part.is_some_and(|(n, _)| std::rc::Rc::ptr_eq(n, node));
        (is(self.parts.first()), is(self.parts.last()))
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
    /// `at`, by where the text was laid out (its content box), the point
    /// taken into the text's own layout px (`placement::Drawn::local`).
    pub(crate) fn text_index_at(&self, node: &WgpuNode, at: (f32, f32)) -> usize {
        let local = crate::host::local_point(self, node, at);
        let layout = node.borrow().layout;
        let content = self.layout.content_box_of(layout);
        let mut text = self.text.borrow_mut();
        text.ensure_shaped(&mut self.font_system.borrow_mut(), layout);
        let Some(entry) = text.buffers.get(&layout) else { return 0 };
        entry.buffer.hit(local.0 - content.x, local.1 - content.y).min(entry.buffer.text().len())
    }

    /// The selected text, if a non-empty selection exists: each selected
    /// text's part, joined with line breaks.
    pub(crate) fn selected_text(&self) -> Option<String> {
        let sel = self.text_selection.as_ref()?;
        let parts: Vec<String> = sel
            .parts
            .iter()
            .filter_map(|(node, range)| {
                let text = self.drawn_text(node);
                let range = clamp_to_chars(&text, range.clone());
                (!range.is_empty()).then(|| text[range].to_string())
            })
            .collect();
        (!parts.is_empty()).then(|| parts.join("\n"))
    }

    /// Set the selection (or clear it with `None`), working out the part
    /// of each text it covers, and redraw when that changed.
    pub(crate) fn set_text_selection(&mut self, next: Option<TextSelection>) {
        let next = next.map(|mut sel| {
            sel.parts = self.selection_parts(&sel.anchor, &sel.caret);
            sel
        });
        let parts = |s: &Option<TextSelection>| -> Vec<(*const (), Range<usize>)> {
            s.iter()
                .flat_map(|s| s.parts.iter().map(|(n, r)| (std::rc::Rc::as_ptr(n) as *const (), r.clone())))
                .collect()
        };
        let same = parts(&self.text_selection) == parts(&next);
        self.text_selection = next;
        if !same {
            crate::scheduler::request_redraw();
        }
    }

    /// The part of each text from `a` to `b` (in either order): within one
    /// text its range; across texts, the first from its point to its end,
    /// those between whole, the last from its start to its point. A point
    /// in a text that is no longer selectable keeps the selection to that
    /// one text.
    fn selection_parts(&self, a: &TextPoint, b: &TextPoint) -> Vec<(WgpuNode, Range<usize>)> {
        if std::rc::Rc::ptr_eq(&a.node, &b.node) {
            return vec![(a.node.clone(), a.index.min(b.index)..a.index.max(b.index))];
        }
        let texts = crate::host::selectable_texts(self);
        let at = |p: &TextPoint| texts.iter().position(|n| std::rc::Rc::ptr_eq(n, &p.node));
        let (Some(ia), Some(ib)) = (at(a), at(b)) else {
            return vec![(a.node.clone(), a.index..a.index)];
        };
        let ((first, i0), (last, i1)) = if (ia, a.index) <= (ib, b.index) { ((a, ia), (b, ib)) } else { ((b, ib), (a, ia)) };
        let mut parts = vec![(first.node.clone(), first.index..self.drawn_text(&first.node).len())];
        for node in &texts[i0 + 1..i1] {
            parts.push((node.clone(), 0..self.drawn_text(node).len()));
        }
        parts.push((last.node.clone(), 0..last.index));
        parts
    }

    /// The point in read-only text a pointer at `at` selects to while it
    /// drags: the character under it in the selectable text it is over;
    /// past the side of a text's lines, the nearest character on its line;
    /// above a text (between two paragraphs) that text's start; below every
    /// text the last one's end. `None` with no selectable text.
    pub(crate) fn text_point_at(&self, at: (f32, f32)) -> Option<TextPoint> {
        let texts = crate::host::selectable_texts(self);
        // Each text's drawn box, before any rotation.
        let frame = |node: &WgpuNode| crate::host::absolute_drawn(self, node).map_or((0.0, 0.0, 0.0, 0.0), |d| d.rect());
        let hit = |node: &WgpuNode| TextPoint { node: node.clone(), index: self.text_index_at(node, at) };
        if let Some(node) = texts.iter().find(|n| {
            let (x, y, w, h) = frame(n);
            at.0 >= x && at.0 <= x + w && at.1 >= y && at.1 <= y + h
        }) {
            return Some(hit(node));
        }
        for node in &texts {
            let (_, y, _, h) = frame(node);
            if at.1 < y {
                return Some(TextPoint { node: node.clone(), index: 0 });
            }
            if at.1 <= y + h {
                return Some(hit(node));
            }
        }
        let last = texts.last()?;
        Some(TextPoint { node: last.clone(), index: self.drawn_text(last).len() })
    }

    /// Select every selectable text on screen, first to last: the
    /// platform's select-all shortcut with a read-only selection.
    pub(crate) fn select_all_text(&mut self) {
        let texts = crate::host::selectable_texts(self);
        let (Some(first), Some(last)) = (texts.first(), texts.last()) else { return };
        let end = self.drawn_text(last).len();
        self.set_text_selection(Some(TextSelection::new(
            TextPoint { node: first.clone(), index: 0 },
            TextPoint { node: last.clone(), index: end },
        )));
    }

    /// Whether `a` comes before `b` in the page's reading order (tree
    /// order of the selectable texts, then the offset in a text).
    pub(crate) fn text_point_before(&self, a: &TextPoint, b: &TextPoint) -> bool {
        if std::rc::Rc::ptr_eq(&a.node, &b.node) {
            return a.index < b.index;
        }
        let texts = crate::host::selectable_texts(self);
        let at = |p: &TextPoint| texts.iter().position(|n| std::rc::Rc::ptr_eq(n, &p.node));
        at(a) < at(b)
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
