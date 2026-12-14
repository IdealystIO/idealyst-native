//! A focusable `view` (`view(focusable = …)`): keyboard focus, keys, text
//! and its own focus on the macOS backend (LumiTask #3034).
//!
//! The view is the framework's `IdealystFlippedView`; everything here hangs
//! off its [`FocusKeys`] ivar, which stays at its defaults on the many views
//! that never ask for any of it.
//!
//! - **Focus.** A focusable view accepts first responder, is always a tab
//!   stop in the window's key-view loop (a text client, not a button, so not
//!   gated on Full Keyboard Access), and a primary press on it or inside it
//!   makes it first responder. `ViewHandle::focus` goes through the shared
//!   attach-safe `pending_focus`. Its first-responder transitions drive
//!   `on_focus_change`.
//! - **Keys.** The backend's one key monitor (`imp::keyboard`) runs the
//!   view's `on_key_down` / `on_key_up` while it is first responder
//!   ([`view_prevents`]), before the app-level sinks, in the place a field's
//!   `on_key_down` runs. A prevented key is swallowed, so neither Escape's
//!   overlay dismissal nor the view's own `keyDown:` sees it. AppKit gives
//!   separate local monitors no defined order, which is why this is not a
//!   monitor of its own.
//! - **Text.** With `on_text` the view is an `NSTextInputClient`: an
//!   unprevented key reaches its `keyDown:`, which calls
//!   `interpretKeyEvents:`, the way AppKit runs the input method. A plain
//!   character comes back as `insertText:` (`Typed`); an input method's
//!   composition comes back as `setMarkedText:` and is held, not drawn, until
//!   its `insertText:` (`Ime`). Text inserted outside a key press (the
//!   character viewer, dictation) is `Ime` too: AppKit does not say which
//!   it was. The Edit menu's Paste reaches the view's `paste:` and reads the
//!   pasteboard through the clipboard SDK (`clipboard::text_now`).
//!   Without `on_text` the view has no input context at all
//!   (`inputContext` answers nil), so a keys-only view never activates an
//!   input method.

use std::cell::{Cell, RefCell};

use objc2::runtime::AnyObject;
use objc2::{class, msg_send};
use objc2_app_kit::NSView;
use runtime_shared::primitives::key::{AppKeyEvent, KeyDownHandler, KeyEvent, KeyOutcome, KeySource};
use runtime_shared::{FocusWithinHandler, KeyUpHandler, TextEvent, TextEventSource, TextHandler};

use super::view::FlippedView;

/// A focusable view's state, an ivar of every `FlippedView`.
#[derive(Default)]
pub struct FocusKeys {
    focusable: Cell<bool>,
    own_focus: RefCell<Option<FocusWithinHandler>>,
    down: RefCell<Option<KeyDownHandler>>,
    up: RefCell<Option<KeyUpHandler>>,
    text: RefCell<Option<TextHandler>>,
    /// The input method's open composition; empty when there is none. It
    /// is never drawn (commit-only text): it is what `markedRange` and
    /// `hasMarkedText` answer from, so AppKit keeps routing the next keys
    /// to the input method until it commits or cancels.
    marked: RefCell<String>,
    /// True inside `keyDown:`'s `interpretKeyEvents:`, so an `insertText:`
    /// there is a typed character rather than inserted from elsewhere.
    interpreting: Cell<bool>,
}

impl FocusKeys {
    pub(crate) fn is_focusable(&self) -> bool {
        self.focusable.get()
    }

    pub(crate) fn has_text(&self) -> bool {
        self.text.borrow().is_some()
    }

    pub(crate) fn has_marked_text(&self) -> bool {
        !self.marked.borrow().is_empty()
    }

    pub(crate) fn marked_len_utf16(&self) -> usize {
        self.marked.borrow().encode_utf16().count()
    }
}

/// `node`'s view as a `FlippedView`, when it is one.
pub(crate) fn flipped(view: &NSView) -> Option<&FlippedView> {
    let is_flipped: bool = unsafe { msg_send![view, isKindOfClass: class!(IdealystFlippedView)] };
    // SAFETY: dynamic class confirmed `IdealystFlippedView`.
    is_flipped.then(|| unsafe { &*(view as *const NSView as *const FlippedView) })
}

pub(crate) fn set_focusable(view: &FlippedView, focusable: bool) {
    view.focus_keys().focusable.set(focusable);
    if !focusable && super::view::holds_keyboard_focus(view) {
        resign(view);
    }
}

pub(crate) fn set_key_handlers(view: &FlippedView, down: Option<KeyDownHandler>, up: Option<KeyUpHandler>) {
    let keys = view.focus_keys();
    *keys.down.borrow_mut() = down;
    *keys.up.borrow_mut() = up;
    super::keyboard::ensure_key_monitor();
}

pub(crate) fn set_text_handler(view: &FlippedView, handler: TextHandler) {
    *view.focus_keys().text.borrow_mut() = Some(handler);
}

pub(crate) fn set_own_focus_handler(view: &FlippedView, handler: FocusWithinHandler) {
    *view.focus_keys().own_focus.borrow_mut() = Some(handler);
}

/// `ViewHandle::focus`: first responder now, or once the view has a window.
/// A view that isn't focusable is left alone.
pub(crate) fn focus(view: &FlippedView) {
    if view.focus_keys().is_focusable() {
        super::pending_focus::request_focus(view);
    }
}

/// `ViewHandle::blur`: cancel a pending focus, and give up first responder.
pub(crate) fn blur(view: &FlippedView) {
    super::pending_focus::cancel(view);
    if super::view::holds_keyboard_focus(view) {
        resign(view);
    }
}

fn resign(view: &NSView) {
    unsafe {
        let window: *mut AnyObject = msg_send![view, window];
        if !window.is_null() {
            let nil: *mut AnyObject = std::ptr::null_mut();
            let _: bool = msg_send![window, makeFirstResponder: nil];
        }
    }
}

/// A primary press on or inside a focusable view: make it first responder,
/// unless it is already. Returns whether it is now.
pub(crate) fn press_focuses(view: &FlippedView) -> bool {
    if !view.focus_keys().is_focusable() {
        return false;
    }
    if super::view::holds_keyboard_focus(view) {
        return true;
    }
    unsafe {
        let window: *mut AnyObject = msg_send![view, window];
        !window.is_null() && {
            let ok: bool = msg_send![window, makeFirstResponder: view];
            ok
        }
    }
}

/// Report the view's own focus to `on_focus_change` on a clean turn:
/// first-responder changes happen inside AppKit calls the backend may be
/// borrowed around (a `makeFirstResponder:` from an insert), the trap
/// `report_focus_within` defers for too. The vocabulary drops repeats.
pub(crate) fn report_own_focus(view: &FlippedView, focused: bool) {
    let handler = view.focus_keys().own_focus.borrow().clone();
    if let Some(h) = handler {
        runtime_shared::after_ms_detached(0, move || runtime_shared::cycle(|| h(focused)));
    }
}

/// The key monitor's step for a focusable view: when `window`'s first
/// responder is one with a handler for this phase, run it; `true` when it
/// prevented the key (the event must be swallowed).
pub(crate) unsafe fn view_prevents(window: *mut AnyObject, ev: &AppKeyEvent, key_down: bool) -> bool {
    if window.is_null() {
        return false;
    }
    let responder: *mut AnyObject = msg_send![window, firstResponder];
    if responder.is_null() {
        return false;
    }
    let Some(view) = flipped(&*(responder as *const NSView)) else { return false };
    let keys = view.focus_keys();
    if !keys.is_focusable() {
        return false;
    }
    let handler = if key_down { keys.down.borrow().clone() } else { keys.up.borrow().clone() };
    let Some(handler) = handler else { return false };
    let key_event = KeyEvent {
        key: ev.key.clone(),
        shift: ev.shift,
        ctrl: ev.ctrl,
        alt: ev.alt,
        meta: ev.meta,
        selection_start: 0,
        selection_end: 0,
        // The monitor runs before the input context sees the key, so an
        // open composition means this key goes to the input method.
        composing: keys.has_marked_text(),
        source: KeySource::Keyboard,
    };
    handler(&key_event) == KeyOutcome::PreventDefault
}

/// `keyDown:` on a focusable view with `on_text`: what AppKit should do
/// with a key no handler prevented. `true` when it was handed to the input
/// context; `false` leaves it to the default responder path (Tab's key-view
/// loop, a Command shortcut's menu, the beep).
pub(crate) fn interpret_key(view: &FlippedView, event: *mut AnyObject) -> bool {
    const KEY_TAB: u16 = 48;
    const FLAG_COMMAND: usize = 1 << 20;
    let keys = view.focus_keys();
    if !keys.is_focusable() || !keys.has_text() {
        return false;
    }
    let (key_code, flags): (u16, usize) = unsafe { (msg_send![event, keyCode], msg_send![event, modifierFlags]) };
    // An open composition takes every key (Tab and Enter confirm it).
    if !keys.has_marked_text() && (key_code == KEY_TAB || flags & FLAG_COMMAND != 0) {
        return false;
    }
    keys.interpreting.set(true);
    unsafe {
        let events: *mut AnyObject = msg_send![class!(NSArray), arrayWithObject: event];
        let _: () = msg_send![view, interpretKeyEvents: events];
    }
    keys.interpreting.set(false);
    true
}

/// The text an `insertText:` / `setMarkedText:` argument holds: an
/// `NSString` or an `NSAttributedString`.
pub(crate) unsafe fn string_of(obj: *mut AnyObject) -> String {
    if obj.is_null() {
        return String::new();
    }
    let is_attributed: bool = msg_send![obj, isKindOfClass: class!(NSAttributedString)];
    let s: *mut AnyObject = if is_attributed { msg_send![obj, string] } else { obj };
    if s.is_null() {
        return String::new();
    }
    let utf8: *const std::os::raw::c_char = msg_send![s, UTF8String];
    if utf8.is_null() {
        return String::new();
    }
    std::ffi::CStr::from_ptr(utf8).to_string_lossy().into_owned()
}

/// `insertText:replacementRange:`: deliver `text` to `on_text`. Inserted
/// while a composition was open, or outside a key press, it is the input
/// method's (`Ime`); otherwise a typed character.
pub(crate) fn insert_text(view: &FlippedView, text: String) {
    let keys = view.focus_keys();
    let composed = !std::mem::take(&mut *keys.marked.borrow_mut()).is_empty();
    let source = if composed || !keys.interpreting.get() { TextEventSource::Ime } else { TextEventSource::Typed };
    deliver(view, text, source);
}

/// `setMarkedText:…`: hold the composition (an empty one ends it).
pub(crate) fn set_marked(view: &FlippedView, text: String) {
    *view.focus_keys().marked.borrow_mut() = text;
}

/// `unmarkText`: the input method accepted its composition as it stands.
pub(crate) fn unmark(view: &FlippedView) {
    let text = std::mem::take(&mut *view.focus_keys().marked.borrow_mut());
    deliver(view, text, TextEventSource::Ime);
}

/// `paste:` from the Edit menu (or ⌘V through it).
pub(crate) fn paste(view: &FlippedView) {
    if let Some(text) = clipboard::text_now() {
        deliver(view, text, TextEventSource::Paste);
    }
}

fn deliver(view: &FlippedView, text: String, source: TextEventSource) {
    if text.is_empty() {
        return;
    }
    let handler = view.focus_keys().text.borrow().clone();
    if let Some(h) = handler {
        h(&TextEvent::new(text, source));
    }
}
