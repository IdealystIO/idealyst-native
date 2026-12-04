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
//!
//! In Markdown mode ([`Doc::markdown`]) the display text also leaves out
//! the markup ([`crate::markdown`]): a delimiter shows as nothing, a block
//! prefix as its stand-in (a bullet, a quote bar, nothing for `# `), a
//! task's box as one checkbox chip. Positions map across those with rules
//! that keep the markup balanced: a caret at a mark's edge types outside
//! it, a caret at a line's start types after its prefix, and removing a
//! mark's whole text removes its delimiters too.

use std::ops::Range;

use runtime_shared::Color;

use crate::markdown::{self, Markup, Show, TextStyle};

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
    /// A delimiter shown as nothing, at display position `disp`. `open`:
    /// a caret here stays before it.
    Hidden { src: Range<usize>, disp: usize, open: bool },
    /// A block prefix shown as `disp` (maybe empty) display units.
    Prefix { src: Range<usize>, disp: Range<usize> },
    /// A task box, shown as one checkbox unit.
    Check { src: Range<usize>, disp: usize, checked: bool },
}

/// How a display position resolves where markup meets it.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum At {
    /// A caret: before an opening delimiter, after a closing one, after a
    /// block prefix.
    Caret,
    /// The start of a removed range: past every delimiter, before a block
    /// prefix (removing from a line's start takes its prefix).
    RemoveStart,
    /// The end of a removed range: before every delimiter, after a block
    /// prefix (removing a line break takes the next line's prefix).
    RemoveEnd,
}

/// A chip the widget draws: an app object, or a task's checkbox.
#[derive(Clone, Debug, PartialEq)]
pub struct ChipView {
    pub label: String,
    pub style: ChipStyle,
}

/// The checkbox chips' labels.
const UNCHECKED: &str = "\u{2610}";
const CHECKED: &str = "\u{2611}";
/// Space either side of a checkbox, in points: the box takes the space
/// after `[ ]` with it, so this is the gap before the task's text.
const CHECK_GAP: f32 = 3.0;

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
    /// Markdown mode's markup; `None` for plain text.
    markup: Option<Markup>,
    /// Display ranges and their style, in order, not overlapping.
    runs: Vec<(Range<usize>, TextStyle)>,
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
        Self::build(source.into(), objects, None)
    }

    /// The document in Markdown mode: `source` is Markdown, shown without
    /// its markup (see the module docs). Objects work as in [`Doc::new`];
    /// a delimiter or prefix that overlaps one shows as written.
    pub fn markdown(source: impl Into<String>, objects: Vec<InlineObject>) -> Self {
        let source = source.into();
        let markup = markdown::parse(&source);
        Self::build(source, objects, Some(markup))
    }

    /// Whether this is a Markdown-mode document.
    pub fn is_markdown(&self) -> bool {
        self.markup.is_some()
    }

    pub(crate) fn markup(&self) -> Option<&Markup> {
        self.markup.as_ref()
    }

    fn build(source: String, objects: Vec<InlineObject>, markup: Option<Markup>) -> Self {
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
        // Everything that is not shown as itself, in source order: the
        // objects, then the markup that does not overlap one.
        enum Piece<'a> {
            Object(usize),
            Markup(&'a markdown::Span),
        }
        let mut pieces: Vec<(Range<usize>, Piece)> =
            kept.iter().enumerate().map(|(i, o)| (o.range.clone(), Piece::Object(i))).collect();
        if let Some(m) = &markup {
            for s in &m.spans {
                let clear = kept.iter().all(|o| o.range.end <= s.src.start || o.range.start >= s.src.end.max(s.src.start + 1));
                if clear {
                    pieces.push((s.src.clone(), Piece::Markup(s)));
                }
            }
        }
        pieces.sort_by_key(|(r, _)| (r.start, r.end));
        let mut display = Vec::with_capacity(source.len());
        let mut segments = Vec::new();
        let mut prefix_styles: Vec<(Range<usize>, TextStyle)> = Vec::new();
        let mut at = 0;
        for (range, piece) in pieces {
            if range.start < at {
                continue;
            }
            if at < range.start {
                let start = display.len();
                display.extend(source[at..range.start].encode_utf16());
                segments.push(Segment::Text { src: at..range.start, disp: start..display.len() });
            }
            match piece {
                Piece::Object(index) => {
                    segments.push(Segment::Object { index, disp: display.len() });
                    display.push(OBJECT_UNIT);
                }
                Piece::Markup(span) => match &span.show {
                    Show::Open | Show::Close => {
                        segments.push(Segment::Hidden { src: range.clone(), disp: display.len(), open: span.show == Show::Open })
                    }
                    Show::Prefix(text, style) => {
                        let start = display.len();
                        display.extend(text.encode_utf16());
                        segments.push(Segment::Prefix { src: range.clone(), disp: start..display.len() });
                        if !style.is_plain() && start < display.len() {
                            prefix_styles.push((start..display.len(), *style));
                        }
                    }
                    Show::Check(checked) => {
                        segments.push(Segment::Check { src: range.clone(), disp: display.len(), checked: *checked });
                        display.push(OBJECT_UNIT);
                    }
                },
            }
            at = range.end;
        }
        if at < source.len() {
            let start = display.len();
            display.extend(source[at..].encode_utf16());
            segments.push(Segment::Text { src: at..source.len(), disp: start..display.len() });
        }
        let mut doc = Self { source, objects: kept, display, segments, markup, runs: Vec::new() };
        doc.runs = doc.flatten_runs(prefix_styles);
        doc
    }

    /// The markup's style runs as display ranges, flattened: each stretch
    /// of display text with every style that covers it, plain text left
    /// out. A prefix's own style (a muted bullet) is added as it is.
    fn flatten_runs(&self, prefix_styles: Vec<(Range<usize>, TextStyle)>) -> Vec<(Range<usize>, TextStyle)> {
        let Some(m) = &self.markup else { return Vec::new() };
        let mut ranged: Vec<(Range<usize>, TextStyle)> = m
            .runs
            .iter()
            .map(|(r, st)| (self.text_units(r.clone()), *st))
            .filter(|(r, _)| !r.is_empty())
            .collect();
        ranged.extend(prefix_styles);
        let mut cuts: Vec<usize> = ranged.iter().flat_map(|(r, _)| [r.start, r.end]).collect();
        cuts.sort_unstable();
        cuts.dedup();
        let mut out: Vec<(Range<usize>, TextStyle)> = Vec::new();
        for w in cuts.windows(2) {
            let piece = w[0]..w[1];
            let style = ranged
                .iter()
                .filter(|(r, _)| r.start <= piece.start && piece.end <= r.end)
                .fold(TextStyle::default(), |acc, (_, st)| acc.merge(*st));
            if style.is_plain() {
                continue;
            }
            match out.last_mut() {
                Some((r, st)) if r.end == piece.start && *st == style => r.end = piece.end,
                _ => out.push((piece, style)),
            }
        }
        out
    }

    /// The display units a source range's TEXT covers: a range starting
    /// or ending in markup is trimmed to the text beside it.
    fn text_units(&self, r: Range<usize>) -> Range<usize> {
        let a = self.source_to_display(r.start, Bias::After);
        let b = self.source_to_display(r.end, Bias::Before);
        a..b.max(a)
    }

    /// The style of display unit `unit` (plain outside any run).
    pub fn style_at(&self, unit: usize) -> TextStyle {
        self.runs.iter().find(|(r, _)| r.start <= unit && unit < r.end).map_or_else(TextStyle::default, |(_, st)| *st)
    }

    /// The styled stretches of the display text (Markdown mode), in order.
    pub fn runs(&self) -> &[(Range<usize>, TextStyle)] {
        &self.runs
    }

    /// Every chip the widget draws, with the display unit its U+FFFC sits
    /// at: the app's objects and, in Markdown mode, the task checkboxes.
    pub fn chips(&self) -> impl Iterator<Item = (usize, ChipView)> + '_ {
        self.segments.iter().filter_map(move |s| match s {
            Segment::Object { index, disp } => {
                let o = &self.objects[*index];
                Some((*disp, ChipView { label: o.label.clone(), style: o.style.clone() }))
            }
            Segment::Check { disp, checked, .. } => Some((
                *disp,
                ChipView {
                    label: if *checked { CHECKED } else { UNCHECKED }.to_owned(),
                    style: ChipStyle { padding_x: CHECK_GAP, radius: 0.0, ..ChipStyle::default() },
                },
            )),
            _ => None,
        })
    }

    /// The display ranges of the shown block prefixes (a bullet, a quote
    /// bar): text the widget draws but the caret does not enter.
    pub fn prefix_units(&self) -> Vec<Range<usize>> {
        self.segments
            .iter()
            .filter_map(|s| match s {
                Segment::Prefix { disp, .. } if !disp.is_empty() => Some(disp.clone()),
                _ => None,
            })
            .collect()
    }

    /// The task box drawn at display unit `unit`: its source range.
    pub fn check_at_unit(&self, unit: usize) -> Option<Range<usize>> {
        self.segments.iter().find_map(|s| match s {
            Segment::Check { src, disp, .. } if *disp == unit => Some(src.clone()),
            _ => None,
        })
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
            _ => None,
        })
    }

    /// The object drawn at display unit `unit`, if there is one there.
    pub fn object_at_unit(&self, unit: usize) -> Option<&InlineObject> {
        self.placed_objects().find(|(d, _)| *d == unit).map(|(_, o)| o)
    }

    /// A display position (a boundary between units) as a source byte
    /// offset: where a caret there types. Clamped to the end.
    pub fn display_to_source(&self, unit: usize) -> usize {
        self.resolve(unit, At::Caret)
    }

    fn resolve(&self, unit: usize, how: At) -> usize {
        for (i, seg) in self.segments.iter().enumerate() {
            match seg {
                Segment::Text { src, disp } => {
                    if unit < disp.end {
                        let within = unit.saturating_sub(disp.start);
                        return src.start + utf16_to_byte(&self.source[src.clone()], within);
                    }
                    if unit == disp.end {
                        return self.cluster(i + 1, src.end, how);
                    }
                }
                Segment::Object { index, disp } => {
                    if unit <= *disp {
                        return self.objects[*index].range.start;
                    }
                    if unit == disp + 1 {
                        return self.cluster(i + 1, self.objects[*index].range.end, how);
                    }
                }
                Segment::Hidden { src, disp, .. } => {
                    if unit <= *disp {
                        return self.cluster(i, src.start, how);
                    }
                }
                Segment::Prefix { src, disp } => {
                    if unit < disp.end || (disp.is_empty() && unit <= disp.start) {
                        if unit > disp.start && how == At::RemoveStart {
                            // Removing from inside a bullet takes all of it.
                            return src.start;
                        }
                        return self.cluster(i, src.start, how);
                    }
                    if unit == disp.end {
                        return self.cluster(i + 1, src.end, how);
                    }
                }
                Segment::Check { src, disp, .. } => {
                    if unit <= *disp {
                        return self.cluster(i, src.start, how);
                    }
                    if unit == disp + 1 {
                        return self.cluster(i + 1, src.end, how);
                    }
                }
            }
        }
        self.source.len()
    }

    /// Where `pos` (a source offset at a display boundary) goes, given the
    /// markup that starts at that boundary from segment `i` on.
    fn cluster(&self, mut i: usize, mut pos: usize, how: At) -> usize {
        while let Some(seg) = self.segments.get(i) {
            match (seg, how) {
                (Segment::Hidden { src, open: true, .. }, At::Caret) => {
                    let _ = src;
                    return pos;
                }
                (Segment::Hidden { src, .. }, At::Caret | At::RemoveStart) => pos = src.end,
                (Segment::Hidden { .. }, At::RemoveEnd) => return pos,
                (Segment::Prefix { src, disp }, At::Caret | At::RemoveEnd) => {
                    pos = src.end;
                    if !disp.is_empty() && how == At::Caret {
                        return pos;
                    }
                }
                (Segment::Prefix { .. }, At::RemoveStart) => return pos,
                (Segment::Check { src, .. }, At::Caret | At::RemoveEnd) => return src.end,
                (Segment::Check { .. }, At::RemoveStart) => return pos,
                _ => return pos,
            }
            i += 1;
        }
        pos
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
                Segment::Hidden { src, disp, .. } => {
                    if byte <= src.end {
                        return *disp;
                    }
                }
                Segment::Prefix { src, disp } => {
                    if byte <= src.start {
                        return disp.start;
                    }
                    if byte <= src.end {
                        return disp.end;
                    }
                }
                Segment::Check { src, disp, .. } => {
                    if byte <= src.start {
                        return *disp;
                    }
                    if byte <= src.end {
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
        let (a, b) = if removed.is_empty() {
            let at = self.display_to_source(removed.start);
            (at, at)
        } else {
            let a = self.resolve(removed.start, At::RemoveStart);
            let b = self.resolve(removed.end, At::RemoveEnd).max(a);
            if inserted.is_empty() {
                self.widen_to_emptied_marks(a, b)
            } else {
                (a, b)
            }
        };
        let mut source = String::with_capacity(self.source.len() + inserted.len());
        source.push_str(&self.source[..a]);
        source.push_str(&inserted);
        source.push_str(&self.source[b..]);
        Edit { source, replaced: a..b, inserted }
    }

    /// [`Doc::apply_edit`] for a pure insertion at source offset `at`, where
    /// the engine knows better than the display where the caret is (inside
    /// an empty mark a command just made).
    pub(crate) fn insert_at(&self, at: usize, text: &str) -> Edit {
        let text: String = text.chars().filter(|c| *c != OBJECT_CHAR).collect();
        let mut source = self.source.clone();
        source.insert_str(at, &text);
        Edit { source, replaced: at..at, inserted: text }
    }

    /// A removal of `a..b` that leaves a mark with no text takes its
    /// delimiters too, so deleting a bold word leaves no `****` behind.
    fn widen_to_emptied_marks(&self, mut a: usize, mut b: usize) -> (usize, usize) {
        let Some(m) = &self.markup else { return (a, b) };
        loop {
            let hit = m.marks.iter().find(|ms| {
                a <= ms.content.start && ms.content.end <= b && ms.full.start <= a && b <= ms.full.end && (a, b) != (ms.full.start, ms.full.end)
            });
            match hit {
                Some(ms) => {
                    a = ms.full.start;
                    b = ms.full.end;
                }
                None => return (a, b),
            }
        }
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
    use crate::markdown::TextStyle;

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

    // ── Markdown mode ──────────────────────────────────────────────

    fn md(src: &str) -> Doc {
        Doc::markdown(src, vec![])
    }

    /// Edit `src` as a widget would: its display with `from..to` replaced
    /// by `text`, the caret after it. The new source.
    fn edit(src: &str, from: usize, to: usize, text: &str) -> String {
        let d = md(src);
        let mut units = d.display_units().to_vec();
        let ins: Vec<u16> = text.encode_utf16().collect();
        units.splice(from..to, ins.iter().copied());
        d.apply_edit(&units, from + ins.len()).source
    }

    #[test]
    fn markdown_shows_its_text_without_its_markup() {
        assert_eq!(md("say **hi** _to_ `x`").display(), "say hi to x");
        assert_eq!(md("# Title\n- a\n1. b\n> q").display(), "Title\n\u{2022} a\n1. b\n\u{258D} q");
        assert_eq!(md("- [ ] buy").display(), "\u{FFFC}buy", "the box is one chip");
        assert_eq!(md("[docs](https://e.com)").display(), "docs");
    }

    #[test]
    fn typing_at_a_marks_edges_lands_outside_it() {
        assert_eq!(edit("**hi**", 0, 0, "x"), "x**hi**");
        assert_eq!(edit("**hi**", 2, 2, "x"), "**hi**x");
        assert_eq!(edit("**hi**", 1, 1, "x"), "**hxi**", "inside, it is bold");
    }

    #[test]
    fn typing_at_a_lines_start_lands_after_its_prefix() {
        // `• a\n• b`: unit 4 is the second line's start, before its bullet.
        assert_eq!(edit("- a\n- b", 4, 4, "x"), "- a\n- xb");
        assert_eq!(edit("# T", 0, 0, "x"), "# xT");
        assert_eq!(edit("- [ ] t", 0, 0, "x"), "- [ ] xt", "before the box is the task's text");
    }

    #[test]
    fn removing_a_marks_whole_text_removes_its_delimiters() {
        assert_eq!(edit("a **bc** d", 2, 4, ""), "a  d");
        assert_eq!(edit("a **bc** d", 3, 4, ""), "a **b** d", "part of it: the mark stays");
        assert_eq!(edit("**a** _b_", 0, 1, ""), " _b_");
    }

    #[test]
    fn retyping_over_a_marked_word_keeps_the_mark() {
        assert_eq!(edit("**bc**", 0, 2, "x"), "**x**");
    }

    #[test]
    fn backspace_into_a_bullet_removes_the_bullet() {
        // Display `• ab`; Backspace at unit 2 removes unit 1 (the space).
        assert_eq!(edit("- ab", 1, 2, ""), "ab");
    }

    #[test]
    fn removing_a_line_break_joins_the_next_lines_text() {
        // `a\n• b`: removing the break (units 1..2) takes the `- ` too.
        assert_eq!(edit("a\n- b", 1, 2, ""), "ab");
        assert_eq!(edit("a\n# b", 1, 2, ""), "ab");
    }

    #[test]
    fn markdown_runs_style_the_shown_text() {
        let d = md("# Big **bold**\nplain `c`");
        let runs: Vec<_> = d.runs().iter().map(|(r, st)| (d.display()[r.clone()].to_owned(), *st)).collect();
        let heading = TextStyle { heading: 1, ..Default::default() };
        assert_eq!(runs[0], ("Big ".to_owned(), heading));
        assert_eq!(runs[1], ("bold".to_owned(), TextStyle { bold: true, ..heading }));
        assert_eq!(runs[2], ("c".to_owned(), TextStyle { code: true, ..Default::default() }));
    }

    #[test]
    fn a_task_box_is_a_chip_a_press_finds() {
        let d = md("- [x] done");
        let chips: Vec<_> = d.chips().map(|(at, c)| (at, c.label)).collect();
        assert_eq!(chips, [(0, "\u{2611}".to_owned())]);
        assert_eq!(d.check_at_unit(0), Some(2..6));
        assert!(d.placed_objects().next().is_none(), "not an app object");
    }

    #[test]
    fn markdown_round_trips_positions_through_its_text() {
        // Every unit of a bullet means the same caret (the item's text
        // start), so the check is that a caret survives the trip.
        let d = md("- **a** b\n> c");
        for unit in 0..=d.display_units().len() {
            let byte = d.display_to_source(unit);
            let back = d.display_to_source(d.source_to_display(byte, Bias::Before));
            assert_eq!(back, byte, "unit {unit} -> byte {byte}");
        }
    }

    #[test]
    fn objects_still_work_inside_markdown() {
        let d = Doc::markdown("**{x}** y", vec![InlineObject::new(2..5, "X")]);
        assert_eq!(d.display(), "\u{FFFC} y");
        assert_eq!(d.runs()[0].0, 0..1, "the chip is bold");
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
