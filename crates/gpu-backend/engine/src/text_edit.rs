//! Text editing in the engine's text fields: the caret and selection, the
//! editing keys and shortcuts, the clipboard, and undo.
//!
//! A text input or text area keeps an [`EditState`] beside its value. A
//! key press becomes a [`Command`] ([`command_for_key`]), which
//! [`EditState::apply`] runs against the value. The shortcuts follow
//! what a browser's `<input>` and `<textarea>` do on the platform the
//! engine reports: Command is the shortcut modifier on Apple platforms,
//! Control elsewhere, and word and line movement follow each platform's
//! own keys (Option+arrows and Command+arrows on a Mac, Control+arrows
//! and Home/End elsewhere).
//!
//! Indices are byte offsets into the value, always on a character
//! boundary. The caret moves by grapheme cluster, so an emoji with a
//! modifier or a letter with a combining accent is one step.
//!
//! Line movement (Command+arrows, Home/End, up and down) asks the field's
//! laid-out lines ([`Lines`]): a text area's buffer for its visual lines,
//! or the whole value for a single-line input.

use std::cell::Cell;
use std::ops::Range;

use render_api::Clipboard;
use unicode_segmentation::UnicodeSegmentation;

/// The most undo steps a field keeps; older ones are dropped.
const UNDO_LIMIT: usize = 200;

/// A field's caret, selection and undo history.
#[derive(Debug, Default)]
pub struct EditState {
    /// Where the selection started: the end that stays put when it is
    /// extended. Equal to [`caret`](Self::caret) when nothing is selected.
    pub anchor: usize,
    /// The moving end of the selection, where the caret draws.
    pub caret: usize,
    /// The x a run of up and down moves keeps returning to, so moving
    /// through a short line doesn't pull the caret left for good.
    preferred_x: Option<f32>,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    /// The kind of edit the last undo step is still collecting: typing
    /// one character after another is one step, as in a browser.
    run: Option<Run>,
    /// How far a single-line input's text is scrolled left to keep the
    /// caret in view. The renderer keeps it up to date.
    pub(crate) scroll_x: Cell<f32>,
    /// How far a text area's lines are scrolled up inside its box, once
    /// they are taller than it: moved by the wheel and a drag (the host's
    /// scroll chain) and by the renderer to keep a moved caret in view.
    pub(crate) scroll_y: Cell<f32>,
    /// The caret and the value's length when the renderer last drew the
    /// field. A text area brings its caret into view only when one of
    /// them changes, so a wheel that scrolls away from a still caret
    /// stays where it scrolled.
    pub(crate) caret_drawn: Cell<Option<(usize, usize)>>,
    /// Where the renderer last drew the field's text (its buffer's
    /// top-left), so a press can find the character under it.
    pub(crate) drawn_origin: Cell<Option<(f32, f32)>>,
    /// An input method's open composition (marked text: a Japanese or
    /// Chinese conversion, a dead key's accent) as a byte range of the
    /// value. It is part of the value, as a browser's input holds its
    /// composition, and draws underlined. `None` when none is open.
    pub(crate) composition: Option<Range<usize>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Snapshot {
    value: String,
    anchor: usize,
    caret: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Run {
    Typing,
    Deleting,
    /// An input method's composition: its undo step was taken when it
    /// opened, and its commit belongs to the same step.
    Composing,
}

/// Which way a move or a delete goes, in the text's logical order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dir {
    Back,
    Forward,
}

/// How far a move or a delete reaches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    /// One grapheme cluster.
    Char,
    /// To the start of the word (back) or past the next word (forward).
    Word,
    /// To the start or end of the caret's line.
    LineEdge,
    /// To the start or end of the whole text.
    Doc,
    /// To the line above (back) or below (forward), at the same x.
    Line,
}

/// One editing action on a field.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    /// Move the caret; `extend` keeps the anchor, growing the selection.
    Move { dir: Dir, unit: Unit, extend: bool },
    /// Delete the selection, or else from the caret by `unit`.
    Delete { dir: Dir, unit: Unit },
    /// Typed text, replacing the selection.
    Insert(String),
    SelectAll,
    Copy,
    Cut,
    Paste,
    Undo,
    Redo,
}

/// What a field is, for the commands that depend on it.
#[derive(Clone, Copy, Debug)]
pub struct Field {
    /// A text area: Enter types a line break and up and down move
    /// between lines. A single-line input strips line breaks from
    /// pasted text, as a browser's `<input>` does.
    pub multiline: bool,
    /// A password field: nothing can be copied or cut out of it, and
    /// word movement crosses the whole value, so its words aren't given
    /// away.
    pub secure: bool,
    /// Apple key conventions: Option moves by word and stops at a word's
    /// end going forward; elsewhere Control moves by word and stops at
    /// the next word's start.
    pub mac: bool,
}

/// A field's laid-out lines, for the commands that move by line.
pub trait Lines {
    /// The line holding a caret at `index`, as a byte range of the value.
    fn line_range(&self, index: usize) -> Range<usize>;
    /// The caret's x at `index` on its line.
    fn caret_x(&self, index: usize) -> f32;
    /// The index nearest `x` on the line above (`down == false`) or below
    /// the one holding `index`; `None` from the first or last line.
    fn vertical(&self, index: usize, x: f32, down: bool) -> Option<usize>;
}

/// A single line: the whole value. What a text input moves within, and
/// what a field with no laid-out text falls back to.
pub struct OneLine(pub usize);

impl Lines for OneLine {
    fn line_range(&self, _index: usize) -> Range<usize> {
        0..self.0
    }
    fn caret_x(&self, _index: usize) -> f32 {
        0.0
    }
    fn vertical(&self, _index: usize, _x: f32, _down: bool) -> Option<usize> {
        None
    }
}

/// A laid-out text buffer's visual lines. The buffer must show the value
/// itself (not a placeholder or a mask), so its indices are the value's.
pub struct BufferLines<'a>(pub &'a render_text::Buffer);

impl Lines for BufferLines<'_> {
    fn line_range(&self, index: usize) -> Range<usize> {
        self.0.line_range(self.0.line_at(index))
    }
    fn caret_x(&self, index: usize) -> f32 {
        self.0.caret_at(index).x
    }
    fn vertical(&self, index: usize, x: f32, down: bool) -> Option<usize> {
        let line = self.0.line_at(index);
        let target = if down { line + 1 } else { line.checked_sub(1)? };
        (target < self.0.line_count()).then(|| self.0.hit_line(target, x))
    }
}

/// What [`EditState::apply`] did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    /// The field's new value, when the command changed it.
    pub value: Option<String>,
    /// The caret or the selection moved (a redraw is due).
    pub moved: bool,
    /// The command was the field's, even if it changed nothing (Backspace
    /// at the start, Copy with nothing selected): the key is used up.
    pub handled: bool,
}

/// A process-local clipboard: what copy and paste use when the window
/// shell installs no system clipboard.
#[derive(Default)]
pub struct LocalClipboard(std::cell::RefCell<Option<String>>);

impl Clipboard for LocalClipboard {
    fn read_text(&self) -> Option<String> {
        self.0.borrow().clone()
    }
    fn write_text(&self, text: &str) {
        *self.0.borrow_mut() = Some(text.to_string());
    }
}

impl EditState {
    /// A field holding `value`, with the caret at its end: where typing
    /// into a field that was never clicked continues.
    pub fn at_end(value: &str) -> Self {
        EditState { anchor: value.len(), caret: value.len(), ..Default::default() }
    }

    /// The selection as an ordered byte range (empty for a bare caret).
    pub fn selection(&self) -> Range<usize> {
        self.anchor.min(self.caret)..self.anchor.max(self.caret)
    }

    pub fn has_selection(&self) -> bool {
        self.anchor != self.caret
    }

    /// The app replaced the value (not an edit of the field's own): the
    /// caret goes to the end and the undo history is dropped, as a
    /// browser does when script sets an input's `value`.
    pub fn value_replaced(&mut self, value: &str) {
        *self = EditState {
            scroll_x: Cell::new(self.scroll_x.get()),
            scroll_y: Cell::new(self.scroll_y.get()),
            caret_drawn: Cell::new(self.caret_drawn.get()),
            drawn_origin: Cell::new(self.drawn_origin.get()),
            ..EditState::at_end(value)
        };
    }

    /// Keep the caret and anchor on `value`'s character boundaries.
    pub fn clamp_to(&mut self, value: &str) {
        self.anchor = floor_boundary(value, self.anchor);
        self.caret = floor_boundary(value, self.caret);
    }

    /// Select `range` with the caret at its end.
    pub fn select(&mut self, range: Range<usize>) {
        self.composition = None;
        self.anchor = range.start;
        self.caret = range.end;
        self.preferred_x = None;
        self.run = None;
    }

    /// Place the caret at `index`, or with `extend` move only the
    /// selection's moving end there (a Shift+click).
    pub fn place(&mut self, index: usize, extend: bool) {
        self.composition = None;
        self.caret = index;
        if !extend {
            self.anchor = index;
        }
        self.preferred_x = None;
        self.run = None;
    }

    /// Run `cmd` on `value`. The caller stores and reports
    /// [`Outcome::value`]; the selection is already updated for it.
    pub fn apply(
        &mut self,
        value: &str,
        cmd: Command,
        field: Field,
        lines: &dyn Lines,
        clipboard: &dyn Clipboard,
    ) -> Outcome {
        self.clamp_to(value);
        // A command ends an open composition: its marked text stays as
        // typed text, as a browser's does when a click or a key ends it.
        self.end_composition();
        let before = (self.anchor, self.caret);
        let mut out = Outcome { handled: true, ..Default::default() };
        match cmd {
            Command::Move { dir, unit, extend } => {
                self.run = None;
                if unit != Unit::Line {
                    self.preferred_x = None;
                }
                self.move_caret(value, dir, unit, extend, field, lines);
            }
            Command::Delete { dir, unit } => {
                let range = if self.has_selection() {
                    self.selection()
                } else {
                    let to = self.target(value, self.caret, dir, unit, field, lines);
                    self.caret.min(to)..self.caret.max(to)
                };
                if !range.is_empty() {
                    let run = (unit == Unit::Char && !self.has_selection()).then_some(Run::Deleting);
                    out.value = Some(self.replace(value, range, "", run));
                }
            }
            Command::Insert(text) => {
                let text = if field.multiline { text } else { strip_line_breaks(&text) };
                if !text.is_empty() || self.has_selection() {
                    let range = self.selection();
                    out.value = Some(self.replace(value, range, &text, Some(Run::Typing)));
                }
            }
            Command::SelectAll => {
                self.select(0..value.len());
            }
            Command::Copy => {
                if self.has_selection() && !field.secure {
                    clipboard.write_text(&value[self.selection()]);
                }
            }
            Command::Cut => {
                if self.has_selection() && !field.secure {
                    let range = self.selection();
                    clipboard.write_text(&value[range.clone()]);
                    out.value = Some(self.replace(value, range, "", None));
                }
            }
            Command::Paste => {
                let text = clipboard.read_text().unwrap_or_default();
                let text = if field.multiline { text } else { strip_line_breaks(&text) };
                if !text.is_empty() {
                    let range = self.selection();
                    out.value = Some(self.replace(value, range, &text, None));
                }
            }
            Command::Undo => {
                if let Some(step) = self.undo.pop() {
                    self.redo.push(self.snapshot(value));
                    out.value = Some(self.restore(step));
                }
            }
            Command::Redo => {
                if let Some(step) = self.redo.pop() {
                    self.undo.push(self.snapshot(value));
                    out.value = Some(self.restore(step));
                }
            }
        }
        out.moved = (self.anchor, self.caret) != before;
        out
    }

    /// Whether an input method's composition is open.
    pub fn composing(&self) -> bool {
        self.composition.is_some()
    }

    /// The open composition's range, if it still fits `value`.
    pub fn composition_range(&self, value: &str) -> Option<Range<usize>> {
        self.composition
            .clone()
            .filter(|r| r.end <= value.len() && value.is_char_boundary(r.start) && value.is_char_boundary(r.end))
    }

    /// Close an open composition, leaving its text in the value.
    pub fn end_composition(&mut self) {
        if self.composition.take().is_some() {
            self.run = None;
        }
    }

    /// An input method's marked text is now `text`, with its own
    /// selection `cursor` (byte offsets into `text`; `None` puts the caret
    /// after it). It replaces the open composition, or else the selection,
    /// and opens one if none was. An empty `text` removes the composition
    /// and closes it. The whole composition, with its commit, is one undo
    /// step. Returns the new value, `None` when it is unchanged.
    pub fn compose(&mut self, value: &str, text: &str, cursor: Option<Range<usize>>) -> Option<String> {
        self.clamp_to(value);
        let range = match self.composition_range(value) {
            Some(range) => range,
            None if text.is_empty() => {
                self.composition = None;
                return None;
            }
            None => self.selection(),
        };
        let next = self.splice_composed(value, range.clone(), text);
        self.composition = None;
        if text.is_empty() {
            self.anchor = range.start;
            self.caret = range.start;
        } else {
            let cursor = cursor.unwrap_or(text.len()..text.len());
            self.composition = Some(range.start..range.start + text.len());
            self.anchor = range.start + floor_boundary(text, cursor.start);
            self.caret = range.start + floor_boundary(text, cursor.end);
        }
        (next != value).then_some(next)
    }

    /// The input method committed `text`: it replaces the open composition
    /// (or else the selection), the composition closes, and the caret
    /// goes after it. Returns the new value, `None` when it is unchanged.
    pub fn commit(&mut self, value: &str, text: &str) -> Option<String> {
        self.clamp_to(value);
        let range = self.composition_range(value).unwrap_or_else(|| self.selection());
        self.composition = None;
        if text.is_empty() && range.is_empty() {
            self.run = None;
            return None;
        }
        let next = self.splice_composed(value, range.clone(), text);
        self.anchor = range.start + text.len();
        self.caret = self.anchor;
        self.run = None;
        (next != value).then_some(next)
    }

    /// `value` with `range` replaced by `text`, as part of a composition:
    /// the undo step is taken only when the composition opens.
    fn splice_composed(&mut self, value: &str, range: Range<usize>, text: &str) -> String {
        if self.run != Some(Run::Composing) {
            self.undo.push(self.snapshot(value));
            if self.undo.len() > UNDO_LIMIT {
                self.undo.remove(0);
            }
        }
        self.redo.clear();
        self.run = Some(Run::Composing);
        self.preferred_x = None;
        let mut next = String::with_capacity(value.len() + text.len());
        next.push_str(&value[..range.start]);
        next.push_str(text);
        next.push_str(&value[range.end..]);
        next
    }

    fn snapshot(&self, value: &str) -> Snapshot {
        Snapshot { value: value.to_string(), anchor: self.anchor, caret: self.caret }
    }

    fn restore(&mut self, step: Snapshot) -> String {
        self.anchor = step.anchor;
        self.caret = step.caret;
        self.preferred_x = None;
        self.run = None;
        step.value
    }

    /// Replace `range` of `value` with `text`, leaving the caret after
    /// it, and record the undo step: a new one unless this edit continues
    /// a run of the same kind (`run`) with the caret where the last left it.
    fn replace(&mut self, value: &str, range: Range<usize>, text: &str, run: Option<Run>) -> String {
        if run.is_none() || run != self.run {
            self.undo.push(self.snapshot(value));
            if self.undo.len() > UNDO_LIMIT {
                self.undo.remove(0);
            }
        }
        self.redo.clear();
        self.run = run;
        let mut next = String::with_capacity(value.len() + text.len());
        next.push_str(&value[..range.start]);
        next.push_str(text);
        next.push_str(&value[range.end..]);
        let caret = range.start + text.len();
        self.anchor = caret;
        self.caret = caret;
        self.preferred_x = None;
        next
    }

    fn move_caret(&mut self, value: &str, dir: Dir, unit: Unit, extend: bool, field: Field, lines: &dyn Lines) {
        // A move without Shift starts from the selection's edge on the
        // side it goes to; by a character it only collapses there.
        let from = if !extend && self.has_selection() {
            let edge = match dir {
                Dir::Back => self.selection().start,
                Dir::Forward => self.selection().end,
            };
            if unit == Unit::Char {
                self.anchor = edge;
                self.caret = edge;
                return;
            }
            edge
        } else {
            self.caret
        };
        let to = if unit == Unit::Line {
            let x = *self.preferred_x.get_or_insert_with(|| lines.caret_x(from));
            match lines.vertical(from, x, dir == Dir::Forward) {
                Some(i) => i,
                // Past the first or last line: to the text's start or end,
                // as a browser's text field moves.
                None => self.target(value, from, dir, Unit::Doc, field, lines),
            }
        } else {
            self.target(value, from, dir, unit, field, lines)
        };
        self.caret = to;
        if !extend {
            self.anchor = to;
        }
    }

    /// Where `unit` in `dir` reaches from `from`.
    fn target(&self, value: &str, from: usize, dir: Dir, unit: Unit, field: Field, lines: &dyn Lines) -> usize {
        match (unit, dir) {
            (Unit::Char, Dir::Back) => prev_grapheme(value, from),
            (Unit::Char, Dir::Forward) => next_grapheme(value, from),
            // A password's words would show where its spaces are.
            (Unit::Word, Dir::Back) if field.secure => 0,
            (Unit::Word, Dir::Forward) if field.secure => value.len(),
            (Unit::Word, Dir::Back) => word_start_before(value, from),
            (Unit::Word, Dir::Forward) if field.mac => word_end_after(value, from),
            (Unit::Word, Dir::Forward) => next_word_start(value, from),
            (Unit::LineEdge, Dir::Back) => lines.line_range(from).start,
            (Unit::LineEdge, Dir::Forward) => lines.line_range(from).end,
            (Unit::Doc, Dir::Back) => 0,
            (Unit::Doc, Dir::Forward) => value.len(),
            (Unit::Line, _) => from,
        }
    }
}

/// The command a key press makes in a focused field, if any. `key` is the
/// web `KeyboardEvent.key` name (a letter for a Command/Control chord,
/// from its physical key), `text` what the press types.
pub fn command_for_key(
    key: &render_api::Key,
    key_name: &str,
    text: Option<&str>,
    m: render_api::KeyModifiers,
    field: Field,
) -> Option<Command> {
    use render_api::Key as K;
    let extend = m.shift;
    let mv = |dir, unit| Some(Command::Move { dir, unit, extend });
    let del = |dir, unit| Some(Command::Delete { dir, unit });
    // The platform's shortcut modifier, and the one that moves by word.
    let (shortcut, word) = if field.mac { (m.meta, m.alt) } else { (m.ctrl, m.ctrl) };
    if shortcut && !m.alt {
        let letter = key_name.to_ascii_lowercase();
        match letter.as_str() {
            "a" => return Some(Command::SelectAll),
            "c" => return Some(Command::Copy),
            "x" => return Some(Command::Cut),
            "v" => return Some(Command::Paste),
            "z" if m.shift => return Some(Command::Redo),
            "z" => return Some(Command::Undo),
            "y" if !field.mac => return Some(Command::Redo),
            _ => {}
        }
    }
    match key {
        K::ArrowLeft | K::ArrowRight => {
            let dir = if *key == K::ArrowLeft { Dir::Back } else { Dir::Forward };
            if field.mac && m.meta {
                mv(dir, Unit::LineEdge)
            } else if word {
                mv(dir, Unit::Word)
            } else {
                mv(dir, Unit::Char)
            }
        }
        K::ArrowUp | K::ArrowDown => {
            let dir = if *key == K::ArrowUp { Dir::Back } else { Dir::Forward };
            if field.mac && m.meta {
                mv(dir, Unit::Doc)
            } else if field.multiline {
                mv(dir, Unit::Line)
            } else if field.mac {
                // A Mac's single-line field takes up and down to its ends.
                mv(dir, Unit::Doc)
            } else {
                None
            }
        }
        K::Home | K::End => {
            let dir = if *key == K::Home { Dir::Back } else { Dir::Forward };
            // A Mac's Home and End go to the text's ends; elsewhere they
            // go to the line's, and Control takes them to the text's.
            if field.mac || m.ctrl {
                mv(dir, Unit::Doc)
            } else {
                mv(dir, Unit::LineEdge)
            }
        }
        K::Backspace | K::Delete => {
            let dir = if *key == K::Backspace { Dir::Back } else { Dir::Forward };
            if *key == K::Delete && m.shift && !field.mac {
                return Some(Command::Cut);
            }
            if field.mac && m.meta {
                del(dir, Unit::LineEdge)
            } else if word {
                del(dir, Unit::Word)
            } else {
                del(dir, Unit::Char)
            }
        }
        K::Insert if !field.mac && m.ctrl => Some(Command::Copy),
        K::Insert if !field.mac && m.shift => Some(Command::Paste),
        K::Enter if field.multiline && !(m.ctrl || m.meta) => Some(Command::Insert("\n".into())),
        K::Character => {
            // A shortcut chord types nothing. Control+Alt is AltGr on
            // Windows, which types the layout's third-level characters.
            if m.meta || (m.ctrl && !m.alt) {
                return None;
            }
            let typed: String = text?.chars().filter(|c| !c.is_control()).collect();
            (!typed.is_empty()).then_some(Command::Insert(typed))
        }
        _ => None,
    }
}

/// The word at `index` for a double-click: the word segment holding it
/// (or, at a word's end, the word just before), else the run of spaces
/// or the punctuation mark there.
pub fn word_at(value: &str, index: usize) -> Range<usize> {
    let mut prev: Option<Range<usize>> = None;
    for (start, seg) in value.split_word_bound_indices() {
        let range = start..start + seg.len();
        if range.contains(&index) {
            // At a word's end, against non-word text: the word before.
            if !is_word(seg) {
                if let Some(p) = prev.filter(|p| p.end == index && is_word(&value[p.clone()])) {
                    return p;
                }
            }
            return range;
        }
        prev = Some(range);
    }
    // At the very end: the last segment.
    prev.unwrap_or(index..index)
}

/// The hard line (between line breaks) holding `index`: what a
/// triple-click selects, as a browser selects a paragraph.
pub fn paragraph_at(value: &str, index: usize) -> Range<usize> {
    let start = value[..index].rfind('\n').map_or(0, |i| i + 1);
    let end = value[index..].find('\n').map_or(value.len(), |i| index + i);
    start..end
}

fn is_word(seg: &str) -> bool {
    seg.chars().any(|c| c.is_alphanumeric() || c == '_')
}

/// The start of the word before `from` (or the one `from` is inside).
fn word_start_before(value: &str, from: usize) -> usize {
    value
        .split_word_bound_indices()
        .take_while(|(start, _)| *start < from)
        .filter(|(_, seg)| is_word(seg))
        .last()
        .map_or(0, |(start, _)| start)
}

/// The end of the word after `from` (or the one `from` is inside): a
/// Mac's Option+Right.
fn word_end_after(value: &str, from: usize) -> usize {
    value
        .split_word_bound_indices()
        .find(|(start, seg)| start + seg.len() > from && is_word(seg))
        .map_or(value.len(), |(start, seg)| start + seg.len())
}

/// The start of the next word after `from`, past the rest of the word it
/// is in and the spaces after: Control+Right on Windows and Linux.
fn next_word_start(value: &str, from: usize) -> usize {
    // The segment `from` is in (or the first after it) is left; then the
    // spaces after it are crossed.
    let mut rest = value.split_word_bound_indices().filter(|(start, seg)| start + seg.len() > from).skip(1);
    rest.find(|(_, seg)| !seg.chars().all(char::is_whitespace)).map_or(value.len(), |(start, _)| start)
}

fn prev_grapheme(value: &str, from: usize) -> usize {
    value[..from].grapheme_indices(true).next_back().map_or(0, |(i, _)| i)
}

fn next_grapheme(value: &str, from: usize) -> usize {
    value[from..].graphemes(true).next().map_or(value.len(), |g| from + g.len())
}

fn floor_boundary(value: &str, index: usize) -> usize {
    let mut i = index.min(value.len());
    while !value.is_char_boundary(i) {
        i -= 1;
    }
    i
}

/// A single-line field's pasted text: line breaks dropped, as the HTML
/// spec sanitizes an `<input type=text>` value.
pub(crate) fn strip_line_breaks(text: &str) -> String {
    text.chars().filter(|c| *c != '\n' && *c != '\r').collect()
}

/// `index` as a UTF-16 offset: what a field's `on_key_down` reports its
/// selection in.
pub fn utf16_offset(value: &str, index: usize) -> usize {
    value[..floor_boundary(value, index)].encode_utf16().count()
}

#[cfg(test)]
mod tests;
