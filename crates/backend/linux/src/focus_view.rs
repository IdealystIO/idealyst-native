//! A focusable `view` (`view(focusable = …)`) on GTK4: focus, keys,
//! `on_text` and its own focus (LumiTask #3034).
//!
//! The view's state is one [`FocusSlot`], kept on the widget as object data
//! and made by the first focus call on it. With it the widget gets:
//!
//! - **Focus.** `set_focusable` makes the widget focusable (a Tab stop). A
//!   capture-phase `GestureClick` grabs focus on a primary press on the view
//!   or anything inside it, without claiming the press, so the child's own
//!   gesture still runs (and a child entry still takes focus for itself).
//!   An `EventControllerFocus`'s `is-focus` drives `on_focus_change`.
//! - **Keys.** A capture-phase `EventControllerKey` on the view. GTK runs
//!   the window's capture controllers first, so the app-level key source
//!   (`app_keys.rs`) steps aside while a focusable view is the focus widget
//!   ([`holds_focus`]) and the view delivers to the app sink itself: its
//!   `on_key_down`, then the app's `on_key` listeners (which hear a key the
//!   view prevented), then, if neither prevented it, the key goes on.
//!   `Propagation::Stop` swallows a prevented key, so Escape never reaches
//!   an overlay's controller and Tab moves no focus. Keys aimed at a child
//!   that holds focus are the child's and pass through untouched.
//! - **Text.** With `on_text` the view owns a `GtkIMMulticontext`, focused
//!   with the view. An unprevented key press is filtered through it
//!   (`filter_keypress`), the way `GtkText` runs the input method: its
//!   `commit` inside a key press with no composition open is `Typed`; after
//!   a composition (a dead key, an input method's conversion) or outside a
//!   key press it is `Ime`. A preedit is held, not drawn (commit-only), and
//!   sets `KeyEvent::composing`. A line break is a key, never text. The
//!   paste chords (Ctrl+V, Ctrl+Shift+V, Shift+Insert) read the clipboard
//!   through the clipboard SDK as `Paste`, or from GTK itself when this
//!   process owns the selection ([`clipboard_text`]).

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk4::glib;
use gtk4::prelude::*;
use runtime_shared::primitives::key::{KeyDownHandler, KeyOutcome, KeyPhase, KeyboardSink};
use runtime_shared::{FocusWithinHandler, KeyUpHandler, TextEvent, TextEventSource, TextHandler};

/// Object-data key the slot is stored under.
const SLOT_KEY: &str = "idealyst-focus-view";

/// A focusable view's state.
#[derive(Default)]
pub(crate) struct FocusSlot {
    focusable: Cell<bool>,
    down: RefCell<Option<KeyDownHandler>>,
    up: RefCell<Option<KeyUpHandler>>,
    text: RefCell<Option<TextHandler>>,
    own_focus: RefCell<Option<FocusWithinHandler>>,
    im: RefCell<Option<gtk4::IMMulticontext>>,
    /// The input method's preedit is not empty.
    preedit: Cell<bool>,
    /// Inside `filter_keypress` for a key press.
    in_press: Cell<bool>,
    /// A composition was open during the current press.
    composed: Cell<bool>,
}

thread_local! {
    /// The installed app-level sink, for a view that holds focus (module
    /// docs). Mirrored by `LinuxBackend::set_keyboard_sink_impl`.
    static APP_SINK: RefCell<Option<KeyboardSink>> = const { RefCell::new(None) };
}

pub(crate) fn set_app_sink(sink: Option<KeyboardSink>) {
    APP_SINK.with(|s| *s.borrow_mut() = sink);
}

fn app_sink() -> Option<KeyboardSink> {
    APP_SINK.with(|s| s.borrow().clone())
}

fn slot(widget: &gtk4::Widget) -> Option<Rc<FocusSlot>> {
    // SAFETY: only this module writes `SLOT_KEY`, always an `Rc<FocusSlot>`.
    unsafe { widget.data::<Rc<FocusSlot>>(SLOT_KEY).map(|p| p.as_ref().clone()) }
}

/// Whether `window`'s focus widget is a focusable view: the app-level key
/// source leaves the key to the view's own controller then.
pub(crate) fn holds_focus(window: &gtk4::Window) -> bool {
    gtk4::prelude::GtkWindowExt::focus(window)
        .and_then(|w| slot(&w))
        .is_some_and(|s| s.focusable.get())
}

/// `widget`'s slot, made (and its controllers attached) on first use.
fn ensure(widget: &gtk4::Widget) -> Rc<FocusSlot> {
    if let Some(s) = slot(widget) {
        return s;
    }
    let s = Rc::new(FocusSlot::default());
    // SAFETY: as in `slot`.
    unsafe { widget.set_data(SLOT_KEY, s.clone()) };

    let keys = gtk4::EventControllerKey::new();
    keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
    let (ks, kw) = (s.clone(), widget.downgrade());
    keys.connect_key_pressed(move |ctrl, keyval, keycode, state| {
        let Some(w) = kw.upgrade() else { return glib::Propagation::Proceed };
        key_pressed(&ks, &w, ctrl.current_event(), keyval, keycode, state)
    });
    let (ks, kw) = (s.clone(), widget.downgrade());
    keys.connect_key_released(move |ctrl, keyval, keycode, state| {
        if let Some(w) = kw.upgrade() {
            key_released(&ks, &w, ctrl.current_event(), keyval, keycode, state);
        }
    });
    widget.add_controller(keys);

    let click = gtk4::GestureClick::new();
    click.set_button(gtk4::gdk::BUTTON_PRIMARY);
    click.set_propagation_phase(gtk4::PropagationPhase::Capture);
    let (cs, cw) = (s.clone(), widget.downgrade());
    click.connect_pressed(move |_, _, _, _| {
        if let Some(w) = cw.upgrade() {
            if cs.focusable.get() && !w.has_focus() {
                w.grab_focus();
            }
        }
    });
    widget.add_controller(click);

    let focus = gtk4::EventControllerFocus::new();
    let (fs, fw) = (s.clone(), widget.downgrade());
    focus.connect_is_focus_notify(move |c| {
        let Some(w) = fw.upgrade() else { return };
        // Teardown also reports a focus loss, after the scope is gone.
        if w.root().is_none() {
            return;
        }
        own_focus_changed(&fs, c.is_focus());
    });
    widget.add_controller(focus);
    s
}

/// `InputOps::set_focusable`.
pub(crate) fn set_focusable(widget: &gtk4::Widget, focusable: bool) {
    let s = ensure(widget);
    s.focusable.set(focusable);
    widget.set_focusable(focusable);
    widget.set_can_focus(true);
    if !focusable && widget.has_focus() {
        if let Some(root) = widget.root() {
            root.set_focus(None::<&gtk4::Widget>);
        }
    }
}

/// `InputOps::install_key_handlers`.
pub(crate) fn set_key_handlers(widget: &gtk4::Widget, down: Option<KeyDownHandler>, up: Option<KeyUpHandler>) {
    let s = ensure(widget);
    *s.down.borrow_mut() = down;
    *s.up.borrow_mut() = up;
}

/// `InputOps::install_text_handler`: the view gets its input method.
pub(crate) fn set_text_handler(widget: &gtk4::Widget, handler: TextHandler) {
    let s = ensure(widget);
    *s.text.borrow_mut() = Some(handler);
    if s.im.borrow().is_some() {
        return;
    }
    let im = gtk4::IMMulticontext::new();
    im.set_client_widget(Some(widget));
    let cs = Rc::downgrade(&s);
    im.connect_commit(move |_, text| {
        if let Some(s) = cs.upgrade() {
            commit(&s, text);
        }
    });
    let ps = Rc::downgrade(&s);
    im.connect_preedit_changed(move |im| {
        if let Some(s) = ps.upgrade() {
            let open = !im.preedit_string().0.is_empty();
            s.preedit.set(open);
            if open {
                s.composed.set(true);
            }
        }
    });
    if widget.has_focus() {
        im.focus_in();
    }
    *s.im.borrow_mut() = Some(im);
}

/// `InputOps::install_own_focus_handler`.
pub(crate) fn set_own_focus_handler(widget: &gtk4::Widget, handler: FocusWithinHandler) {
    *ensure(widget).own_focus.borrow_mut() = Some(handler);
}

/// The view's own focus changed: the input method follows it, and
/// `on_focus_change` hears it on the next main-loop turn (a focus change can
/// happen inside a flush that focuses the view, and the handler runs author
/// code). The vocabulary drops repeats.
fn own_focus_changed(s: &FocusSlot, focused: bool) {
    if let Some(im) = s.im.borrow().as_ref() {
        if focused {
            im.focus_in();
        } else {
            im.focus_out();
            im.reset();
        }
    }
    if !focused {
        s.preedit.set(false);
        s.composed.set(false);
    }
    let handler = s.own_focus.borrow().clone();
    if let Some(h) = handler {
        runtime_shared::schedule_microtask(move || runtime_shared::cycle(|| h(focused)));
    }
}

/// Whether this press is a paste chord: Ctrl+V (with or without Shift, the
/// terminal convention) or Shift+Insert. Alt or Super make it something
/// else.
pub(crate) fn is_paste_chord(keyval: gtk4::gdk::Key, state: gtk4::gdk::ModifierType) -> bool {
    use gtk4::gdk::{Key, ModifierType as M};
    if state.intersects(M::ALT_MASK | M::SUPER_MASK | M::META_MASK) {
        return false;
    }
    let ctrl = state.contains(M::CONTROL_MASK);
    let shift = state.contains(M::SHIFT_MASK);
    let v = keyval.to_lower() == Key::v;
    (ctrl && v) || (shift && !ctrl && (keyval == Key::Insert || keyval == Key::KP_Insert))
}

fn key_pressed(
    s: &FocusSlot,
    w: &gtk4::Widget,
    event: Option<gtk4::gdk::Event>,
    keyval: gtk4::gdk::Key,
    keycode: u32,
    state: gtk4::gdk::ModifierType,
) -> glib::Propagation {
    // A child that holds focus owns its keys.
    if !s.focusable.get() || !w.has_focus() {
        return glib::Propagation::Proceed;
    }
    let ev = crate::app_keys::app_key_event(KeyPhase::Down, keyval, keycode, state);
    let mut view_event = ev.to_key_event();
    view_event.composing = s.preedit.get();
    let down = s.down.borrow().clone();
    let view = down.map_or(KeyOutcome::Default, |h| h(&view_event));
    // The app hears the key whatever the view answered.
    let app = app_sink().map_or(KeyOutcome::Default, |sink| sink.key(&ev));
    if view == KeyOutcome::PreventDefault || app == KeyOutcome::PreventDefault {
        return glib::Propagation::Stop;
    }
    if s.text.borrow().is_none() {
        return glib::Propagation::Proceed;
    }
    if is_paste_chord(keyval, state) {
        paste(s, w);
        return glib::Propagation::Stop;
    }
    let im = s.im.borrow().clone();
    if let (Some(im), Some(event)) = (im, event) {
        s.composed.set(s.preedit.get());
        s.in_press.set(true);
        let used = im.filter_keypress(&event);
        s.in_press.set(false);
        if used {
            return glib::Propagation::Stop;
        }
    }
    glib::Propagation::Proceed
}

fn key_released(
    s: &FocusSlot,
    w: &gtk4::Widget,
    event: Option<gtk4::gdk::Event>,
    keyval: gtk4::gdk::Key,
    keycode: u32,
    state: gtk4::gdk::ModifierType,
) {
    if !s.focusable.get() || !w.has_focus() {
        return;
    }
    let ev = crate::app_keys::app_key_event(KeyPhase::Up, keyval, keycode, state);
    let up = s.up.borrow().clone();
    if let Some(h) = up {
        let _ = h(&ev.to_key_event());
    }
    if let Some(sink) = app_sink() {
        let _ = sink.key(&ev);
    }
    // Input methods track releases too (a held compose key).
    let im = s.im.borrow().clone();
    if let (Some(im), Some(event)) = (im, event) {
        let _ = im.filter_keypress(&event);
    }
}

/// The input method's `commit`.
fn commit(s: &FocusSlot, text: &str) {
    // A line break is the Enter key's, reported at its press.
    let text: String = text.chars().filter(|c| !matches!(c, '\n' | '\r')).collect();
    let source = if s.in_press.get() && !s.composed.get() {
        TextEventSource::Typed
    } else {
        TextEventSource::Ime
    };
    deliver(s, text, source);
}

/// The clipboard's text as `Paste`.
fn paste(s: &FocusSlot, w: &gtk4::Widget) {
    if let Some(text) = clipboard_text(w) {
        deliver(s, text, TextEventSource::Paste);
    }
}

/// The clipboard's text, through the clipboard SDK, unless this process's
/// GTK owns the selection (text copied from a field in this app). GTK
/// serves its selection from the main loop this key press is blocking, so a
/// read through the SDK's own display connection would wait for an answer
/// that can't come (24 s under Xvfb, then nothing). GTK holds that text
/// in-process: read it from its content provider.
fn clipboard_text(w: &gtk4::Widget) -> Option<String> {
    let cb = w.display().clipboard();
    if cb.is_local() {
        return cb.content()?.value(String::static_type()).ok()?.get::<String>().ok();
    }
    clipboard::text_now()
}

fn deliver(s: &FocusSlot, text: String, source: TextEventSource) {
    if text.is_empty() {
        return;
    }
    let handler = s.text.borrow().clone();
    if let Some(h) = handler {
        h(&TextEvent::new(text, source));
    }
}

/// `ViewHandle::focus` for a focusable view (attach-safe through the
/// caller's `pending_focus`).
pub(crate) fn is_focusable(widget: &gtk4::Widget) -> bool {
    slot(widget).is_some_and(|s| s.focusable.get())
}

/// Test seam: the view's input method, to emit `commit` / `preedit-changed`
/// as an input method does.
#[doc(hidden)]
pub fn im_context_of(widget: &gtk4::Widget) -> Option<gtk4::IMMulticontext> {
    slot(widget).and_then(|s| s.im.borrow().clone())
}
