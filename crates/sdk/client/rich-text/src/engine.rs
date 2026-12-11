//! The part of the editor every backend shares: it owns the [`Doc`],
//! turns the widget's edits and selection into the source's, re-renders
//! the widget when the source or its objects change from outside, and is
//! the node behind the author's [`TextAreaHandle`].
//!
//! A backend supplies a [`NativeEditor`]: a widget that holds display
//! text, draws each [`OBJECT_CHAR`](crate::OBJECT_CHAR) as its object's
//! chip, and counts positions in UTF-16 units of the display text.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::rc::Rc;

use runtime_shared::primitives::portal::ViewportRect;
use runtime_shared::primitives::text_area::{byte_to_utf16, utf16_to_byte, TextAreaHandle, TextAreaOps};

use crate::doc::{Doc, Edit, InlineObject};
use crate::markdown::{self, Block, Change, Format, Mark};

/// The widget a backend gives the engine. Every position is a UTF-16 unit
/// of the DISPLAY text.
pub(crate) trait NativeEditor {
    /// Show `doc`'s display text with its chips, and select `selection`.
    /// Must not report the change back as an edit (the engine also guards
    /// against it).
    fn render(&self, doc: &Doc, selection: (usize, usize));
    fn selection(&self) -> Option<(usize, usize)>;
    fn set_selection(&self, start: usize, end: usize);
    /// Replace the selection with `text` as an edit, so the change path
    /// reports it.
    fn insert_text(&self, text: &str);
    fn focus(&self);
    fn blur(&self);
    fn select_all(&self);
    fn caret_rect(&self) -> Option<ViewportRect>;
}

/// Author callbacks, in source terms.
pub(crate) struct Callbacks {
    pub on_change: Rc<dyn Fn(String)>,
    pub on_selection_change: Option<Rc<dyn Fn(Range<usize>)>>,
    pub on_object_press: Option<Rc<dyn Fn(Range<usize>)>>,
}

impl Callbacks {
    pub(crate) fn new(on_change: Rc<dyn Fn(String)>) -> Self {
        Self { on_change, on_selection_change: None, on_object_press: None }
    }
}

pub(crate) struct Engine {
    doc: RefCell<Doc>,
    native: RefCell<Option<Rc<dyn NativeEditor>>>,
    callbacks: Callbacks,
    /// Set while the engine writes to the widget, so the widget's own
    /// change and selection reports of that write are not taken as the
    /// user's.
    rendering: Cell<bool>,
    last_selection: Cell<Option<(usize, usize)>>,
    history: RefCell<History>,
    /// The next widget edit is its own undo step (the handle's
    /// `insert_text` / `replace_range`, a cut), whatever it looks like.
    atomic_next: Cell<bool>,
    /// Told `(can_undo, can_redo)` whenever either changes.
    on_history: RefCell<Option<Rc<dyn Fn(bool, bool)>>>,
    now_ms: Box<dyn Fn() -> u64>,
    /// The source is Markdown, shown without its markup.
    markdown: bool,
    /// A command left the caret inside an empty mark (`**|**`): display
    /// position and source offset. The display cannot tell inside from
    /// outside there, so text typed at that display position goes to the
    /// source offset. Any other caret move drops it.
    pending: Cell<Option<(usize, usize)>>,
    /// The mark the pending caret's empty pair is.
    pending_mark: Cell<Option<Mark>>,
    /// Told the selection's [`Format`] whenever it changes.
    on_format: RefCell<Option<Rc<dyn Fn(Format)>>>,
    last_format: RefCell<Option<Format>>,
    /// ⌘K: the app asks for a link, given the one the caret is in.
    on_link_request: RefCell<Option<Rc<dyn Fn(Option<String>)>>>,
    /// Reads the platform clipboard's HTML, for a Markdown-mode paste.
    html_reader: RefCell<Option<Rc<dyn Fn() -> Option<String>>>>,
}

/// One state the editor can go back to.
#[derive(Clone, Debug, PartialEq)]
struct Snapshot {
    source: String,
    objects: Vec<InlineObject>,
    /// Source byte range of the selection.
    selection: Range<usize>,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Kind {
    Insert,
    Delete,
}

/// The typing run the next edit may join.
#[derive(Clone, Debug)]
struct Group {
    kind: Kind,
    /// The source offset a contiguous next edit starts at (an insert) or
    /// ends at (a Backspace).
    at: usize,
    last_ms: u64,
    /// The run so far ended in whitespace: the next word is a new step.
    ended_in_space: bool,
}

/// The editor's undo history, in SOURCE terms.
///
/// The editor keeps its own instead of the platform's because the widget's
/// history records edits to the DISPLAY text, and the editor redraws that
/// text whenever an object appears or the app writes the value: after a
/// redraw the platform's steps describe text that no longer exists. A step
/// here is the state before an edit (source, objects, selection); undoing
/// restores it through the normal render and `on_change` path, so the app's
/// signal follows.
///
/// Typing groups into words: contiguous single insertions within
/// [`GROUP_MS`] join one step until a space is followed by a non-space;
/// Backspace and Delete runs group the same way. Anything else (a paste,
/// a cut, the handle's `replace_range`, a deletion that takes a chip, an
/// edit away from the last one) is a step of its own.
#[derive(Default, Debug)]
struct History {
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    group: Option<Group>,
}

/// How long a pause ends a typing run.
pub(crate) const GROUP_MS: u64 = 1000;
/// Steps kept; the oldest go first.
const MAX_STEPS: usize = 500;

impl Engine {
    pub(crate) fn new(source: String, objects: Vec<InlineObject>, callbacks: Callbacks) -> Rc<Self> {
        Self::with_mode(source, objects, callbacks, false)
    }

    /// An engine whose source is Markdown when `markdown` is set.
    pub(crate) fn with_mode(source: String, objects: Vec<InlineObject>, callbacks: Callbacks, markdown: bool) -> Rc<Self> {
        Rc::new(Self {
            doc: RefCell::new(make_doc(markdown, source, objects)),
            native: RefCell::new(None),
            callbacks,
            rendering: Cell::new(false),
            last_selection: Cell::new(None),
            history: RefCell::new(History::default()),
            atomic_next: Cell::new(false),
            on_history: RefCell::new(None),
            now_ms: Box::new(|| runtime_shared::time::now_micros() / 1000),
            markdown,
            pending: Cell::new(None),
            pending_mark: Cell::new(None),
            on_format: RefCell::new(None),
            last_format: RefCell::new(None),
            on_link_request: RefCell::new(None),
            html_reader: RefCell::new(None),
        })
    }

    /// How this platform reads HTML off its clipboard (Markdown mode).
    pub(crate) fn set_html_reader(&self, f: Rc<dyn Fn() -> Option<String>>) {
        *self.html_reader.borrow_mut() = Some(f);
    }

    /// Cmd/Ctrl+V in Markdown mode: when the clipboard holds HTML, insert
    /// it as Markdown (one undo step) and take the key. `false` leaves the
    /// paste to the widget (plain text).
    pub(crate) fn paste_html(&self) -> bool {
        if !self.markdown {
            return false;
        }
        let reader = self.html_reader.borrow().clone();
        let Some(html) = reader.and_then(|r| r()) else { return false };
        let md = crate::html::html_to_markdown(&html);
        if md.is_empty() {
            return false;
        }
        let Some(n) = self.native() else { return false };
        self.mark_atomic();
        n.insert_text(&md);
        true
    }

    pub(crate) fn is_markdown(&self) -> bool {
        self.markdown
    }

    fn make_doc(&self, source: String, objects: Vec<InlineObject>) -> Doc {
        make_doc(self.markdown, source, objects)
    }

    pub(crate) fn set_on_format(&self, f: Rc<dyn Fn(Format)>) {
        *self.on_format.borrow_mut() = Some(f);
    }

    pub(crate) fn set_on_link_request(&self, f: Rc<dyn Fn(Option<String>)>) {
        *self.on_link_request.borrow_mut() = Some(f);
    }

    #[cfg(test)]
    pub(crate) fn with_clock(self: Rc<Self>, now_ms: impl Fn() -> u64 + 'static) -> Rc<Self> {
        let mut e = Rc::try_unwrap(self).ok().expect("unshared engine");
        e.now_ms = Box::new(now_ms);
        Rc::new(e)
    }

    pub(crate) fn set_on_history(&self, f: Rc<dyn Fn(bool, bool)>) {
        *self.on_history.borrow_mut() = Some(f);
    }

    fn snapshot(&self) -> Snapshot {
        let doc = self.doc.borrow();
        let selection = self.source_selection().unwrap_or(doc.source().len()..doc.source().len());
        Snapshot { source: doc.source().to_owned(), objects: doc.objects().to_vec(), selection }
    }

    fn history_changed(&self) {
        let (u, r) = {
            let h = self.history.borrow();
            (!h.undo.is_empty(), !h.redo.is_empty())
        };
        let cb = self.on_history.borrow().clone();
        if let Some(cb) = cb {
            cb(u, r);
        }
    }

    fn push_step(&self, before: Snapshot) {
        let mut h = self.history.borrow_mut();
        if h.undo.last() != Some(&before) {
            h.undo.push(before);
            if h.undo.len() > MAX_STEPS {
                h.undo.remove(0);
            }
        }
        h.redo.clear();
    }

    /// File `edit` (just made from `before`) in the history: join the open
    /// typing run, or start a step.
    fn record(&self, before: Snapshot, edit: &Edit, took_object: bool) {
        let now = (self.now_ms)();
        let atomic = self.atomic_next.replace(false);
        let kind = match (edit.inserted.is_empty(), edit.replaced.is_empty()) {
            (false, true) if edit.inserted.chars().count() == 1 => Some(Kind::Insert),
            (true, false) if !took_object => Some(Kind::Delete),
            _ => None,
        };
        let joins = {
            let h = self.history.borrow();
            match (&h.group, kind) {
                (Some(g), Some(k)) if !atomic && g.kind == k && now.saturating_sub(g.last_ms) < GROUP_MS => match k {
                    Kind::Insert => {
                        edit.replaced.start == g.at
                            && !(g.ended_in_space && !edit.inserted.chars().all(char::is_whitespace))
                    }
                    Kind::Delete => edit.replaced.end == g.at || edit.replaced.start == g.at,
                },
                _ => false,
            }
        };
        if !joins {
            self.push_step(before);
        }
        let mut h = self.history.borrow_mut();
        h.group = match kind {
            Some(k) if !atomic => Some(Group {
                kind: k,
                at: match k {
                    Kind::Insert => edit.replaced.start + edit.inserted.len(),
                    Kind::Delete => edit.replaced.start,
                },
                last_ms: now,
                ended_in_space: edit.inserted.chars().last().is_some_and(char::is_whitespace),
            }),
            _ => None,
        };
        drop(h);
        self.history_changed();
    }

    /// Go back one step. `false` when there is none.
    pub(crate) fn undo(&self) -> bool {
        self.step(true)
    }

    /// Redo the last undone step. `false` when there is none.
    pub(crate) fn redo(&self) -> bool {
        self.step(false)
    }

    fn step(&self, back: bool) -> bool {
        let current = self.snapshot();
        let target = {
            let mut h = self.history.borrow_mut();
            let target = if back { h.undo.pop() } else { h.redo.pop() };
            let Some(target) = target else { return false };
            if back {
                h.redo.push(current);
            } else {
                h.undo.push(current);
            }
            h.group = None;
            target
        };
        *self.doc.borrow_mut() = self.make_doc(target.source.clone(), target.objects.clone());
        self.pending.set(None);
        self.render_with_source_selection(target.selection.clone());
        self.history_changed();
        (self.callbacks.on_change)(target.source);
        true
    }

    pub(crate) fn can_undo(&self) -> bool {
        !self.history.borrow().undo.is_empty()
    }

    pub(crate) fn can_redo(&self) -> bool {
        !self.history.borrow().redo.is_empty()
    }

    /// Forget every step — for an editor that now shows a different
    /// document, whose history is not this one's.
    pub(crate) fn clear_history(&self) {
        *self.history.borrow_mut() = History::default();
        self.history_changed();
    }

    /// The next widget edit is one undo step of its own.
    pub(crate) fn mark_atomic(&self) {
        self.atomic_next.set(true);
    }

    pub(crate) fn attach(&self, native: Rc<dyn NativeEditor>) {
        *self.native.borrow_mut() = Some(native);
    }

    fn native(&self) -> Option<Rc<dyn NativeEditor>> {
        self.native.borrow().clone()
    }

    /// The display text to create the widget with.
    pub(crate) fn display(&self) -> String {
        self.doc.borrow().display()
    }

    pub(crate) fn doc(&self) -> std::cell::Ref<'_, Doc> {
        self.doc.borrow()
    }

    /// The widget's text changed to `display` (a keystroke, a paste, a
    /// cut, an IME commit, the handle's `insert_text`).
    pub(crate) fn native_changed(&self, display: &str) {
        if self.rendering.get() {
            return;
        }
        let Some(native) = self.native() else { return };
        let units: Vec<u16> = display.encode_utf16().collect();
        let caret = native.selection().map_or(units.len(), |(_, end)| end);
        let pending = self.pending.take();
        let (edit, next, before, took_object) = {
            let doc = self.doc.borrow();
            if doc.display_units() == units.as_slice() {
                return;
            }
            let edit = match pending.and_then(|(d, src)| insertion_at(doc.display_units(), &units, d).map(|t| (src, t))) {
                Some((src, text)) => doc.insert_at(src, &text),
                None => doc.apply_edit(&units, caret),
            };
            let next = self.make_doc(edit.source.clone(), doc.objects_after(&edit));
            let took_object = doc.objects().iter().any(|o| o.range.start < edit.replaced.end && o.range.end > edit.replaced.start);
            // The selection before the edit is gone from the widget; the
            // caret at the edit's start is where undo puts it back.
            let before = Snapshot {
                source: doc.source().to_owned(),
                objects: doc.objects().to_vec(),
                selection: edit.replaced.clone(),
            };
            (edit, next, before, took_object)
        };
        self.record(before, &edit, took_object);
        let source_caret = edit.replaced.start + edit.inserted.len();
        let mut redraw = next.display_units() != units.as_slice();
        if self.markdown && !redraw && !edit.inserted.is_empty() {
            // The widget gave the typed text the style of the text before
            // it (typing after a bold word looks bold). When the Markdown
            // says otherwise, the widget is redrawn with the real styles.
            let at = next.source_to_display(edit.replaced.start, crate::doc::Bias::After);
            let inherited = if at == 0 { Default::default() } else { self.doc.borrow().style_at(at - 1) };
            if next.style_at(at) != inherited {
                redraw = true;
            }
        }
        *self.doc.borrow_mut() = next;
        if redraw {
            // A pasted OBJECT_CHAR was dropped, or (Markdown) the typing
            // made markup that now hides: the widget shows the new text.
            self.render_with_source_selection(source_caret..source_caret);
        }
        (self.callbacks.on_change)(edit.source.clone());
        if self.markdown && edit.inserted == " " {
            if let Some(change) = markdown::typed_shortcut(&edit.source, source_caret) {
                self.apply_change(change);
                return;
            }
        }
        self.report_format();
    }

    /// Apply a command's [`Change`] to the source: one undo step, the
    /// widget redrawn with the change's selection, the app told.
    pub(crate) fn apply_change(&self, change: Change) {
        if change.edits.is_empty() {
            if self.source_selection() != Some(change.selection.clone()) {
                self.render_with_source_selection(change.selection);
            }
            return;
        }
        let before = self.snapshot();
        let (source, objects) = {
            let doc = self.doc.borrow();
            let source = change.apply(doc.source());
            let objects: Vec<InlineObject> = doc
                .objects()
                .iter()
                .filter(|o| change.edits.iter().all(|(r, _)| r.end <= o.range.start || r.start >= o.range.end))
                .map(|o| InlineObject {
                    range: markdown::shift(o.range.start, &change.edits)..markdown::shift(o.range.end, &change.edits),
                    ..o.clone()
                })
                .collect();
            (source, objects)
        };
        self.push_step(before);
        self.history.borrow_mut().group = None;
        self.history_changed();
        *self.doc.borrow_mut() = self.make_doc(source.clone(), objects);
        self.pending.set(None);
        self.render_with_source_selection(change.selection.clone());
        (self.callbacks.on_change)(source);
        self.report_format();
    }

    /// The selection as a source range, or the end of the text.
    fn selection_or_end(&self) -> Range<usize> {
        self.source_selection().unwrap_or_else(|| {
            let end = self.doc.borrow().source().len();
            end..end
        })
    }

    /// Turn `mark` on or off over the selection (Markdown mode).
    pub(crate) fn toggle_mark(&self, mark: Mark) {
        if let (Some((_, src)), Some(pm)) = (self.pending.get(), self.pending_mark.get()) {
            if pm == mark {
                // Off again before anything was typed: the empty pair goes.
                let d = mark.delimiter().len();
                self.apply_change(Change { edits: vec![(src - d..src + d, String::new())], selection: src - d..src - d });
                return;
            }
        }
        let change = {
            let doc = self.doc.borrow();
            let Some(m) = doc.markup() else { return };
            markdown::toggle_mark(doc.source(), m, self.selection_or_end(), mark)
        };
        let caret = (change.selection.is_empty() && !change.edits.is_empty()).then_some(change.selection.start);
        self.apply_change(change);
        if let Some(src) = caret {
            // Inside the empty pair just made: the next typing goes there.
            let d = self.doc.borrow().source_to_display(src, crate::doc::Bias::Before);
            self.pending.set(Some((d, src)));
            self.pending_mark.set(Some(mark));
            self.report_format();
        }
    }

    /// Give the selected lines block type `block` (Markdown mode).
    pub(crate) fn set_block(&self, block: Block) {
        let change = {
            let doc = self.doc.borrow();
            let Some(m) = doc.markup() else { return };
            markdown::set_block(doc.source(), m, self.selection_or_end(), block)
        };
        self.apply_change(change);
    }

    /// Link the selection to `url`, change the link the caret is in, or
    /// (`None`) take that link away (Markdown mode).
    pub(crate) fn set_link(&self, url: Option<&str>) {
        let change = {
            let doc = self.doc.borrow();
            let Some(m) = doc.markup() else { return };
            markdown::set_link(doc.source(), m, self.selection_or_end(), url)
        };
        self.apply_change(change);
    }

    /// Move the selected list items one level in or out. `false` when the
    /// caret is not in a list (Tab then does what it does elsewhere).
    pub(crate) fn indent(&self, deeper: bool) -> bool {
        if !self.markdown {
            return false;
        }
        let change = markdown::indent(self.doc.borrow().source(), self.selection_or_end(), deeper);
        match change {
            Some(c) => {
                self.apply_change(c);
                true
            }
            None => false,
        }
    }

    /// Quote the selected lines, or take a quote level away.
    pub(crate) fn toggle_quote(&self) {
        if !self.markdown {
            return;
        }
        let change = markdown::toggle_quote(self.doc.borrow().source(), self.selection_or_end());
        self.apply_change(change);
    }

    /// Tick or untick the task the caret is on.
    pub(crate) fn toggle_task(&self) {
        let at = self.selection_or_end().start;
        let change = markdown::toggle_task_at(self.doc.borrow().source(), at);
        if let Some(c) = change {
            let sel = self.selection_or_end();
            self.apply_change(Change { selection: sel, ..c });
        }
    }

    /// Enter with a caret: continue or end a list or quote. `false` for a
    /// plain line break, left to the widget.
    pub(crate) fn enter(&self) -> bool {
        if !self.markdown {
            return false;
        }
        let sel = self.selection_or_end();
        if !sel.is_empty() {
            return false;
        }
        let change = {
            let doc = self.doc.borrow();
            doc.markup().and_then(|m| markdown::enter(doc.source(), m, sel.start))
        };
        match change {
            Some(c) => {
                self.apply_change(c);
                true
            }
            None => false,
        }
    }

    /// Backspace with a caret at a block's text start: remove the block's
    /// markup. `false` anywhere else.
    pub(crate) fn backspace(&self) -> bool {
        if !self.markdown {
            return false;
        }
        let sel = self.selection_or_end();
        if !sel.is_empty() {
            return false;
        }
        // Computed before applying: `apply_change` takes the document mutably.
        let change = markdown::backspace_at_block_start(self.doc.borrow().source(), sel.start);
        match change {
            Some(c) => {
                self.apply_change(c);
                true
            }
            None => false,
        }
    }

    /// ⌘K: hand the app the link the caret is in, for its link UI. `false`
    /// when the app takes no link requests.
    pub(crate) fn request_link(&self) -> bool {
        let cb = self.on_link_request.borrow().clone();
        let Some(cb) = cb else { return false };
        cb(self.format().link);
        true
    }

    /// The selection's formatting (Markdown mode; default otherwise).
    pub(crate) fn format(&self) -> Format {
        let doc = self.doc.borrow();
        let Some(m) = doc.markup() else { return Format::default() };
        let sel = match self.pending.get() {
            Some((_, src)) => src..src,
            None => self.source_selection().unwrap_or(0..0),
        };
        let mut f = markdown::format_at(doc.source(), m, sel);
        if self.pending.get().is_some() {
            // An empty pair is no mark to the parser yet.
            match self.pending_mark.get() {
                Some(Mark::Bold) => f.bold = true,
                Some(Mark::Italic) => f.italic = true,
                Some(Mark::Strike) => f.strike = true,
                Some(Mark::Code) => f.code = true,
                None => {}
            }
        }
        f
    }

    fn report_format(&self) {
        if !self.markdown {
            return;
        }
        let cb = self.on_format.borrow().clone();
        let Some(cb) = cb else { return };
        let f = self.format();
        if self.last_format.borrow().as_ref() == Some(&f) {
            return;
        }
        *self.last_format.borrow_mut() = Some(f.clone());
        cb(f);
    }

    /// The source or its objects changed (the app's signal, the producer
    /// catching up with an edit). Re-render only when what the widget
    /// shows would change, keeping the selection where it was in the
    /// source.
    pub(crate) fn sync(&self, source: String, objects: Vec<InlineObject>) {
        // The app wrote a text the editor did not make: going back to the
        // text before it is an undo step of its own.
        if self.doc.borrow().source() != source {
            let before = self.snapshot();
            self.push_step(before);
            self.history.borrow_mut().group = None;
            self.history_changed();
        }
        let next = self.make_doc(source, objects);
        let selection = self.source_selection();
        let same = {
            let doc = self.doc.borrow();
            doc.display_units() == next.display_units() && doc.objects() == next.objects() && doc.source() == next.source()
        };
        *self.doc.borrow_mut() = next;
        if !same {
            let sel = selection.unwrap_or_else(|| {
                let end = self.doc.borrow().source().len();
                end..end
            });
            self.render_with_source_selection(sel);
        }
    }

    fn render_with_source_selection(&self, sel: Range<usize>) {
        let Some(native) = self.native() else { return };
        let (start, end) = {
            let doc = self.doc.borrow();
            let r = doc.source_range_to_display(sel);
            (r.start, r.end)
        };
        self.rendering.set(true);
        native.render(&self.doc.borrow(), (start, end));
        self.rendering.set(false);
        self.report_selection(start, end);
    }

    /// The selection, as a source byte range.
    pub(crate) fn source_selection(&self) -> Option<Range<usize>> {
        let (a, b) = self.native()?.selection()?;
        let doc = self.doc.borrow();
        Some(doc.display_to_source(a)..doc.display_to_source(b))
    }

    /// The widget's selection moved to display units `start..end`.
    pub(crate) fn native_selection_changed(&self, start: usize, end: usize) {
        if self.rendering.get() {
            return;
        }
        if self.pending.get().is_some_and(|(d, _)| (d, d) != (start, end)) {
            self.pending.set(None);
        }
        self.report_selection(start, end);
        self.report_format();
    }

    fn report_selection(&self, start: usize, end: usize) {
        let Some(cb) = self.callbacks.on_selection_change.clone() else { return };
        if self.last_selection.get() == Some((start, end)) {
            return;
        }
        self.last_selection.set(Some((start, end)));
        let range = {
            let doc = self.doc.borrow();
            doc.display_to_source(start)..doc.display_to_source(end)
        };
        cb(range);
    }

    /// The chip at display unit `unit` was pressed: a task's box ticks,
    /// an app object reports its range.
    pub(crate) fn object_pressed(&self, unit: usize) {
        let check = self.doc.borrow().check_at_unit(unit);
        if let Some(r) = check {
            let change = markdown::toggle_task_at(self.doc.borrow().source(), r.start);
            if let Some(c) = change {
                let sel = self.source_selection().unwrap_or(c.selection.clone());
                self.apply_change(Change { selection: sel, ..c });
            }
            return;
        }
        let Some(cb) = self.callbacks.on_object_press.clone() else { return };
        let range = self.doc.borrow().object_at_unit(unit).map(|o| o.range.clone());
        if let Some(range) = range {
            cb(range);
        }
    }

    /// Delete the selection, as a cut does after copying it.
    pub(crate) fn cut_selection(&self) {
        if let Some(n) = self.native() {
            self.mark_atomic();
            n.insert_text("");
        }
    }

    /// What a copy of display units `range` puts on the clipboard.
    pub(crate) fn copy_text(&self, range: Range<usize>) -> String {
        self.doc.borrow().source_for_display(range)
    }

    /// The author's handle: a [`TextAreaHandle`] whose positions are the
    /// SOURCE's.
    pub(crate) fn handle(self: &Rc<Self>) -> TextAreaHandle {
        TextAreaHandle::new(self.clone() as Rc<dyn Any>, &ENGINE_OPS)
    }
}

/// The document for an engine's mode.
fn make_doc(markdown: bool, source: String, objects: Vec<InlineObject>) -> Doc {
    if markdown {
        Doc::markdown(source, objects)
    } else {
        Doc::new(source, objects)
    }
}

/// `new` is `old` with text inserted at display unit `at` and nothing
/// else changed: that text.
fn insertion_at(old: &[u16], new: &[u16], at: usize) -> Option<String> {
    let k = new.len().checked_sub(old.len())?;
    if k == 0 || at > old.len() || new[..at] != old[..at] || new[at + k..] != old[at..] {
        return None;
    }
    Some(String::from_utf16_lossy(&new[at..at + k]))
}

struct EngineOps;
static ENGINE_OPS: EngineOps = EngineOps;

fn engine(node: &dyn Any) -> Option<&Engine> {
    node.downcast_ref::<Engine>()
}

/// `TextAreaOps` counts UTF-16 units of the VALUE (here: the source); the
/// engine converts them to and from the widget's display units.
impl TextAreaOps for EngineOps {
    fn focus(&self, node: &dyn Any) {
        if let Some(n) = engine(node).and_then(Engine::native) {
            n.focus();
        }
    }
    fn blur(&self, node: &dyn Any) {
        if let Some(n) = engine(node).and_then(Engine::native) {
            n.blur();
        }
    }
    fn select_all(&self, node: &dyn Any) {
        if let Some(n) = engine(node).and_then(Engine::native) {
            n.select_all();
        }
    }
    fn insert_text(&self, node: &dyn Any, text: &str) {
        if let Some(e) = engine(node) {
            if let Some(n) = e.native() {
                e.mark_atomic();
                n.insert_text(text);
            }
        }
    }
    fn value(&self, node: &dyn Any) -> String {
        engine(node).map(|e| e.doc.borrow().source().to_owned()).unwrap_or_default()
    }
    fn selection_utf16(&self, node: &dyn Any) -> Option<(usize, usize)> {
        let e = engine(node)?;
        let r = e.source_selection()?;
        let doc = e.doc.borrow();
        Some((byte_to_utf16(doc.source(), r.start), byte_to_utf16(doc.source(), r.end)))
    }
    fn set_selection_utf16(&self, node: &dyn Any, start: usize, end: usize) {
        let Some(e) = engine(node) else { return };
        let Some(n) = e.native() else { return };
        let r = {
            let doc = e.doc.borrow();
            let src = doc.source();
            doc.source_range_to_display(utf16_to_byte(src, start)..utf16_to_byte(src, end))
        };
        n.set_selection(r.start, r.end);
    }
    fn caret_rect(&self, node: &dyn Any) -> Option<ViewportRect> {
        engine(node)?.native()?.caret_rect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A widget that holds display text and a selection in UTF-16 units,
    /// edits like a text field, and reports back through the engine.
    struct FakeNative {
        engine: RefCell<std::rc::Weak<Engine>>,
        text: RefCell<Vec<u16>>,
        sel: Cell<(usize, usize)>,
        renders: Cell<usize>,
    }

    impl FakeNative {
        fn type_text(&self, text: &str) {
            let (a, b) = self.sel.get();
            let mut t = self.text.borrow().clone();
            let ins: Vec<u16> = text.encode_utf16().collect();
            t.splice(a..b, ins.iter().copied());
            let caret = a + ins.len();
            *self.text.borrow_mut() = t.clone();
            self.sel.set((caret, caret));
            let e = self.engine.borrow().upgrade().unwrap();
            e.native_changed(&String::from_utf16(&t).unwrap());
            e.native_selection_changed(caret, caret);
        }
        fn backspace(&self) {
            let (a, b) = self.sel.get();
            let (a, b) = if a == b { (a.saturating_sub(1), b) } else { (a, b) };
            self.sel.set((a, b));
            self.type_text("");
        }
    }

    impl NativeEditor for FakeNative {
        fn render(&self, doc: &Doc, selection: (usize, usize)) {
            *self.text.borrow_mut() = doc.display_units().to_vec();
            self.sel.set(selection);
            self.renders.set(self.renders.get() + 1);
            // A real widget reports its own write; the engine must ignore it.
            let e = self.engine.borrow().upgrade().unwrap();
            e.native_changed(&doc.display());
        }
        fn selection(&self) -> Option<(usize, usize)> {
            Some(self.sel.get())
        }
        fn set_selection(&self, start: usize, end: usize) {
            self.sel.set((start, end));
        }
        fn insert_text(&self, text: &str) {
            self.type_text(text);
        }
        fn focus(&self) {}
        fn blur(&self) {}
        fn select_all(&self) {}
        fn caret_rect(&self) -> Option<ViewportRect> {
            None
        }
    }

    /// The producer CrewForge would write: every `{…}` is a reference.
    fn references(text: &str) -> Vec<InlineObject> {
        let mut out = Vec::new();
        let mut from = 0;
        while let Some(open) = text[from..].find('{') {
            let open = from + open;
            let Some(close) = text[open..].find('}') else { break };
            let close = open + close + 1;
            out.push(InlineObject::new(open..close, text[open + 1..close - 1].to_uppercase()));
            from = close;
        }
        out
    }

    struct Rig {
        engine: Rc<Engine>,
        native: Rc<FakeNative>,
        changes: Rc<RefCell<Vec<String>>>,
        selections: Rc<RefCell<Vec<Range<usize>>>>,
        presses: Rc<RefCell<Vec<Range<usize>>>>,
    }

    fn rig(source: &str) -> Rig {
        rig_at(source, Rc::new(Cell::new(0)))
    }

    /// An engine over `source`, with the app accepting every change and
    /// the producer re-deriving objects from it (what the mount's effect
    /// does), on a clock the test moves.
    fn rig_at(source: &str, clock: Rc<Cell<u64>>) -> Rig {
        let changes: Rc<RefCell<Vec<String>>> = Rc::default();
        let selections: Rc<RefCell<Vec<Range<usize>>>> = Rc::default();
        let presses: Rc<RefCell<Vec<Range<usize>>>> = Rc::default();
        let (c, s, p) = (changes.clone(), selections.clone(), presses.clone());
        let engine = Engine::new(
            source.to_owned(),
            references(source),
            Callbacks {
                on_change: Rc::new(move |v| c.borrow_mut().push(v)),
                on_selection_change: Some(Rc::new(move |r| s.borrow_mut().push(r))),
                on_object_press: Some(Rc::new(move |r| p.borrow_mut().push(r))),
            },
        )
        .with_clock(move || clock.get());
        let native = Rc::new(FakeNative {
            engine: RefCell::new(Rc::downgrade(&engine)),
            text: RefCell::new(engine.doc().display_units().to_vec()),
            sel: Cell::new((0, 0)),
            renders: Cell::new(0),
        });
        engine.attach(native.clone());
        Rig { engine, native, changes, selections, presses }
    }

    impl Rig {
        /// The app takes the last change and the producer re-derives.
        fn accept(&self) {
            let v = self.changes.borrow().last().cloned().unwrap();
            self.engine.sync(v.clone(), references(&v));
        }
        /// Type `text` a character at a time, the app accepting each.
        fn type_chars(&self, text: &str) {
            for c in text.chars() {
                self.native.type_text(&c.to_string());
                self.accept();
            }
        }
        fn source(&self) -> String {
            self.engine.doc().source().to_owned()
        }
        fn undo(&self) {
            assert!(self.engine.undo(), "a step to undo");
            self.accept();
        }
        fn redo(&self) {
            assert!(self.engine.redo(), "a step to redo");
            self.accept();
        }
    }

    #[test]
    fn typing_undoes_a_word_at_a_time() {
        let r = rig("");
        r.type_chars("rate * qty");
        r.undo();
        assert_eq!(r.source(), "rate * ");
        r.undo();
        assert_eq!(r.source(), "rate ");
        r.undo();
        assert_eq!(r.source(), "");
        assert!(!r.engine.can_undo());
        r.redo();
        assert_eq!(r.source(), "rate ");
    }

    #[test]
    fn a_pause_ends_a_typing_step() {
        let clock = Rc::new(Cell::new(0));
        let r = rig_at("", clock.clone());
        r.type_chars("ab");
        clock.set(GROUP_MS + 1);
        r.type_chars("cd");
        r.undo();
        assert_eq!(r.source(), "ab");
    }

    /// The case the native history gets wrong: the chip's redraw is not in
    /// the platform's history, so its undo applies to the wrong text. Here
    /// Backspace over a chip and an undo give the reference back, with the
    /// caret where it was.
    #[test]
    fn undo_brings_a_deleted_chip_back_with_the_caret() {
        let r = rig("{qty} * {rate}");
        r.native.sel.set((5, 5));
        r.native.backspace();
        r.accept();
        assert_eq!(r.source(), "{qty} * ");
        r.undo();
        assert_eq!(r.source(), "{qty} * {rate}");
        assert_eq!(r.native.text.borrow().as_slice(), "\u{FFFC} * \u{FFFC}".encode_utf16().collect::<Vec<_>>().as_slice());
        assert_eq!(r.engine.source_selection(), Some(8..14), "the reference it took, selected");
        r.redo();
        assert_eq!(r.source(), "{qty} * ");
    }

    #[test]
    fn a_typed_reference_turning_into_a_chip_undoes_cleanly() {
        let r = rig("");
        r.type_chars("{qty}");
        assert_eq!(r.engine.doc().display(), "\u{FFFC}");
        r.undo();
        assert_eq!(r.source(), "");
        assert_eq!(r.native.text.borrow().len(), 0, "the widget shows the text it went back to");
    }

    #[test]
    fn replace_range_is_one_step_of_its_own() {
        let r = rig("");
        r.type_chars("x + {den");
        let h = r.engine.handle();
        h.replace_range(4..8, "{density}");
        r.accept();
        assert_eq!(r.source(), "x + {density}");
        r.undo();
        assert_eq!(r.source(), "x + {den", "the pick comes off, the typing stays");
    }

    #[test]
    fn an_app_write_is_a_step_and_an_edit_clears_redo() {
        let r = rig("");
        r.type_chars("a");
        r.engine.sync("loaded".into(), references("loaded"));
        r.undo();
        assert_eq!(r.source(), "a", "back to before the app's write");
        r.type_chars("b");
        assert!(!r.engine.can_redo(), "a new edit drops what was undone");
    }

    fn key(k: &str, shift: bool) -> runtime_shared::primitives::key::KeyEvent {
        runtime_shared::primitives::key::KeyEvent {
            key: k.into(),
            shift,
            ctrl: false,
            alt: false,
            meta: true,
            selection_start: 0,
            selection_end: 0,
            ..Default::default()
        }
    }

    /// Cmd+Z and Shift+Cmd+Z go to the editor's history and are kept from
    /// the widget (whose own undo would apply to the wrong text), even
    /// with nothing to undo.
    #[test]
    fn the_undo_keys_drive_the_editors_history_not_the_widgets() {
        use runtime_shared::primitives::key::KeyOutcome;
        let r = rig("");
        r.type_chars("ab");
        let keys = crate::editor_keys(None, Rc::downgrade(&r.engine));
        assert_eq!(keys(&key("z", false)), KeyOutcome::PreventDefault);
        r.accept();
        assert_eq!(r.source(), "");
        assert_eq!(keys(&key("z", false)), KeyOutcome::PreventDefault, "nothing left: still not the widget's");
        assert_eq!(keys(&key("Z", true)), KeyOutcome::PreventDefault);
        r.accept();
        assert_eq!(r.source(), "ab");
        assert_eq!(keys(&key("a", false)), KeyOutcome::Default, "other shortcuts pass");
    }

    #[test]
    fn clear_history_forgets_every_step() {
        let r = rig("");
        r.type_chars("abc");
        r.engine.clear_history();
        assert!(!r.engine.can_undo());
        assert!(!r.engine.undo());
    }

    /// The whole loop the ask describes: typing a reference turns it into
    /// a chip once it closes, the caret lands after the chip, and
    /// Backspace then removes all of it.
    #[test]
    fn a_typed_reference_becomes_one_chip_and_backspace_removes_it_whole() {
        let r = rig("");
        r.native.type_text("{qty");
        r.accept();
        assert_eq!(r.engine.doc().display(), "{qty", "unclosed: plain text");
        r.native.type_text("}");
        r.accept();
        assert_eq!(r.engine.doc().display(), "\u{FFFC}", "closed: one chip");
        assert_eq!(r.native.sel.get(), (1, 1), "the caret after the chip");
        assert_eq!(r.engine.source_selection(), Some(5..5));

        r.native.backspace();
        assert_eq!(r.changes.borrow().last().map(String::as_str), Some(""), "the whole reference went");
    }

    #[test]
    fn the_engines_own_render_is_not_taken_for_an_edit() {
        let r = rig("{a}");
        r.engine.sync("{a} {b}".into(), references("{a} {b}"));
        assert_eq!(r.native.renders.get(), 1);
        assert!(r.changes.borrow().is_empty(), "a render reported as an edit would loop: {:?}", r.changes.borrow());
    }

    #[test]
    fn an_unchanged_sync_does_not_redraw() {
        let r = rig("{a} x");
        r.engine.sync("{a} x".into(), references("{a} x"));
        assert_eq!(r.native.renders.get(), 0, "a redraw moves the caret and drops IME state");
    }

    #[test]
    fn the_handle_speaks_source_bytes() {
        let r = rig("é {qty} *");
        let h = r.engine.handle();
        assert_eq!(h.value(), "é {qty} *");
        h.set_selection(4..6); // inside {qty}: widens to the whole chip
        assert_eq!(r.native.sel.get(), (2, 3));
        assert_eq!(h.selection(), Some(3..8));
        h.replace_range(9..10, "+ {b}");
        assert_eq!(r.changes.borrow().last().map(String::as_str), Some("é {qty} + {b}"));
    }

    #[test]
    fn selection_reports_are_source_ranges() {
        let r = rig("{qty} * 2");
        r.engine.native_selection_changed(1, 1);
        r.engine.native_selection_changed(0, 3);
        assert_eq!(r.selections.borrow().as_slice(), [5..5, 0..7]);
    }

    #[test]
    fn a_press_on_a_chip_reports_its_range() {
        let r = rig("x {qty} {b}");
        r.engine.object_pressed(4);
        r.engine.object_pressed(0);
        assert_eq!(r.presses.borrow().as_slice(), [8..11], "unit 0 is plain text: no press");
    }

    // ── Markdown ───────────────────────────────────────────────────

    /// A Markdown-mode engine with no objects; the app accepts each change.
    fn md_rig(source: &str) -> (Rig, Rc<RefCell<Vec<Format>>>) {
        let changes: Rc<RefCell<Vec<String>>> = Rc::default();
        let c = changes.clone();
        let engine = Engine::with_mode(
            source.to_owned(),
            Vec::new(),
            Callbacks::new(Rc::new(move |v| c.borrow_mut().push(v))),
            true,
        );
        let formats: Rc<RefCell<Vec<Format>>> = Rc::default();
        let f = formats.clone();
        engine.set_on_format(Rc::new(move |x| f.borrow_mut().push(x)));
        let native = Rc::new(FakeNative {
            engine: RefCell::new(Rc::downgrade(&engine)),
            text: RefCell::new(engine.doc().display_units().to_vec()),
            sel: Cell::new((0, 0)),
            renders: Cell::new(0),
        });
        engine.attach(native.clone());
        (Rig { engine, native, changes, selections: Rc::default(), presses: Rc::default() }, formats)
    }

    impl Rig {
        fn md_accept(&self) {
            let v = self.changes.borrow().last().cloned().unwrap();
            self.engine.sync(v, Vec::new());
        }
        fn shown(&self) -> String {
            String::from_utf16(&self.native.text.borrow()).unwrap()
        }
    }

    #[test]
    fn typed_markdown_turns_into_formatting_as_it_closes() {
        let (r, _) = md_rig("");
        for c in "say **hi**".chars() {
            r.native.type_text(&c.to_string());
            r.md_accept();
        }
        assert_eq!(r.source(), "say **hi**");
        assert_eq!(r.shown(), "say hi", "the delimiters hide once the mark closes");
        r.native.type_text("!");
        r.md_accept();
        assert_eq!(r.source(), "say **hi**!", "typing after it is outside the bold");
    }

    #[test]
    fn bold_at_a_caret_makes_the_next_typing_bold() {
        let (r, formats) = md_rig("ab");
        r.native.sel.set((1, 1));
        r.engine.toggle_mark(Mark::Bold);
        assert_eq!(r.source(), "a****b");
        assert!(formats.borrow().last().unwrap().bold, "the toolbar shows it on");
        r.native.type_text("x");
        r.md_accept();
        assert_eq!(r.source(), "a**x**b");
        assert_eq!(r.shown(), "axb");
    }

    #[test]
    fn bold_twice_at_a_caret_takes_the_empty_pair_back_out() {
        let (r, formats) = md_rig("ab");
        r.native.sel.set((1, 1));
        r.engine.toggle_mark(Mark::Bold);
        r.engine.toggle_mark(Mark::Bold);
        assert_eq!(r.source(), "ab");
        assert!(!formats.borrow().last().unwrap().bold);
    }

    #[test]
    fn bold_over_a_selection_wraps_it_and_undoes_in_one_step() {
        let (r, _) = md_rig("one two");
        r.native.sel.set((4, 7));
        r.engine.toggle_mark(Mark::Bold);
        assert_eq!(r.source(), "one **two**");
        assert_eq!(r.engine.source_selection(), Some(4..11), "the word stays selected, delimiters and all");
        r.engine.toggle_mark(Mark::Bold);
        assert_eq!(r.source(), "one two");
        r.engine.undo();
        assert_eq!(r.source(), "one **two**");
    }

    #[test]
    fn enter_continues_a_list_through_the_keys() {
        let (r, _) = md_rig("- a");
        let len = r.engine.doc().display_units().len();
        r.native.sel.set((len, len));
        let keys = crate::editor_keys(None, Rc::downgrade(&r.engine));
        let mut enter = key("Enter", false);
        enter.meta = false;
        assert_eq!(keys(&enter), runtime_shared::primitives::key::KeyOutcome::PreventDefault);
        assert_eq!(r.source(), "- a\n- ");
        assert_eq!(r.shown(), "\u{2022} a\n\u{2022} ");
        r.native.type_text("b");
        r.md_accept();
        assert_eq!(r.source(), "- a\n- b", "the caret was after the new bullet");
    }

    #[test]
    fn backspace_at_an_indented_items_start_drops_its_bullet() {
        let (r, _) = md_rig("1. a\n\n   - item");
        let len = r.engine.doc().display_units().len();
        r.native.sel.set((len - 4, len - 4));
        assert!(r.engine.backspace(), "taken: the caret is at the item's text");
        assert_eq!(r.source(), "1. a\n\n   item");
    }

    /// A widget gives typed text the style of the text before it; when the
    /// Markdown says the new text is styled otherwise (typed after a bold
    /// word, so outside the bold), the widget is redrawn with the real
    /// styles. Typing inside a run that keeps its style is not redrawn.
    #[test]
    fn typing_where_the_style_changes_redraws_the_widget() {
        let (r, _) = md_rig("a **bc**");
        r.native.sel.set((4, 4));
        let before = r.native.renders.get();
        r.native.type_text("d");
        assert_eq!(r.source(), "a **bc**d");
        assert_eq!(r.native.renders.get(), before + 1, "after the bold word: redrawn plain");
        r.native.sel.set((3, 3));
        let before = r.native.renders.get();
        r.native.type_text("x");
        assert_eq!(r.source(), "a **bxc**d");
        assert_eq!(r.native.renders.get(), before, "inside the bold word: nothing to redraw");
    }

    #[test]
    fn pressing_a_tasks_box_ticks_it() {
        let (r, _) = md_rig("- [ ] buy");
        r.engine.object_pressed(0);
        assert_eq!(r.source(), "- [x] buy");
        assert_eq!(r.engine.doc().chips().next().map(|(_, c)| c.label), Some("\u{2611}".to_owned()));
    }

    #[test]
    fn the_markdown_keys_format_and_ask_for_a_link() {
        let (r, _) = md_rig("word");
        r.native.sel.set((0, 4));
        let asked: Rc<RefCell<Vec<Option<String>>>> = Rc::default();
        let a = asked.clone();
        r.engine.set_on_link_request(Rc::new(move |cur| a.borrow_mut().push(cur)));
        let keys = crate::editor_keys(None, Rc::downgrade(&r.engine));
        keys(&key("i", false));
        assert_eq!(r.source(), "_word_");
        keys(&key("k", false));
        assert_eq!(asked.borrow().as_slice(), [None]);
        r.engine.set_link(Some("https://e.com"));
        assert_eq!(r.source(), "[_word_](https://e.com)", "the link takes the italic word whole");
    }

    #[test]
    fn a_plain_editor_ignores_the_markdown_keys() {
        let r = rig("x");
        let keys = crate::editor_keys(None, Rc::downgrade(&r.engine));
        assert_eq!(keys(&key("b", false)), runtime_shared::primitives::key::KeyOutcome::Default);
        let mut enter = key("Enter", false);
        enter.meta = false;
        assert_eq!(keys(&enter), runtime_shared::primitives::key::KeyOutcome::Default);
    }

    #[test]
    fn copy_puts_the_source_on_the_clipboard() {
        let r = rig("{qty} * {b}");
        assert_eq!(r.engine.copy_text(0..5), "{qty} * {b}");
    }
}
