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
//!
//! ## Markdown
//!
//! `.markdown()` makes the value Markdown, edited as it shows: bold looks
//! bold and its `**` are not drawn, `- ` is a bullet, `# ` a heading, `> `
//! a quote bar, a task's `[ ]` a checkbox a press ticks. The value is
//! still the text, byte for byte: an edit changes the bytes it touches,
//! nothing reformats the rest, and Markdown the editor does not style
//! (tables, images, HTML, footnotes) shows and stays as written.
//!
//! ```ignore
//! let notes = signal(String::from("**Due** Friday\n- [ ] draft"));
//! let fmt: Ref<Formatting> = Ref::new();
//! rich_text_editor(notes, move |v| notes.set(v))
//!     .markdown()
//!     .bind_formatting(fmt)
//!     .on_link_request(move |current| open_link_dialog(current))
//! // A toolbar: fmt.with(|f| f.toggle(Mark::Bold)), f.format().bold, …
//! ```
//!
//! Keys: ⌘B / ⌘I / ⇧⌘X / ⌘E toggle bold, italic, strikethrough and code
//! (Ctrl elsewhere); ⌘K asks the app for a link (`on_link_request`). Enter
//! continues a list or quote and ends it on an empty item; Backspace at a
//! block's start removes its bullet, heading or quote level; Tab and
//! Shift+Tab indent list items. Typing `# `, `- `, `1. `, `> ` or `[ ] `
//! at a line's start starts that block, and `**word**` turns bold as its
//! closing `**` is typed. [`Formatting`] is the same set of commands for an
//! app's own toolbar, with the selection's [`Format`].
//!
//! A paste of formatted text (HTML on the clipboard) becomes the Markdown
//! that writes it ([`html::html_to_markdown`]): on the web for every paste,
//! natively for Cmd/Ctrl+V. A paste from an Edit menu or context menu on a
//! native platform skips the keys and inserts the clipboard's plain text.
//!
//! Every backend draws the styles alike, from [`markdown`]'s constants: a
//! heading's size, monospace code on a tint, links in the platform's link
//! color, quiet markup at half opacity.

pub mod doc;
mod engine;
pub mod html;
pub mod markdown;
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
pub use markdown::{Block, Format, Mark, TextStyle};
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
    pub(crate) a11y_label: Option<String>,
    pub(crate) min_rows: Option<u32>,
    pub(crate) style: RefCell<Option<StyleProp>>,
    pub(crate) ref_fill: RefCell<Option<Box<dyn FnOnce(TextAreaHandle)>>>,
    pub(crate) history_fill: RefCell<Option<Box<dyn FnOnce(History)>>>,
    pub(crate) markdown: bool,
    pub(crate) formatting_fill: RefCell<Option<Box<dyn FnOnce(Formatting)>>>,
    pub(crate) on_format: Option<Rc<dyn Fn(Format)>>,
    pub(crate) on_link_request: Option<Rc<dyn Fn(Option<String>)>>,
    pub(crate) max_rows: Option<u32>,
    pub(crate) autofocus: bool,
    pub(crate) on_focus_change: Option<Rc<dyn Fn(bool)>>,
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
    a11y_label: Option<String>,
    min_rows: Option<u32>,
    style: Option<StyleProp>,
    ref_fill: Option<Box<dyn FnOnce(TextAreaHandle)>>,
    history_fill: Option<Box<dyn FnOnce(History)>>,
    markdown: bool,
    formatting_fill: Option<Box<dyn FnOnce(Formatting)>>,
    on_format: Option<Rc<dyn Fn(Format)>>,
    on_link_request: Option<Rc<dyn Fn(Option<String>)>>,
    max_rows: Option<u32>,
    autofocus: bool,
    on_focus_change: Option<Rc<dyn Fn(bool)>>,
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
        a11y_label: None,
        min_rows: None,
        style: None,
        ref_fill: None,
        history_fill: None,
        markdown: false,
        formatting_fill: None,
        on_format: None,
        on_link_request: None,
        max_rows: None,
        autofocus: false,
        on_focus_change: None,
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

    /// The editor's accessible name: what a screen reader announces on
    /// focus and what a robot finds it by. An editor has no visible label
    /// of its own, so a form gives it the label beside it ("Notes").
    /// `aria-label` on web; the text view's accessibility label natively.
    pub fn a11y_label(mut self, label: impl Into<String>) -> Self {
        self.a11y_label = Some(label.into());
        self
    }

    /// Keep the editor at least `rows` lines tall.
    pub fn min_rows(mut self, rows: u32) -> Self {
        self.min_rows = Some(rows);
        self
    }

    /// Grow with the text up to `rows` lines, then scroll.
    pub fn max_rows(mut self, rows: u32) -> Self {
        self.max_rows = Some(rows);
        self
    }

    /// Take keyboard focus when it mounts.
    pub fn autofocus(mut self) -> Self {
        self.autofocus = true;
        self
    }

    /// The editor gained (`true`) or lost (`false`) keyboard focus.
    pub fn on_focus_change(mut self, f: impl Fn(bool) + 'static) -> Self {
        self.on_focus_change = Some(Rc::new(f));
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

    /// The value is Markdown, edited with its formatting shown and its
    /// markup hidden (see the module docs).
    pub fn markdown(mut self) -> Self {
        self.markdown = true;
        self
    }

    /// Bind the editor's [`Formatting`] commands into a `Ref`, for a
    /// toolbar of the app's own (Markdown mode).
    pub fn bind_formatting(self, r: runtime_shared::reactive::Ref<Formatting>) -> Self {
        self.on_formatting(move |f| runtime_vocabulary::glue::fill_ref_while_mounted(r, f))
    }

    /// Receive the editor's [`Formatting`] at mount.
    pub fn on_formatting(mut self, fill: impl FnOnce(Formatting) + 'static) -> Self {
        self.formatting_fill = Some(Box::new(fill));
        self
    }

    /// The selection's [`Format`] changed (Markdown mode): what a toolbar
    /// shows as on.
    pub fn on_format(mut self, f: impl Fn(Format) + 'static) -> Self {
        self.on_format = Some(Rc::new(f));
        self
    }

    /// ⌘K (Ctrl+K) was pressed: show the app's link UI, given the link
    /// the caret is in, and set the result with [`Formatting::link`].
    /// Without it the key is the platform's.
    pub fn on_link_request(mut self, f: impl Fn(Option<String>) + 'static) -> Self {
        self.on_link_request = Some(Rc::new(f));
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
                a11y_label: self.a11y_label,
                min_rows: self.min_rows,
                style: RefCell::new(self.style),
                ref_fill: RefCell::new(self.ref_fill),
                history_fill: RefCell::new(self.history_fill),
                markdown: self.markdown,
                formatting_fill: RefCell::new(self.formatting_fill),
                on_format: self.on_format,
                on_link_request: self.on_link_request,
                max_rows: self.max_rows,
                autofocus: self.autofocus,
                on_focus_change: self.on_focus_change,
            },
            Vec::new(),
        )
    }
}

/// Install the editor's mount handler. Pass it at boot, like every SDK's
/// `register`. Each backend with a native rich text view gets its own
/// handler; any other host gets the text-area handler, which shows each
/// object as its U+FFFC character and Markdown as its text (the host-mock
/// tests run on it).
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
    /// The widget draws Markdown mode's styles. A backend that cannot shows
    /// the Markdown as text instead: hiding the markup without drawing what
    /// it means would lose it.
    const STYLED: bool = true;
    /// Draw `doc`'s objects over their U+FFFC characters, which `node`
    /// already holds.
    fn draw(backend: &H, node: &H::Node, doc: &Doc);
    /// Hook presses on chips and copies once, after create.
    fn install(backend: &H, node: &H::Node, engine: std::rc::Weak<Engine>);
    /// The HTML on the platform clipboard, if any: a Markdown-mode paste
    /// turns it into Markdown. `None` where the platform cannot read it
    /// synchronously (the paste then inserts the plain text).
    fn clipboard_html(_backend: &H) -> Option<String> {
        None
    }
    /// Report the widget gaining (`true`) and losing keyboard focus. The
    /// default is the backend's text-entry focus notifier, where it covers
    /// a text area; a backend whose notifier is a text field's only
    /// overrides it with its text view's own.
    fn watch_focus(backend: &Rc<RefCell<H>>, node: &H::Node, on_focus: Rc<dyn Fn(bool)>) {
        backend.borrow_mut().set_text_input_focus_handler(node, on_focus);
    }
}

/// No chips: the U+FFFC characters show as they are, and Markdown shows
/// as its text.
pub(crate) struct NoChips;
impl<H: TextInputOps> Chips<H> for NoChips {
    const STYLED: bool = false;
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

/// The editor's share of `text_entry_focused()`, fed by its focus reports
/// before the author's `on_focus_change` hears them — so an app's bare-key
/// shortcuts stand down while the editor is typed in, as they do for a
/// `text_input` or `text_area`. The claim is released when the editor's
/// node leaves (`on_owned_drop`, its own lifetime): a toolkit need not
/// blur an editor it removes, and the app must not go on believing
/// something is being typed into. `dismiss_keyboard()` blurs `engine`'s
/// editor while it holds focus, untracked as a built-in field's.
pub(crate) fn text_entry_focus(
    engine: std::rc::Weak<Engine>,
    then: Option<Rc<dyn Fn(bool)>>,
) -> Rc<dyn Fn(bool)> {
    let entry = Rc::new(runtime_shared::focus::TextEntryFocus::with_blur(Rc::new(move || {
        if let Some(e) = engine.upgrade() {
            runtime_world::untrack(|| e.handle().blur());
        }
    })));
    {
        let entry = entry.clone();
        runtime_world::on_owned_drop(move || entry.release());
    }
    Rc::new(move |focused: bool| {
        entry.set(focused);
        if let Some(then) = then.as_ref() {
            then(focused);
        }
    })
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
    let engine = Engine::with_mode(
        initial.clone(),
        prim.objects.compute(&initial),
        Callbacks {
            on_change: prim.on_change.clone(),
            on_selection_change: prim.on_selection_change.clone(),
            on_object_press: prim.on_object_press.clone(),
        },
        prim.markdown && C::STYLED,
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
        prim.max_rows,
        on_native_change,
        Some(editor_keys(prim.on_key_down.clone(), Rc::downgrade(&engine))),
        &AccessibilityProps { label: prim.a11y_label.clone(), ..Default::default() },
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
    {
        let b = backend.clone();
        engine.set_html_reader(Rc::new(move || C::clipboard_html(&b.borrow())));
    }
    engine.attach(Rc::new(TextAreaNative::<H, C> {
        backend: backend.clone(),
        node: node.clone(),
        handle,
        chips: std::marker::PhantomData,
    }));
    // Always watched: the editor is a text entry (`text_entry_focused`)
    // whether or not the author listens.
    C::watch_focus(&backend, &node, text_entry_focus(Rc::downgrade(&engine), prim.on_focus_change.clone()));
    bind_source(&engine, prim);
    fill_history(&engine, prim);
    fill_formatting(&engine, prim);
    if let Some(style) = prim.style.borrow_mut().take() {
        attach_style(&backend, &node, style);
        // A style sets the text view's font and color over all of its text,
        // which takes Markdown mode's runs (and a chip's look) off it: draw
        // them again over the styled view.
        C::draw(&backend.borrow(), &node, &engine.doc());
    }
    // After the focus notifier, so `on_focus_change(true)` reaches the
    // author; before the handle fill, so an author's own blur wins.
    if prim.autofocus {
        engine.handle().focus();
    }
    if let Some(fill) = prim.ref_fill.borrow_mut().take() {
        fill(engine.handle());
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
/// - **Markdown** ([`RichTextEditorBuilder::markdown`]): Cmd/Ctrl+B, I,
///   Shift+X and E toggle bold, italic, strikethrough and code; Cmd/Ctrl+K
///   asks the app for a link. Enter, Backspace and Tab act on lists,
///   quotes and headings (see `markdown::enter` and friends) and fall
///   through to the widget anywhere else.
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
        let Some(e) = engine.upgrade() else { return KeyOutcome::Default };
        let handled = |done: bool| if done { KeyOutcome::PreventDefault } else { KeyOutcome::Default };
        if !(ev.meta || ev.ctrl || ev.alt) && e.is_markdown() {
            return match ev.key.as_str() {
                "Enter" if !ev.shift => handled(e.enter()),
                "Backspace" if !ev.shift => handled(e.backspace()),
                "Tab" => handled(e.indent(!ev.shift)),
                _ => KeyOutcome::Default,
            };
        }
        if !(ev.meta || ev.ctrl) || ev.alt {
            return KeyOutcome::Default;
        }
        let key = ev.key.to_ascii_lowercase();
        if e.is_markdown() {
            let mark = match (key.as_str(), ev.shift) {
                ("b", false) => Some(Mark::Bold),
                ("i", false) => Some(Mark::Italic),
                ("x", true) => Some(Mark::Strike),
                ("e", false) => Some(Mark::Code),
                _ => None,
            };
            if let Some(mark) = mark {
                e.toggle_mark(mark);
                return KeyOutcome::PreventDefault;
            }
            if key == "k" && !ev.shift {
                return handled(e.request_link());
            }
            if key == "v" && !ev.shift {
                return handled(e.paste_html());
            }
        }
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
                // Markdown copies its source whenever the selection holds
                // any markup; plain text only when it holds a chip.
                let source = e.copy_text(a..b);
                let same = String::from_utf16_lossy(&e.doc().display_units()[a.min(b)..b.min(e.doc().display_units().len())]) == source;
                if a == b || same {
                    return KeyOutcome::Default;
                }
                let text = source;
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

/// The editor's formatting commands, for an app's own toolbar (Markdown
/// mode). Each acts on the selection the way its key does, as one undo
/// step; [`format`](Self::format) is the selection's formatting, tracked,
/// so a button reading it follows the caret. Get one with
/// [`RichTextEditorBuilder::on_formatting`] or
/// [`RichTextEditorBuilder::bind_formatting`].
#[derive(Clone)]
pub struct Formatting {
    engine: std::rc::Weak<Engine>,
    format: Signal<Format>,
}

impl Formatting {
    /// Turn `mark` on or off over the selection. At a caret with the mark
    /// off, the next typing has it.
    pub fn toggle(&self, mark: Mark) {
        if let Some(e) = self.engine.upgrade() {
            e.toggle_mark(mark);
        }
    }
    /// Give the selected lines `block`; the block they already have turns
    /// them back into paragraphs.
    pub fn set_block(&self, block: Block) {
        if let Some(e) = self.engine.upgrade() {
            e.set_block(block);
        }
    }
    /// Link the selection to `url` (with a caret: insert the URL as its own
    /// link), or change the link the caret is in. `None` removes that link
    /// and keeps its text.
    pub fn link(&self, url: Option<&str>) {
        if let Some(e) = self.engine.upgrade() {
            e.set_link(url);
        }
    }
    /// Move the selected list items one level in.
    pub fn indent(&self) {
        if let Some(e) = self.engine.upgrade() {
            e.indent(true);
        }
    }
    /// Move the selected list items one level out.
    pub fn outdent(&self) {
        if let Some(e) = self.engine.upgrade() {
            e.indent(false);
        }
    }
    /// Quote the selected lines; when they are all quoted, take one level
    /// of quote away.
    pub fn toggle_quote(&self) {
        if let Some(e) = self.engine.upgrade() {
            e.toggle_quote();
        }
    }
    /// Tick or untick the task the caret is on.
    pub fn toggle_task(&self) {
        if let Some(e) = self.engine.upgrade() {
            e.toggle_task();
        }
    }
    /// The selection's formatting (tracked).
    pub fn format(&self) -> Format {
        self.format.get()
    }
}

/// Give the author the editor's [`Formatting`], and its `on_format`.
pub(crate) fn fill_formatting(engine: &Rc<Engine>, prim: &RichTextEditorPrim) {
    if let Some(cb) = prim.on_link_request.clone() {
        engine.set_on_link_request(cb);
    }
    let fill = prim.formatting_fill.borrow_mut().take();
    let format = fill.as_ref().map(|_| runtime_world::signal(engine.format()));
    let author = prim.on_format.clone();
    if format.is_some() || author.is_some() {
        engine.set_on_format(Rc::new(move |f: Format| {
            if let Some(s) = format {
                if s.peek() != f {
                    s.set(f.clone());
                }
            }
            if let Some(a) = &author {
                a(f);
            }
        }));
    }
    if let (Some(fill), Some(format)) = (fill, format) {
        fill(Formatting { engine: Rc::downgrade(engine), format });
    }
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
