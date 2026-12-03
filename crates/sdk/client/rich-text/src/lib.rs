//! `rich_text_editor` — editable text with inline objects.
//!
//! An inline object is a range of the text that the editor draws as a
//! chip with its own label and edits as one unit. The text keeps what the
//! app stores (`{heading.drift_width}`, a stable slug); the chip shows
//! what a person reads (`Heading › Drift width`). The caret never lands
//! inside a chip, the arrow keys step over it, Backspace or Delete next to
//! it removes all of it, a selection takes it whole, and copying yields
//! the underlying text, so pasting it back makes the same chip.
//!
//! `codeblock::code_editor` is the plain-text sibling: every glyph it
//! draws is a glyph of the buffer, decorated. This editor draws text the
//! buffer does not hold, which is why it is its own primitive.
//!
//! ```ignore
//! use rich_text::{rich_text_editor, ChipStyle, InlineObject};
//!
//! // At boot: `start_in("#app", rich_text::register, app)`.
//! let formula = signal(String::from("{qty} * {heading.drift_width}"));
//! rich_text_editor(formula, move |v| formula.set(v))
//!     .objects(|text| references(text))     // -> Vec<InlineObject>
//!     .on_object_press(|range| open_variable_menu(range))
//! ```
//!
//! Objects come from the text, like `code_editor` decorations: the app's
//! producer is called with the current text and says which ranges are
//! objects. Typing `{qty}` therefore makes a chip once the producer
//! recognizes it, and nothing a person types or pastes can make an object
//! the producer did not.
//!
//! ## How it is built
//!
//! [`doc`] holds the model: the source, its objects, and the display text
//! the native widget holds, where each object is one U+FFFC character.
//! The widget draws that character as the chip, which is what gives the
//! atomic caret behavior on every platform. [`engine`] maps the widget's
//! edits and selection back to the source. Each backend contributes only
//! the widget: the text view its `text_area` uses, with the chips drawn in
//! as attachments (`NSTextAttachment` on Apple platforms, a replacement
//! span on Android, a child anchor on GTK), and a `contenteditable`
//! element on the web.
//!
//! ## The handle
//!
//! `.bind(..)` / `.on_handle(..)` give a [`TextAreaHandle`] whose
//! positions are byte ranges into the SOURCE: `selection()`,
//! `set_selection()`, `replace_range()`, `caret_anchor()`, the same calls
//! `text_area` has. A selection that would end inside an object widens to
//! the whole object.
//!
//! ## Undo
//!
//! The editor keeps its own undo history ([`History`]) and takes the
//! platform's undo keys for it: the widget's history records edits to the
//! display text, which the editor redraws whenever a chip appears or the
//! app writes the value, so the platform's steps would undo the wrong text.
//! The platform's own undo is turned off where it can be (macOS, GTK) and
//! cleared at each redraw where it cannot (iOS, whose shake and three-finger
//! gestures bypass the keys).

pub mod doc;
mod engine;
#[cfg(all(target_os = "macos", not(target_arch = "wasm32")))]
mod macos;
#[cfg(target_arch = "wasm32")]
mod web;
#[cfg(all(target_os = "ios", not(target_arch = "wasm32")))]
mod ios;
#[cfg(all(target_os = "android", not(target_arch = "wasm32")))]
mod android;
#[cfg(all(target_os = "linux", not(target_arch = "wasm32")))]
mod linux;

use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;

use runtime_scene::{item, Element, MountCx, Registry};
use runtime_shared::accessibility::AccessibilityProps;
use runtime_shared::primitives::key::{KeyDownHandler, KeyEvent, KeyOutcome};
pub use runtime_shared::primitives::text_area::TextAreaHandle;
use runtime_vocabulary::caps::TextInputOps;
use runtime_vocabulary::glue::IntoElement;
use runtime_vocabulary::style_attach::{attach_style, IntoStyleProp, StyleProp, StyleServices};
use runtime_world::{effect, ReadSignal, Signal};

pub use doc::{ChipStyle, InlineObject, OBJECT_CHAR};
use doc::Doc;
use engine::{Callbacks, Engine, NativeEditor};

/// Where the objects come from.
pub(crate) enum ObjectSource {
    None,
    /// Called with the text about to be shown, so the ranges always fit it.
    Pull(Rc<dyn Fn(&str) -> Vec<InlineObject>>),
    /// Objects that arrive out of band and may describe an older text;
    /// ranges that no longer fit are dropped (see [`Doc::new`]).
    Push(ReadSignal<Vec<InlineObject>>),
}

impl ObjectSource {
    fn compute(&self, text: &str) -> Vec<InlineObject> {
        match self {
            ObjectSource::None => Vec::new(),
            ObjectSource::Pull(f) => f(text),
            ObjectSource::Push(s) => s.get(),
        }
    }
}

/// The scene payload. Single-take slots, as every SDK payload: the scene
/// hands the handler an `Rc`.
pub struct RichTextEditorPrim {
    pub(crate) value: Signal<String>,
    pub(crate) objects: ObjectSource,
    pub(crate) on_change: Rc<dyn Fn(String)>,
    pub(crate) on_key_down: Option<KeyDownHandler>,
    pub(crate) on_selection_change: Option<Rc<dyn Fn(Range<usize>)>>,
    pub(crate) on_object_press: Option<Rc<dyn Fn(Range<usize>)>>,
    pub(crate) placeholder: Option<String>,
    pub(crate) min_rows: Option<u32>,
    pub(crate) style: RefCell<Option<StyleProp>>,
    pub(crate) ref_fill: RefCell<Option<Box<dyn FnOnce(TextAreaHandle)>>>,
    pub(crate) history_fill: RefCell<Option<Box<dyn FnOnce(History)>>>,
}

/// Author-side builder returned by [`rich_text_editor`].
pub struct RichTextEditorBuilder {
    value: Signal<String>,
    objects: ObjectSource,
    on_change: Rc<dyn Fn(String)>,
    on_key_down: Option<KeyDownHandler>,
    on_selection_change: Option<Rc<dyn Fn(Range<usize>)>>,
    on_object_press: Option<Rc<dyn Fn(Range<usize>)>>,
    placeholder: Option<String>,
    min_rows: Option<u32>,
    style: Option<StyleProp>,
    ref_fill: Option<Box<dyn FnOnce(TextAreaHandle)>>,
    history_fill: Option<Box<dyn FnOnce(History)>>,
}

/// An editor over `value`, the controlled source of truth; `on_change`
/// reports each edit as the new source text.
pub fn rich_text_editor(value: Signal<String>, on_change: impl Fn(String) + 'static) -> RichTextEditorBuilder {
    RichTextEditorBuilder {
        value,
        objects: ObjectSource::None,
        on_change: Rc::new(on_change),
        on_key_down: None,
        on_selection_change: None,
        on_object_press: None,
        placeholder: None,
        min_rows: None,
        style: None,
        ref_fill: None,
        history_fill: None,
    }
}

impl RichTextEditorBuilder {
    /// Which ranges of the text are objects, computed from the text the
    /// editor is about to show.
    pub fn objects(mut self, f: impl Fn(&str) -> Vec<InlineObject> + 'static) -> Self {
        self.objects = ObjectSource::Pull(Rc::new(f));
        self
    }

    /// Objects from a signal, for a producer that runs out of band. Ranges
    /// that no longer fit the text show as plain text until it catches up.
    pub fn objects_signal(mut self, source: impl Into<ReadSignal<Vec<InlineObject>>>) -> Self {
        self.objects = ObjectSource::Push(source.into());
        self
    }

    /// A chip was pressed (clicked, tapped): its byte range in the text.
    pub fn on_object_press(mut self, f: impl Fn(Range<usize>) + 'static) -> Self {
        self.on_object_press = Some(Rc::new(f));
        self
    }

    /// The caret or selection moved: a byte range into the text.
    pub fn on_selection_change(mut self, f: impl Fn(Range<usize>) + 'static) -> Self {
        self.on_selection_change = Some(Rc::new(f));
        self
    }

    /// Key interception, as on `text_area`: return
    /// `KeyOutcome::PreventDefault` to keep a key (Enter while a menu is
    /// open) out of the text. Its selection offsets are the widget's.
    pub fn on_key_down(mut self, f: impl Fn(&KeyEvent) -> KeyOutcome + 'static) -> Self {
        self.on_key_down = Some(Rc::new(f));
        self
    }

    pub fn placeholder(mut self, text: impl Into<String>) -> Self {
        self.placeholder = Some(text.into());
        self
    }

    /// Keep the editor at least `rows` lines tall.
    pub fn min_rows(mut self, rows: u32) -> Self {
        self.min_rows = Some(rows);
        self
    }

    pub fn with_style(mut self, style: impl IntoStyleProp) -> Self {
        self.style = Some(style.into_style_prop());
        self
    }

    /// Bind the editor's handle into a `Ref` (see the module docs).
    pub fn bind(self, r: runtime_shared::reactive::Ref<TextAreaHandle>) -> Self {
        self.on_handle(move |h| runtime_vocabulary::glue::fill_ref_while_mounted(r, h))
    }

    pub fn on_handle(mut self, fill: impl FnOnce(TextAreaHandle) + 'static) -> Self {
        self.ref_fill = Some(Box::new(fill));
        self
    }

    /// Bind the editor's [`History`] into a `Ref`, for Undo and Redo
    /// buttons of the app's own.
    pub fn bind_history(self, r: runtime_shared::reactive::Ref<History>) -> Self {
        self.on_history(move |h| runtime_vocabulary::glue::fill_ref_while_mounted(r, h))
    }

    /// Receive the editor's [`History`] at mount.
    pub fn on_history(mut self, fill: impl FnOnce(History) + 'static) -> Self {
        self.history_fill = Some(Box::new(fill));
        self
    }
}

impl From<RichTextEditorBuilder> for Element {
    fn from(b: RichTextEditorBuilder) -> Element {
        b.into_element()
    }
}

impl IntoElement for RichTextEditorBuilder {
    fn into_element(self) -> Element {
        item(
            RichTextEditorPrim {
                value: self.value,
                objects: self.objects,
                on_change: self.on_change,
                on_key_down: self.on_key_down,
                on_selection_change: self.on_selection_change,
                on_object_press: self.on_object_press,
                placeholder: self.placeholder,
                min_rows: self.min_rows,
                style: RefCell::new(self.style),
                ref_fill: RefCell::new(self.ref_fill),
                history_fill: RefCell::new(self.history_fill),
            },
            Vec::new(),
        )
    }
}

/// Install the editor's mount handler. Pass it at boot, like every SDK's
/// `register`. Each backend with a native rich text view gets its own
/// handler; any other host gets the text-area handler, which shows each
/// object as its U+FFFC character (the host-mock tests run on it).
pub fn register<H>(registry: &mut Registry<H>)
where
    H: StyleServices + TextInputOps + 'static,
{
    #[cfg(target_arch = "wasm32")]
    {
        let any: &mut dyn std::any::Any = registry;
        if let Some(reg) = any.downcast_mut::<Registry<backend_web::WebBackend>>() {
            reg.register::<RichTextEditorPrim, _>(web::mount);
            return;
        }
    }
    #[cfg(all(target_os = "macos", not(target_arch = "wasm32")))]
    {
        let any: &mut dyn std::any::Any = registry;
        if let Some(reg) = any.downcast_mut::<Registry<backend_macos::MacosBackend>>() {
            reg.register::<RichTextEditorPrim, _>(mount_on_text_area::<backend_macos::MacosBackend, macos::MacosChips>);
            return;
        }
    }
    #[cfg(all(target_os = "ios", not(target_arch = "wasm32")))]
    {
        let any: &mut dyn std::any::Any = registry;
        if let Some(reg) = any.downcast_mut::<Registry<backend_ios::IosBackend>>() {
            reg.register::<RichTextEditorPrim, _>(mount_on_text_area::<backend_ios::IosBackend, ios::IosChips>);
            return;
        }
    }
    #[cfg(all(target_os = "android", not(target_arch = "wasm32")))]
    {
        let any: &mut dyn std::any::Any = registry;
        if let Some(reg) = any.downcast_mut::<Registry<backend_android::AndroidBackend>>() {
            reg.register::<RichTextEditorPrim, _>(mount_on_text_area::<backend_android::AndroidBackend, android::AndroidChips>);
            return;
        }
    }
    #[cfg(all(target_os = "linux", not(target_arch = "wasm32")))]
    {
        let any: &mut dyn std::any::Any = registry;
        if let Some(reg) = any.downcast_mut::<Registry<backend_linux::LinuxBackend>>() {
            reg.register::<RichTextEditorPrim, _>(mount_on_text_area::<backend_linux::LinuxBackend, linux::LinuxChips>);
            return;
        }
    }
    registry.register::<RichTextEditorPrim, _>(mount_on_text_area::<H, NoChips>);
}

/// What a backend adds to its text view to make it this editor: draw the
/// chips into the widget after each render, and route presses and copies
/// to the engine.
pub(crate) trait Chips<H: TextInputOps> {
    /// Draw `doc`'s objects over their U+FFFC characters, which `node`
    /// already holds.
    fn draw(backend: &H, node: &H::Node, doc: &Doc);
    /// Hook presses on chips and copies once, after create.
    fn install(backend: &H, node: &H::Node, engine: std::rc::Weak<Engine>);
}

/// No chips: the U+FFFC characters show as they are.
pub(crate) struct NoChips;
impl<H: TextInputOps> Chips<H> for NoChips {
    fn draw(_: &H, _: &H::Node, _: &Doc) {}
    fn install(_: &H, _: &H::Node, _: std::rc::Weak<Engine>) {}
}

/// The widget for a backend whose `text_area` view can hold attachments:
/// its value is the display text, its handle reads and moves the
/// selection, and `C` draws the chips.
pub(crate) struct TextAreaNative<H: TextInputOps, C> {
    pub(crate) backend: Rc<RefCell<H>>,
    pub(crate) node: H::Node,
    pub(crate) handle: TextAreaHandle,
    pub(crate) chips: std::marker::PhantomData<C>,
}

impl<H: TextInputOps + 'static, C: Chips<H>> NativeEditor for TextAreaNative<H, C> {
    fn render(&self, doc: &Doc, selection: (usize, usize)) {
        let display = doc.display();
        self.backend.borrow_mut().update_text_area_value(&self.node, &display);
        C::draw(&self.backend.borrow(), &self.node, doc);
        self.set_selection(selection.0, selection.1);
    }
    fn selection(&self) -> Option<(usize, usize)> {
        let r = self.handle.selection()?;
        let v = self.handle.value();
        Some((
            runtime_shared::primitives::text_area::byte_to_utf16(&v, r.start),
            runtime_shared::primitives::text_area::byte_to_utf16(&v, r.end),
        ))
    }
    fn set_selection(&self, start: usize, end: usize) {
        let v = self.handle.value();
        let a = runtime_shared::primitives::text_area::utf16_to_byte(&v, start);
        let b = runtime_shared::primitives::text_area::utf16_to_byte(&v, end);
        self.handle.set_selection(a..b);
    }
    fn insert_text(&self, text: &str) {
        self.handle.insert_text(text);
    }
    fn focus(&self) {
        self.handle.focus();
    }
    fn blur(&self) {
        self.handle.blur();
    }
    fn select_all(&self) {
        self.handle.select_all();
    }
    fn caret_rect(&self) -> Option<runtime_shared::primitives::portal::ViewportRect> {
        self.handle.caret_rect()
    }
}

/// Mount the editor on the backend's own `text_area` widget: its focus,
/// keys, IME, autosize and selection calls come with it, and `C` turns it
/// into the rich editor.
pub(crate) fn mount_on_text_area<H, C>(
    cx: &mut MountCx<'_, H>,
    prim: &Rc<RichTextEditorPrim>,
    _children: Vec<Element>,
) -> H::Node
where
    H: StyleServices + TextInputOps + 'static,
    C: Chips<H> + 'static,
{
    let backend = cx.backend().clone();
    let initial = prim.value.peek();
    let engine = Engine::new(
        initial.clone(),
        prim.objects.compute(&initial),
        Callbacks {
            on_change: prim.on_change.clone(),
            on_selection_change: prim.on_selection_change.clone(),
            on_object_press: prim.on_object_press.clone(),
        },
    );
    let on_native_change: Rc<dyn Fn(String)> = {
        let e = Rc::downgrade(&engine);
        Rc::new(move |display: String| {
            if let Some(e) = e.upgrade() {
                e.native_changed(&display);
            }
        })
    };
    let node = backend.borrow_mut().create_text_area(
        &engine.display(),
        prim.placeholder.as_deref(),
        true,
        prim.min_rows,
        None,
        on_native_change,
        Some(editor_keys(prim.on_key_down.clone(), Rc::downgrade(&engine))),
        &AccessibilityProps::default(),
    );
    let handle = backend.borrow().make_text_area_handle(&node);
    {
        let e = Rc::downgrade(&engine);
        backend.borrow_mut().set_text_area_selection_listener(
            &node,
            Rc::new(move |a, b| {
                if let Some(e) = e.upgrade() {
                    e.native_selection_changed(a, b);
                }
            }),
        );
    }
    C::draw(&backend.borrow(), &node, &engine.doc());
    C::install(&backend.borrow(), &node, Rc::downgrade(&engine));
    engine.attach(Rc::new(TextAreaNative::<H, C> {
        backend: backend.clone(),
        node: node.clone(),
        handle,
        chips: std::marker::PhantomData,
    }));
    bind_source(&engine, prim);
    fill_history(&engine, prim);
    if let Some(fill) = prim.ref_fill.borrow_mut().take() {
        fill(engine.handle());
    }
    if let Some(style) = prim.style.borrow_mut().take() {
        attach_style(&backend, &node, style);
    }
    node
}

/// The author's key handler, then the editor's own keys:
///
/// - **Undo and redo** (Cmd/Ctrl+Z, Shift+Cmd/Ctrl+Z, Ctrl+Y) go to the
///   editor's history (see `engine::History`) and never to the widget's,
///   which records display edits the editor's redraws invalidate.
/// - **Copy and cut** of a selection that holds a chip put the source the
///   chips stand for on the clipboard (the widget would put each chip's
///   U+FFFC there), so a paste makes the same chips again. A selection of
///   plain text is left to the widget: the text is the same either way.
///
/// The modifier is Command or Control: the key event carries both, and the
/// other one is not an editing shortcut on any platform.
pub(crate) fn editor_keys(author: Option<KeyDownHandler>, engine: std::rc::Weak<Engine>) -> KeyDownHandler {
    Rc::new(move |ev: &KeyEvent| {
        if let Some(a) = &author {
            if a(ev) == KeyOutcome::PreventDefault {
                return KeyOutcome::PreventDefault;
            }
        }
        if !(ev.meta || ev.ctrl) || ev.alt {
            return KeyOutcome::Default;
        }
        let key = ev.key.to_ascii_lowercase();
        let Some(e) = engine.upgrade() else { return KeyOutcome::Default };
        match key.as_str() {
            "z" => {
                if ev.shift {
                    e.redo();
                } else {
                    e.undo();
                }
                KeyOutcome::PreventDefault
            }
            "y" => {
                e.redo();
                KeyOutcome::PreventDefault
            }
            "c" | "x" => {
                let (a, b) = (ev.selection_start.min(ev.selection_end), ev.selection_start.max(ev.selection_end));
                if a == b || !e.doc().placed_objects().any(|(unit, _)| unit >= a && unit < b) {
                    return KeyOutcome::Default;
                }
                let text = e.copy_text(a..b);
                runtime_shared::driver::spawn_detached(async move {
                    let _ = clipboard::set_text(&text).await;
                });
                if key == "x" {
                    e.cut_selection();
                }
                KeyOutcome::PreventDefault
            }
            _ => KeyOutcome::Default,
        }
    })
}

/// The editor's undo history, for an app's own Undo and Redo buttons.
/// `can_undo` and `can_redo` are reactive: read them in a closure and the
/// button follows. Get one with [`RichTextEditorBuilder::on_history`] or
/// [`RichTextEditorBuilder::bind_history`].
///
/// The history is the editor's, in source terms: a step restores the text,
/// its chips and the selection, and reports the text through `on_change`.
/// Typing groups into words; a paste, a cut, a `replace_range` or a deleted
/// chip is a step of its own; a value the app writes is a step too (undo
/// goes back to the text before it). When the app puts a different
/// document in the editor, [`clear`](Self::clear) keeps Undo from bringing
/// back the previous one's text.
#[derive(Clone)]
pub struct History {
    engine: std::rc::Weak<Engine>,
    can_undo: Signal<bool>,
    can_redo: Signal<bool>,
}

impl History {
    /// Go back one step; `false` when there is none.
    pub fn undo(&self) -> bool {
        self.engine.upgrade().is_some_and(|e| e.undo())
    }
    /// Redo the last undone step; `false` when there is none.
    pub fn redo(&self) -> bool {
        self.engine.upgrade().is_some_and(|e| e.redo())
    }
    /// Whether there is a step to undo (tracked).
    pub fn can_undo(&self) -> bool {
        self.can_undo.get()
    }
    /// Whether there is a step to redo (tracked).
    pub fn can_redo(&self) -> bool {
        self.can_redo.get()
    }
    /// Forget every step.
    pub fn clear(&self) {
        if let Some(e) = self.engine.upgrade() {
            e.clear_history();
        }
    }
}

/// Give the author the editor's [`History`], with its two signals kept in
/// step with the engine.
pub(crate) fn fill_history(engine: &Rc<Engine>, prim: &RichTextEditorPrim) {
    let Some(fill) = prim.history_fill.borrow_mut().take() else { return };
    let can_undo = runtime_world::signal(engine.can_undo());
    let can_redo = runtime_world::signal(engine.can_redo());
    engine.set_on_history(Rc::new(move |u, r| {
        if can_undo.peek() != u {
            can_undo.set(u);
        }
        if can_redo.peek() != r {
            can_redo.set(r);
        }
    }));
    fill(History { engine: Rc::downgrade(engine), can_undo, can_redo });
}

/// Keep the engine in step with the app's text and the producer's objects.
/// The effect owns the engine, so the widget's callbacks (which hold it
/// weakly) die with the mount.
pub(crate) fn bind_source(engine: &Rc<Engine>, prim: &Rc<RichTextEditorPrim>) {
    let engine = engine.clone();
    let prim = prim.clone();
    let first = std::cell::Cell::new(true);
    let _ = effect(move || {
        let text = prim.value.get();
        let objects = prim.objects.compute(&text);
        if first.replace(false) {
            return;
        }
        engine.sync(text, objects);
    });
}
