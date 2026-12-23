//! TextArea primitive (controlled, multi-line).
//!
//! Same shape as [`crate::primitives::text_input::text_input`] but
//! accepts newlines and renders multi-line. Web maps to
//! `<textarea>` (multi-line, undo/redo, scroll, tab — everything the
//! browser already does for editable text). iOS would map to
//! `UITextView`; Android to `EditText` with `inputType="textMultiLine"`.
//! The wgpu render backend currently surfaces it as an "Unsupported"
//! placeholder — a native multi-line editor on the wgpu side is the
//! obvious follow-up but lives outside the v1 surface.
//!
//! Why a separate primitive instead of a "multi-line" flag on
//! `TextInput`? The two have different keyboard semantics (Enter
//! submits vs. inserts newline), different default heights, and
//! different platform widget mappings. Keeping them separate keeps
//! each call site honest about which shape it wants.

use std::any::Any;
use std::ops::Range;
use std::rc::Rc;

use crate::primitives::portal::{AnchorTarget, ViewportRect};

/// Called when the caret moves or the selection changes, with the new
/// selection as a byte range into the current value (`start == end` for a
/// bare caret). Fires for moves that change no text — arrow keys, a click,
/// a drag-select — and after edits, so a host tracking the caret needs no
/// other signal. Set with `text_area(..).on_selection_change(..)`.
pub type SelectionChangeHandler = Rc<dyn Fn(Range<usize>)>;

/// Handle exposed to a parent via `Ref<TextAreaHandle>`. Backends
/// implement [`TextAreaOps`] to make it work.
///
/// Every range on this handle is a **byte range into the current value**
/// — the index space of `str` slicing, and of `codeblock` decoration
/// ranges. Native text widgets count UTF-16 code units; the ops trait
/// speaks those, and the handle converts once, here, so every backend
/// agrees on what a range means.
#[derive(Clone)]
pub struct TextAreaHandle {
    node: Rc<dyn Any>,
    ops: &'static dyn TextAreaOps,
}

impl TextAreaHandle {
    pub fn new(node: Rc<dyn Any>, ops: &'static dyn TextAreaOps) -> Self {
        Self { node, ops }
    }

    /// Move keyboard focus to this text area. Attach-safe, like
    /// [`TextInputHandle::focus`](crate::TextInputHandle::focus): before
    /// the node is attached the focus waits for attach (a `blur` cancels
    /// it).
    pub fn focus(&self) {
        self.ops.focus(&*self.node);
    }

    pub fn blur(&self) {
        self.ops.blur(&*self.node);
    }

    pub fn select_all(&self) {
        self.ops.select_all(&*self.node);
    }

    /// Replace the current selection (or insert at the caret if no
    /// selection) with `text`, then place the caret immediately
    /// after the inserted text. Fires the same on-change signal
    /// path a real keystroke would, so the controlling `Signal`
    /// stays in sync. See
    /// [`TextInputHandle::insert_text`](crate::TextInputHandle::insert_text)
    /// for the canonical use-case.
    pub fn insert_text(&self, text: &str) {
        self.ops.insert_text(&*self.node, text);
    }

    /// The text the widget holds right now. Usually equal to the
    /// controlling signal; it can run ahead of it between a keystroke and
    /// the signal write.
    pub fn value(&self) -> String {
        self.ops.value(&*self.node)
    }

    /// The caret or selection as a byte range into [`value`](Self::value)
    /// (`start == end` for a bare caret). `None` when the backend can't
    /// say (no native widget behind the handle).
    pub fn selection(&self) -> Option<Range<usize>> {
        let (start, end) = self.ops.selection_utf16(&*self.node)?;
        let value = self.value();
        Some(utf16_to_byte(&value, start)..utf16_to_byte(&value, end))
    }

    /// Place the caret (`start == end`) or select a byte range. Offsets
    /// past the end clamp to it, and an offset inside a multi-byte
    /// character moves back to that character's start. Doesn't move
    /// focus.
    pub fn set_selection(&self, range: Range<usize>) {
        let value = self.value();
        let start = byte_to_utf16(&value, range.start);
        let end = byte_to_utf16(&value, range.end.max(range.start));
        self.ops.set_selection_utf16(&*self.node, start, end);
    }

    /// Replace the byte range `range` of the value with `text` as one
    /// edit and leave the caret after it. Goes through the same path as
    /// [`insert_text`](Self::insert_text): the on-change handler fires
    /// once, and it is one step of the platform's undo history (on web,
    /// while the field is focused: a browser records only edits to the
    /// focused field).
    pub fn replace_range(&self, range: Range<usize>, text: &str) {
        self.set_selection(range);
        self.insert_text(text);
    }

    /// The caret's rectangle, viewport-relative like every anchor rect:
    /// zero-width (or the platform's caret width) and one line tall. With
    /// a selection it is the rect at the selection's *end*. `None` before
    /// the widget is laid out, or where the backend can't measure it.
    pub fn caret_rect(&self) -> Option<ViewportRect> {
        self.ops.caret_rect(&*self.node)
    }

    /// An [`AnchorTarget`] that follows the caret, for opening an
    /// `anchored_overlay` (a typeahead `Menu`) at it. The rect is read each
    /// time the overlay places itself, so it tracks the caret as text is
    /// typed.
    pub fn caret_anchor(&self) -> AnchorTarget {
        let handle = self.clone();
        AnchorTarget::from_fn(move || handle.caret_rect())
    }
}

pub trait TextAreaOps {
    /// Attach-safe focus — the same contract as
    /// [`TextInputOps::focus`](crate::primitives::text_input::TextInputOps::focus).
    fn focus(&self, node: &dyn Any);
    /// Drop focus; cancels a pending pre-attach focus.
    fn blur(&self, node: &dyn Any);
    fn select_all(&self, node: &dyn Any);
    /// See [`TextAreaHandle::insert_text`].
    fn insert_text(&self, node: &dyn Any, text: &str);
    /// The widget's current text. Default: empty, for a handle with no
    /// widget behind it.
    #[allow(unused_variables)]
    fn value(&self, node: &dyn Any) -> String {
        String::new()
    }
    /// `(start, end)` of the selection in UTF-16 code units, `start <=
    /// end`. Default: `None`.
    #[allow(unused_variables)]
    fn selection_utf16(&self, node: &dyn Any) -> Option<(usize, usize)> {
        None
    }
    /// Select `start..end` (UTF-16 code units, already clamped to the
    /// value and to character boundaries by the handle). Default: no-op.
    #[allow(unused_variables)]
    fn set_selection_utf16(&self, node: &dyn Any, start: usize, end: usize) {}
    /// See [`TextAreaHandle::caret_rect`]. Default: `None`.
    #[allow(unused_variables)]
    fn caret_rect(&self, node: &dyn Any) -> Option<ViewportRect> {
        None
    }
}

/// The byte offset of UTF-16 offset `units` in `s`, clamped to `s.len()`.
/// A unit count that lands inside a surrogate pair rounds down to the
/// character's start.
pub fn utf16_to_byte(s: &str, units: usize) -> usize {
    let mut seen = 0;
    for (byte, ch) in s.char_indices() {
        let next = seen + ch.len_utf16();
        if next > units {
            return byte;
        }
        seen = next;
    }
    s.len()
}

/// The UTF-16 offset of byte offset `byte` in `s`, clamped to the end. A
/// byte offset inside a multi-byte character counts from that
/// character's start.
pub fn byte_to_utf16(s: &str, byte: usize) -> usize {
    let mut byte = byte.min(s.len());
    while !s.is_char_boundary(byte) {
        byte -= 1;
    }
    s[..byte].encode_utf16().count()
}

/// The content height an autogrowing text area sizes from: its text's height,
/// or, while the value is empty, at least its placeholder's height wrapped at
/// the same width. A placeholder longer than one line then shows whole
/// instead of being clipped to the one-line box an empty value measures.
///
/// `shown_placeholder_h` is the placeholder's wrapped height when one is
/// showing (the value is empty and a placeholder is set), else `None`. Each
/// backend measures it with the font and width it draws the placeholder at,
/// then passes the result to [`resolve_text_area_height`] as `content_h`,
/// so `min_rows` / `max_rows` bound the placeholder like typed text.
/// Backends whose widget already lays the placeholder out as the field's text
/// (Android's `EditText` hint, the GPU engine's text buffer) get this for
/// free.
pub fn text_area_content_height(text_h: f32, shown_placeholder_h: Option<f32>) -> f32 {
    text_h.max(shown_placeholder_h.unwrap_or(0.0))
}

/// Resolve an autogrowing text area's border-box **height** from its measured
/// content — the shared cross-backend autosize math. Every backend computes
/// `content_h` (the glyph-layout height for the current width), `line_h` (the
/// font's single-line height), and `v_pad` (the per-edge vertical padding) from
/// its OWN real metrics, then calls this so the `min_rows`/`max_rows` → pixel
/// conversion is identical and uses each platform's true line height instead of
/// an estimate.
///
/// - floors at `max(1, min_rows)` lines so an empty box is never shorter than
///   its resting row count;
/// - caps at `max_rows` lines (the native widget then scrolls past it);
/// - adds `v_pad` to BOTH the top and bottom edge (web `box-sizing: border-box`
///   parity).
///
/// An explicit style `min_height`/`max_height` still applies on top (the layout
/// engine clamps the returned height), so authors keep a pixel-precise override.
pub fn resolve_text_area_height(
    content_h: f32,
    line_h: f32,
    v_pad: f32,
    min_rows: Option<u32>,
    max_rows: Option<u32>,
) -> f32 {
    let pad = v_pad.max(0.0) * 2.0;
    let line = line_h.max(0.0);
    let floor_rows = min_rows.unwrap_or(1).max(1) as f32;
    let mut h = content_h.max(0.0) + pad;
    h = h.max(floor_rows * line + pad);
    if let Some(mx) = max_rows {
        let cap = (mx.max(1) as f32) * line + pad;
        h = h.min(cap);
    }
    h
}


#[cfg(test)]
mod resolve_height_tests {
    use super::{resolve_text_area_height, text_area_content_height};

    #[test]
    fn regression_empty_text_area_sizes_from_a_wrapping_placeholder() {
        // Empty value (no text height) and a placeholder that wraps to two
        // 20pt lines: the box holds both lines, not one.
        let content = text_area_content_height(0.0, Some(40.0));
        assert_eq!(resolve_text_area_height(content, 20.0, 8.0, None, None), 56.0);
        // Still bounded by `max_rows`, like typed text.
        assert_eq!(resolve_text_area_height(content, 20.0, 8.0, None, Some(1)), 36.0);
    }

    #[test]
    fn typed_text_sizes_from_the_text_alone() {
        // Once there is text, no placeholder shows and only the text counts.
        assert_eq!(text_area_content_height(20.0, None), 20.0);
        // A shown placeholder never shrinks the box below the text's height.
        assert_eq!(text_area_content_height(60.0, Some(40.0)), 60.0);
    }

    // line_h = 20, v_pad = 8 → padding contributes 16; one line + pad = 36.

    #[test]
    fn empty_floors_at_one_line_when_no_min_rows() {
        // No content, no floor → exactly one line + padding.
        assert_eq!(resolve_text_area_height(0.0, 20.0, 8.0, None, None), 36.0);
    }

    #[test]
    fn floors_at_min_rows() {
        // Three-row floor with one line of content → 3 lines + padding.
        assert_eq!(resolve_text_area_height(20.0, 20.0, 8.0, Some(3), None), 76.0);
    }

    #[test]
    fn grows_with_content_between_floor_and_cap() {
        // Five lines of content, floor 3, cap 8 → content wins.
        assert_eq!(resolve_text_area_height(100.0, 20.0, 8.0, Some(3), Some(8)), 116.0);
    }

    #[test]
    fn caps_at_max_rows_then_scrolls() {
        // Twelve lines of content but capped at 8 → 8 lines + padding (the
        // native widget scrolls the overflow).
        assert_eq!(resolve_text_area_height(240.0, 20.0, 8.0, Some(3), Some(8)), 176.0);
    }

    #[test]
    fn cap_below_floor_clamps_to_cap() {
        // Degenerate author input (max_rows < min_rows): the cap wins so the
        // box can't exceed its own stated maximum.
        assert_eq!(resolve_text_area_height(200.0, 20.0, 8.0, Some(6), Some(2)), 56.0);
    }

    #[test]
    fn zero_rows_treated_as_one_line() {
        // `min_rows(0)` / `max_rows(0)` are nonsense → clamped up to one line.
        assert_eq!(resolve_text_area_height(0.0, 20.0, 0.0, Some(0), Some(0)), 20.0);
    }
}

#[cfg(test)]
mod selection_tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    /// A widget that counts in UTF-16, the way every native text control does.
    struct FakeOps;
    struct Fake {
        value: RefCell<String>,
        sel: Cell<(usize, usize)>,
    }
    static FAKE: FakeOps = FakeOps;
    impl TextAreaOps for FakeOps {
        fn focus(&self, _: &dyn Any) {}
        fn blur(&self, _: &dyn Any) {}
        fn select_all(&self, _: &dyn Any) {}
        fn insert_text(&self, node: &dyn Any, text: &str) {
            let f = node.downcast_ref::<Fake>().unwrap();
            let units: Vec<u16> = f.value.borrow().encode_utf16().collect();
            let (a, b) = f.sel.get();
            let mut out: Vec<u16> = units[..a].to_vec();
            out.extend(text.encode_utf16());
            let caret = out.len();
            out.extend_from_slice(&units[b..]);
            *f.value.borrow_mut() = String::from_utf16(&out).unwrap();
            f.sel.set((caret, caret));
        }
        fn value(&self, node: &dyn Any) -> String {
            node.downcast_ref::<Fake>().unwrap().value.borrow().clone()
        }
        fn selection_utf16(&self, node: &dyn Any) -> Option<(usize, usize)> {
            Some(node.downcast_ref::<Fake>().unwrap().sel.get())
        }
        fn set_selection_utf16(&self, node: &dyn Any, start: usize, end: usize) {
            node.downcast_ref::<Fake>().unwrap().sel.set((start, end));
        }
    }

    fn handle(value: &str, sel: (usize, usize)) -> (TextAreaHandle, Rc<Fake>) {
        let fake = Rc::new(Fake { value: RefCell::new(value.into()), sel: Cell::new(sel) });
        (TextAreaHandle::new(fake.clone(), &FAKE), fake)
    }

    #[test]
    fn offsets_convert_across_multi_unit_characters() {
        // é: 2 bytes, 1 unit. 😀: 4 bytes, 2 units.
        let s = "aé😀b";
        assert_eq!(byte_to_utf16(s, 0), 0);
        assert_eq!(byte_to_utf16(s, 3), 2);
        assert_eq!(byte_to_utf16(s, 7), 4);
        assert_eq!(byte_to_utf16(s, 8), 5);
        assert_eq!(utf16_to_byte(s, 2), 3);
        assert_eq!(utf16_to_byte(s, 4), 7);
        assert_eq!(utf16_to_byte(s, 5), 8);
        // Inside a character rounds down; past the end clamps.
        assert_eq!(byte_to_utf16(s, 2), 1);
        assert_eq!(utf16_to_byte(s, 3), 3);
        assert_eq!(byte_to_utf16(s, 99), 5);
        assert_eq!(utf16_to_byte(s, 99), 8);
    }

    #[test]
    fn selection_reads_as_bytes() {
        let (h, _) = handle("é😀x", (1, 3));
        assert_eq!(h.selection(), Some(2..6));
    }

    /// The typeahead case from the ask: replace the partly typed `{dens`
    /// with the picked reference and leave the caret after it.
    #[test]
    fn replace_range_swaps_a_partial_reference_and_puts_the_caret_after() {
        let (h, fake) = handle("ROUND({adv} * {dens", (19, 19));
        assert_eq!(h.selection(), Some(19..19));
        h.replace_range(14..19, "{project.rock_density}");
        assert_eq!(*fake.value.borrow(), "ROUND({adv} * {project.rock_density}");
        let end = "ROUND({adv} * {project.rock_density}".len();
        assert_eq!(h.selection(), Some(end..end));
    }

    #[test]
    fn replace_range_counts_bytes_past_multi_byte_text() {
        let (h, fake) = handle("é {x", (4, 4));
        // Bytes 3..5 are `{x`; in UTF-16 they are units 2..4.
        h.replace_range(3..5, "{y}");
        assert_eq!(*fake.value.borrow(), "é {y}");
        assert_eq!(h.selection(), Some(6..6));
    }

    #[test]
    // The reversed `4..2` is this test's input: `set_selection` must
    // collapse a range an app builds backwards. It is never iterated,
    // so the lint's "yields no values" doesn't apply.
    #[allow(clippy::reversed_empty_ranges)]
    fn set_selection_collapses_a_reversed_range_to_its_start() {
        let (h, fake) = handle("abcdef", (0, 0));
        h.set_selection(4..2);
        assert_eq!(fake.sel.get(), (4, 4));
    }
}
