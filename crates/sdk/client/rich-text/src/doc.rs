//! The document model every backend shares: the app's source text, the
//! inline objects over it, and the DISPLAY text the native widget holds.
//!
//! The display text is the source with each object's range replaced by one
//! [`OBJECT_CHAR`] (U+FFFC, the character text systems use for an embedded
//! object: an `NSTextAttachment`, a GTK child anchor). The widget draws
//! that character as the object's chip. Because an object is ONE character
//! to the widget, the atomic behavior comes from the platform: the caret
//! cannot land inside it, an arrow key steps over it, Backspace next to it
//! deletes all of it, a selection includes it whole.
//!
//! The widget reports an edit as its new display text; [`Doc::apply_edit`]
//! turns that into the new source. Positions cross the same way: the
//! widget counts UTF-16 units of the display text, the app counts bytes of
//! the source, and an object is one unit on one side and its whole range
//! on the other.

use std::ops::Range;

use runtime_shared::Color;

/// The character a widget holds for each object: U+FFFC OBJECT
/// REPLACEMENT CHARACTER. One UTF-16 unit.
pub const OBJECT_CHAR: char = '\u{FFFC}';
const OBJECT_UNIT: u16 = 0xFFFC;

/// A range of the source that the editor draws as a chip and edits as one
/// unit. The source keeps the text (`{heading.drift_width}`); the chip
/// shows `label` (`Heading › Drift width`).
#[derive(Clone, Debug, PartialEq)]
pub struct InlineObject {
    /// Byte range into the source, like every other range in the editor.
    pub range: Range<usize>,
    /// What the chip reads.
    pub label: String,
    pub style: ChipStyle,
}

impl InlineObject {
    pub fn new(range: Range<usize>, label: impl Into<String>) -> Self {
        Self { range, label: label.into(), style: ChipStyle::default() }
    }

    pub fn style(mut self, style: ChipStyle) -> Self {
        self.style = style;
        self
    }
}

/// How a chip looks. A chip is drawn by the editor, not made of the
/// buffer's glyphs, so unlike a decoration it can carry padding and a
/// corner radius. `None` colors take the editor's text color and no fill.
#[derive(Clone, Debug, PartialEq)]
pub struct ChipStyle {
    pub background: Option<Color>,
    pub color: Option<Color>,
    /// Space left and right of the label, in points.
    pub padding_x: f32,
    /// Corner radius, in points.
    pub radius: f32,
}

impl Default for ChipStyle {
    fn default() -> Self {
        Self { background: None, color: None, padding_x: 4.0, radius: 4.0 }
    }
}

impl ChipStyle {
    pub fn background(mut self, c: impl Into<String>) -> Self {
        self.background = Some(Color(c.into()));
        self
    }
    pub fn color(mut self, c: impl Into<String>) -> Self {
        self.color = Some(Color(c.into()));
        self
    }
    pub fn padding_x(mut self, px: f32) -> Self {
        self.padding_x = px;
        self
    }
    pub fn radius(mut self, px: f32) -> Self {
        self.radius = px;
        self
    }
}

/// One stretch of the display text.
#[derive(Clone, Debug, PartialEq)]
enum Segment {
    /// Source bytes `src`, shown as-is at display units `disp`.
    Text { src: Range<usize>, disp: Range<usize> },
    /// Object `index`, shown as one unit at display unit `disp`.
    Object { index: usize, disp: usize },
}

/// Which side of an object a source position inside it moves to.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Bias {
    Before,
    After,
}

/// The source, its objects, and the display text built from them.
#[derive(Clone, Debug)]
pub struct Doc {
    source: String,
    objects: Vec<InlineObject>,
    display: Vec<u16>,
    segments: Vec<Segment>,
}

/// What [`Doc::apply_edit`] made of a widget's edit.
#[derive(Clone, Debug, PartialEq)]
pub struct Edit {
    /// The source after the edit.
    pub source: String,
    /// The byte range of the OLD source that was replaced.
    pub replaced: Range<usize>,
    /// What replaced it.
    pub inserted: String,
}

impl Doc {
    /// Build the document. Objects are taken as the producer gives them,
    /// with the same tolerance decorations have for a producer that lags
    /// the buffer by a frame: an object that runs past the end, splits a
    /// character, is empty or overlaps an earlier one is dropped (that text
    /// shows plain until the producer catches up).
    pub fn new(source: impl Into<String>, objects: Vec<InlineObject>) -> Self {
        let source = source.into();
        let mut objects: Vec<InlineObject> = objects
            .into_iter()
            .filter(|o| {
                o.range.start < o.range.end
                    && o.range.end <= source.len()
                    && source.is_char_boundary(o.range.start)
                    && source.is_char_boundary(o.range.end)
            })
            .collect();
        objects.sort_by_key(|o| o.range.start);
        let mut kept: Vec<InlineObject> = Vec::with_capacity(objects.len());
        for o in objects {
            if kept.last().map_or(true, |k| k.range.end <= o.range.start) {
                kept.push(o);
            }
        }
        let mut display = Vec::with_capacity(source.len());
        let mut segments = Vec::new();
        let mut at = 0;
        for (index, o) in kept.iter().enumerate() {
            if at < o.range.start {
                let start = display.len();
                display.extend(source[at..o.range.start].encode_utf16());
                segments.push(Segment::Text { src: at..o.range.start, disp: start..display.len() });
            }
            segments.push(Segment::Object { index, disp: display.len() });
            display.push(OBJECT_UNIT);
            at = o.range.end;
        }
        if at < source.len() {
            let start = display.len();
            display.extend(source[at..].encode_utf16());
            segments.push(Segment::Text { src: at..source.len(), disp: start..display.len() });
        }
        Self { source, objects: kept, display, segments }
    }

    pub fn source(&self) -> &str {
        &self.source
    }

    /// The objects the document kept, in order.
    pub fn objects(&self) -> &[InlineObject] {
        &self.objects
    }

    /// The text the widget holds.
    pub fn display(&self) -> String {
        String::from_utf16_lossy(&self.display)
    }

    pub fn display_units(&self) -> &[u16] {
        &self.display
    }

    /// Each object with the display unit its [`OBJECT_CHAR`] sits at.
    pub fn placed_objects(&self) -> impl Iterator<Item = (usize, &InlineObject)> {
        self.segments.iter().filter_map(move |s| match s {
            Segment::Object { index, disp } => Some((*disp, &self.objects[*index])),
            Segment::Text { .. } => None,
        })
    }

    /// The object drawn at display unit `unit`, if there is one there.
    pub fn object_at_unit(&self, unit: usize) -> Option<&InlineObject> {
        self.placed_objects().find(|(d, _)| *d == unit).map(|(_, o)| o)
    }

    /// A display position (a boundary between units) as a source byte
    /// offset. Clamped to the end.
    pub fn display_to_source(&self, unit: usize) -> usize {
        for seg in &self.segments {
            match seg {
                Segment::Text { src, disp } => {
                    if unit < disp.end || (unit == disp.end && unit == disp.start) {
                        let within = unit.saturating_sub(disp.start);
                        return src.start + utf16_to_byte(&self.source[src.clone()], within);
                    }
                    if unit == disp.end {
                        return src.end;
                    }
                }
                Segment::Object { index, disp } => {
                    if unit <= *disp {
                        return self.objects[*index].range.start;
                    }
                    if unit == disp + 1 {
                        return self.objects[*index].range.end;
                    }
                }
            }
        }
        self.source.len()
    }

    /// A source byte offset as a display position. An offset strictly
    /// inside an object goes to its `bias` side; one inside a multi-byte
    /// character rounds down to the character.
    pub fn source_to_display(&self, byte: usize, bias: Bias) -> usize {
        let mut byte = byte.min(self.source.len());
        while !self.source.is_char_boundary(byte) {
            byte -= 1;
        }
        for seg in &self.segments {
            match seg {
                Segment::Text { src, disp } => {
                    if byte <= src.end {
                        let within = byte.saturating_sub(src.start);
                        return disp.start + self.source[src.start..src.start + within].encode_utf16().count();
                    }
                }
                Segment::Object { index, disp } => {
                    let r = &self.objects[*index].range;
                    if byte <= r.start {
                        return *disp;
                    }
                    if byte < r.end {
                        return match bias {
                            Bias::Before => *disp,
                            Bias::After => disp + 1,
                        };
                    }
                    if byte == r.end {
                        return disp + 1;
                    }
                }
            }
        }
        self.display.len()
    }

    /// A source byte range as display units, widened to whole objects.
    pub fn source_range_to_display(&self, range: Range<usize>) -> Range<usize> {
        let end = range.end.max(range.start);
        self.source_to_display(range.start, Bias::Before)..self.source_to_display(end, Bias::After)
    }

    /// The source a display range stands for — what a copy puts on the
    /// clipboard, so pasting it back gives the same references.
    pub fn source_for_display(&self, range: Range<usize>) -> String {
        let a = self.display_to_source(range.start);
        let b = self.display_to_source(range.end.max(range.start));
        self.source[a..b].to_owned()
    }

    /// Turn the widget's edit into a source edit. `new_display` is the
    /// widget's text after the edit; `caret` is its caret after the edit,
    /// in UTF-16 units of `new_display`.
    ///
    /// The edit is the stretch between the longest common prefix and
    /// suffix of the old and new display text, with the suffix kept from
    /// reaching past the caret. That bound is what makes deleting one of
    /// two identical-looking objects delete the right one: every object is
    /// the same [`OBJECT_CHAR`], so a bare prefix/suffix diff of `A￼￼B` →
    /// `A￼B` cannot tell which went, but the caret sits where the edit
    /// happened. The removed display stretch maps to whole objects in the
    /// source; [`OBJECT_CHAR`]s in the inserted text are dropped (typing or
    /// pasting cannot make an object — the producer does, from the text).
    pub fn apply_edit(&self, new_display: &[u16], caret: usize) -> Edit {
        let old = &self.display;
        let caret = caret.min(new_display.len());
        let max_suffix = new_display.len() - caret;
        let mut s = 0;
        while s < old.len() && s < new_display.len() && s < max_suffix && old[old.len() - 1 - s] == new_display[new_display.len() - 1 - s] {
            s += 1;
        }
        let mut p = 0;
        while p < old.len() - s && p < new_display.len() - s && old[p] == new_display[p] {
            p += 1;
        }
        // Never split a surrogate pair: move the cut outside it.
        if p > 0 && is_high_surrogate(old[p - 1]) {
            p -= 1;
        }
        if s > 0 && is_low_surrogate(old[old.len() - s]) && old.len() - s > p {
            s -= 1;
        }
        let removed = p..old.len() - s;
        let inserted: String = String::from_utf16_lossy(&new_display[p..new_display.len() - s])
            .chars()
            .filter(|c| *c != OBJECT_CHAR)
            .collect();
        let a = self.display_to_source(removed.start);
        let b = self.display_to_source(removed.end);
        let mut source = String::with_capacity(self.source.len() + inserted.len());
        source.push_str(&self.source[..a]);
        source.push_str(&inserted);
        source.push_str(&self.source[b..]);
        Edit { source, replaced: a..b, inserted }
    }

    /// The objects after `edit`, before the producer has seen it: those
    /// wholly before the replaced range stay, those wholly after move by
    /// the change in length, and the rest are gone.
    pub fn objects_after(&self, edit: &Edit) -> Vec<InlineObject> {
        let delta = edit.inserted.len() as isize - (edit.replaced.end - edit.replaced.start) as isize;
        self.objects
            .iter()
            .filter_map(|o| {
                if o.range.end <= edit.replaced.start {
                    Some(o.clone())
                } else if o.range.start >= edit.replaced.end {
                    let shift = |x: usize| (x as isize + delta) as usize;
                    Some(InlineObject { range: shift(o.range.start)..shift(o.range.end), ..o.clone() })
                } else {
                    None
                }
            })
            .collect()
    }
}

/// A UTF-16 offset of `text` as a character offset (GTK counts characters);
/// inside a surrogate pair it rounds down.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn utf16_to_chars(text: &str, units: usize) -> usize {
    let mut seen = 0;
    for (i, c) in text.chars().enumerate() {
        seen += c.len_utf16();
        if seen > units {
            return i;
        }
    }
    text.chars().count()
}

fn is_high_surrogate(u: u16) -> bool {
    (0xD800..0xDC00).contains(&u)
}

fn is_low_surrogate(u: u16) -> bool {
    (0xDC00..0xE000).contains(&u)
}

fn utf16_to_byte(s: &str, units: usize) -> usize {
    runtime_shared::primitives::text_area::utf16_to_byte(s, units)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    /// `{qty} * {heading.drift_width}` with both references as objects —
    /// the ask's illustration.
    fn formula() -> Doc {
        let src = "{qty} * {heading.drift_width}";
        Doc::new(src, vec![InlineObject::new(0..5, "Quantity"), InlineObject::new(8..29, "Heading › Drift width")])
    }

    #[test]
    fn each_object_is_one_display_character() {
        let d = formula();
        assert_eq!(d.display(), "\u{FFFC} * \u{FFFC}");
        let placed: Vec<_> = d.placed_objects().map(|(at, o)| (at, o.label.clone())).collect();
        assert_eq!(placed, [(0, "Quantity".to_owned()), (4, "Heading › Drift width".to_owned())]);
    }

    #[test]
    fn positions_cross_an_object_as_its_whole_range() {
        let d = formula();
        assert_eq!(d.display_to_source(0), 0);
        assert_eq!(d.display_to_source(1), 5, "after the first chip: the end of {{qty}}");
        assert_eq!(d.display_to_source(4), 8);
        assert_eq!(d.display_to_source(5), 29);
        assert_eq!(d.source_to_display(5, Bias::Before), 1);
        assert_eq!(d.source_to_display(10, Bias::Before), 4, "inside an object snaps to its start");
        assert_eq!(d.source_to_display(10, Bias::After), 5, "or its end");
        assert_eq!(d.source_range_to_display(2..10), 0..5, "a range widens to whole objects");
    }

    /// Backspace after the second chip deletes all of it: the widget
    /// removed its one character, the source loses the whole reference.
    #[test]
    fn backspace_after_a_chip_removes_the_whole_reference() {
        let d = formula();
        let e = d.apply_edit(&u("\u{FFFC} * "), 4);
        assert_eq!(e.source, "{qty} * ");
        assert_eq!(e.replaced, 8..29);
    }

    /// Regression for the diff's ambiguity: every chip is the same
    /// character, so deleting the FIRST of two adjacent chips looks, to a
    /// bare prefix/suffix diff, like deleting the second. The caret after
    /// the edit says which went.
    #[test]
    fn regression_deleting_the_first_of_two_adjacent_chips_deletes_the_first() {
        let d = Doc::new("a{x}{y}b", vec![InlineObject::new(1..4, "X"), InlineObject::new(4..7, "Y")]);
        assert_eq!(d.display(), "a\u{FFFC}\u{FFFC}b");
        let first = d.apply_edit(&u("a\u{FFFC}b"), 1);
        assert_eq!(first.source, "a{y}b", "the caret sits where the first chip was");
        let second = d.apply_edit(&u("a\u{FFFC}b"), 2);
        assert_eq!(second.source, "a{x}b");
    }

    #[test]
    fn typing_between_chips_lands_in_the_source_between_them() {
        let d = formula();
        let e = d.apply_edit(&u("\u{FFFC} + 1 * \u{FFFC}"), 5);
        assert_eq!(e.source, "{qty} + 1 * {heading.drift_width}");
    }

    #[test]
    fn replacing_a_selection_over_a_chip_replaces_its_whole_range() {
        let d = formula();
        // Select " * \u{FFFC}" (units 1..5) and type "x".
        let e = d.apply_edit(&u("\u{FFFC}x"), 2);
        assert_eq!(e.source, "{qty}x");
        assert_eq!(e.replaced, 5..29);
    }

    #[test]
    fn a_pasted_object_character_is_dropped() {
        let d = Doc::new("ab", vec![]);
        let e = d.apply_edit(&u("a\u{FFFC}b"), 2);
        assert_eq!(e.source, "ab", "only the producer makes objects");
    }

    #[test]
    fn edits_keep_surrogate_pairs_whole() {
        // 😀 and 😁 share their high surrogate.
        let d = Doc::new("😀", vec![]);
        let e = d.apply_edit(&u("😁"), 2);
        assert_eq!(e.source, "😁");
        assert_eq!(e.replaced, 0..4);
    }

    #[test]
    fn copy_yields_the_source_the_chips_stand_for() {
        let d = formula();
        assert_eq!(d.source_for_display(0..5), "{qty} * {heading.drift_width}");
        assert_eq!(d.source_for_display(1..4), " * ");
    }

    #[test]
    fn objects_from_a_lagging_producer_are_dropped_not_trusted() {
        let d = Doc::new("é{x}", vec![
            InlineObject::new(1..4, "split é"),   // starts inside é
            InlineObject::new(2..9, "past end"),
            InlineObject::new(2..5, "X"),
            InlineObject::new(3..5, "overlaps X"),
            InlineObject::new(5..5, "empty"),
        ]);
        let labels: Vec<_> = d.objects().iter().map(|o| o.label.as_str()).collect();
        assert_eq!(labels, ["X"]);
        assert_eq!(d.display(), "é\u{FFFC}");
    }

    #[test]
    fn objects_shift_with_an_edit_until_the_producer_catches_up() {
        let d = formula();
        let e = d.apply_edit(&u("\u{FFFC} + 1 * \u{FFFC}"), 5);
        let moved = d.objects_after(&e);
        assert_eq!(moved.iter().map(|o| o.range.clone()).collect::<Vec<_>>(), [0..5, 12..33]);
        let next = Doc::new(e.source.clone(), moved);
        assert_eq!(next.display(), "\u{FFFC} + 1 * \u{FFFC}", "the widget's text, unchanged");
    }

    #[test]
    fn display_round_trips_multi_byte_text_around_objects() {
        let d = Doc::new("é😀{a}ü", vec![InlineObject::new(6..9, "A")]);
        assert_eq!(d.display(), "é😀\u{FFFC}ü");
        for unit in [0, 1, 3, 4, 5] {
            let byte = d.display_to_source(unit);
            assert_eq!(d.source_to_display(byte, Bias::Before), unit, "unit {unit} → byte {byte}");
        }
    }
}
