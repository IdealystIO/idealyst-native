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

use crate::doc::{Doc, InlineObject};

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

pub(crate) struct Engine {
    doc: RefCell<Doc>,
    native: RefCell<Option<Rc<dyn NativeEditor>>>,
    callbacks: Callbacks,
    /// Set while the engine writes to the widget, so the widget's own
    /// change and selection reports of that write are not taken as the
    /// user's.
    rendering: Cell<bool>,
    last_selection: Cell<Option<(usize, usize)>>,
}

impl Engine {
    pub(crate) fn new(source: String, objects: Vec<InlineObject>, callbacks: Callbacks) -> Rc<Self> {
        Rc::new(Self {
            doc: RefCell::new(Doc::new(source, objects)),
            native: RefCell::new(None),
            callbacks,
            rendering: Cell::new(false),
            last_selection: Cell::new(None),
        })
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
        let (edit, next) = {
            let doc = self.doc.borrow();
            if doc.display_units() == units.as_slice() {
                return;
            }
            let edit = doc.apply_edit(&units, caret);
            let next = Doc::new(edit.source.clone(), doc.objects_after(&edit));
            (edit, next)
        };
        let source_caret = edit.replaced.start + edit.inserted.len();
        let redraw = next.display_units() != units.as_slice();
        *self.doc.borrow_mut() = next;
        if redraw {
            // A pasted OBJECT_CHAR was dropped: the widget must lose it too.
            self.render_with_source_selection(source_caret..source_caret);
        }
        (self.callbacks.on_change)(edit.source);
    }

    /// The source or its objects changed (the app's signal, the producer
    /// catching up with an edit). Re-render only when what the widget
    /// shows would change, keeping the selection where it was in the
    /// source.
    pub(crate) fn sync(&self, source: String, objects: Vec<InlineObject>) {
        let next = Doc::new(source, objects);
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
        self.report_selection(start, end);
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

    /// The chip at display unit `unit` was pressed.
    pub(crate) fn object_pressed(&self, unit: usize) {
        let Some(cb) = self.callbacks.on_object_press.clone() else { return };
        let range = self.doc.borrow().object_at_unit(unit).map(|o| o.range.clone());
        if let Some(range) = range {
            cb(range);
        }
    }

    /// Delete the selection, as a cut does after copying it.
    pub(crate) fn cut_selection(&self) {
        if let Some(n) = self.native() {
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
        if let Some(n) = engine(node).and_then(Engine::native) {
            n.insert_text(text);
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

    /// An engine over `source`, with the app accepting every change and
    /// the producer re-deriving objects from it (what the mount's effect
    /// does).
    fn rig(source: &str) -> Rig {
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
        );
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

    #[test]
    fn copy_puts_the_source_on_the_clipboard() {
        let r = rig("{qty} * {b}");
        assert_eq!(r.engine.copy_text(0..5), "{qty} * {b}");
    }
}
