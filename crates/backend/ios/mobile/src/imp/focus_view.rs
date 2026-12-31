//! A focusable `view` (`view(focusable = …)`) on iOS: first responder,
//! hardware keys, `UIKeyInput` text and its own focus (LumiTask #3034).
//!
//! The view is the framework's `IdealystTouchView`; its [`FocusKeys`] ivar
//! stays at its defaults on every view that never asks for any of this.
//!
//! - **Focus.** A focusable view can become first responder; a touch that
//!   begins on it or bubbles up to it makes it first responder, and
//!   `ViewHandle::focus` goes through the shared attach-safe
//!   `pending_focus`. Its first-responder transitions drive
//!   `on_focus_change`. A tap elsewhere on blank space takes focus away
//!   (`callbacks::KeyboardDismissTarget`); one on or in the view does not.
//! - **Keys.** While it is first responder its `pressesBegan:` /
//!   `pressesEnded:` see every hardware press. A press-down runs the view's
//!   `on_key_down`, then the app's `on_key` sink (the app's key responder is
//!   not first responder now, so the view delivers to the sink itself), then
//!   Escape's overlay dismissal ([`swallows`](crate::focus_view_policy::swallows)).
//!   A swallowed press never reaches UIKit, so it types nothing.
//! - **Text.** With `on_text` the view answers `conformsToProtocol:` for
//!   `UIKeyInput`, which is what makes UIKit raise the soft keyboard when it
//!   becomes first responder and send it `insertText:` (a forwarded hardware
//!   press, a soft key, dictation) and `deleteBackward`. A soft keyboard's
//!   delete is reported as a `Backspace` key down with
//!   `KeySource::SoftKeyboard` ([`HeldPresses`](crate::focus_view_policy::HeldPresses)).
//!   The class does not adopt `UIKeyInput` itself: a pressable is the same
//!   class and can hold first responder, and must not raise a keyboard. Plain
//!   `UIKeyInput` has no marked text, so an input method commits straight
//!   through `insertText:` (commit-only). The edit menu's Paste reads the
//!   pasteboard through the clipboard SDK.

use std::cell::{Cell, RefCell};

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::msg_send;
use objc2_foundation::NSObject;
use objc2_ui_kit::UIView;
use runtime_shared::primitives::key::{KeyDownHandler, KeyOutcome, KeyPhase};
use runtime_shared::{FocusWithinHandler, KeyUpHandler, TextEvent, TextEventSource, TextHandler};

use crate::focus_view_policy::{swallows, HeldPresses};
use crate::key_input_policy::PressLedger;

/// A focusable view's state, an ivar of every `IdealystTouchView`.
#[derive(Default)]
pub(crate) struct FocusKeys {
    focusable: Cell<bool>,
    own_focus: RefCell<Option<FocusWithinHandler>>,
    down: RefCell<Option<KeyDownHandler>>,
    up: RefCell<Option<KeyUpHandler>>,
    text: RefCell<Option<TextHandler>>,
    /// Which presses `pressesBegan:` swallowed, so each end goes where its
    /// begin went (UIKit requires it).
    ledger: RefCell<PressLedger>,
    /// Presses forwarded to UIKit and still held.
    held: RefCell<HeldPresses>,
}

impl FocusKeys {
    pub(crate) fn is_focusable(&self) -> bool {
        self.focusable.get()
    }

    /// Whether the view is a text client now.
    pub(crate) fn takes_text(&self) -> bool {
        self.focusable.get() && self.text.borrow().is_some()
    }

    fn has_key_path(&self) -> bool {
        self.focusable.get()
    }
}

/// What every `IdealystTouchView` gives this module.
pub(crate) trait FocusHost {
    fn focus_keys(&self) -> &FocusKeys;
    fn as_view(&self) -> &UIView;
}

fn is_first_responder(view: &UIView) -> bool {
    unsafe { msg_send![view, isFirstResponder] }
}

pub(crate) fn set_focusable(host: &impl FocusHost, focusable: bool) {
    host.focus_keys().focusable.set(focusable);
    if !focusable && is_first_responder(host.as_view()) {
        let _: bool = unsafe { msg_send![host.as_view(), resignFirstResponder] };
    }
}

pub(crate) fn set_key_handlers(host: &impl FocusHost, down: Option<KeyDownHandler>, up: Option<KeyUpHandler>) {
    *host.focus_keys().down.borrow_mut() = down;
    *host.focus_keys().up.borrow_mut() = up;
}

pub(crate) fn set_text_handler(host: &impl FocusHost, handler: TextHandler) {
    *host.focus_keys().text.borrow_mut() = Some(handler);
    // A text client that already holds focus needs its keyboard now.
    if is_first_responder(host.as_view()) {
        let _: () = unsafe { msg_send![host.as_view(), reloadInputViews] };
    }
}

pub(crate) fn set_own_focus_handler(host: &impl FocusHost, handler: FocusWithinHandler) {
    *host.focus_keys().own_focus.borrow_mut() = Some(handler);
}

/// `ViewHandle::focus`: first responder now, or once the view has a window.
pub(crate) fn focus(host: &impl FocusHost) {
    if host.focus_keys().is_focusable() {
        crate::imp::pending_focus::request_focus(host.as_view());
    }
}

/// `ViewHandle::blur`: cancel a pending focus and resign.
pub(crate) fn blur(host: &impl FocusHost) {
    crate::imp::pending_focus::cancel(host.as_view());
    if is_first_responder(host.as_view()) {
        let _: bool = unsafe { msg_send![host.as_view(), resignFirstResponder] };
    }
}

/// A touch began on or bubbled up to the view: a focusable one takes focus.
pub(crate) fn touch_focuses(host: &impl FocusHost) {
    if host.focus_keys().is_focusable() && !is_first_responder(host.as_view()) {
        let _: bool = unsafe { msg_send![host.as_view(), becomeFirstResponder] };
    }
}

/// Report the view's own focus on the next main-queue turn: a
/// first-responder change can happen inside a flush that focuses the view,
/// and the handler runs author code. The vocabulary drops repeats.
pub(crate) fn report_own_focus(host: &impl FocusHost, focused: bool) {
    if !focused {
        host.focus_keys().held.borrow_mut().clear();
        host.focus_keys().ledger.borrow_mut().clear();
    }
    let handler = host.focus_keys().own_focus.borrow().clone();
    if let Some(h) = handler {
        runtime_shared::schedule_microtask(move || runtime_shared::cycle(|| h(focused)));
    }
}

/// `pressesBegan:` on a focusable view: the presses to forward to UIKit,
/// `None` for none. A view that isn't focusable forwards everything.
pub(crate) unsafe fn presses_began(host: &impl FocusHost, presses: *mut NSObject) -> Option<Retained<NSObject>> {
    let keys = host.focus_keys();
    let all = crate::imp::keyboard::presses_of(presses);
    if !keys.has_key_path() {
        return crate::imp::keyboard::forward_set(presses, &all, &all);
    }
    let mut keep = Vec::with_capacity(all.len());
    for &press in &all {
        let swallow = match crate::imp::keyboard::app_key_event_from_press(press, KeyPhase::Down) {
            Some(ev) => {
                let down = keys.down.borrow().clone();
                let view = match down {
                    Some(h) => h(&ev.to_key_event()),
                    None => KeyOutcome::Default,
                };
                swallows(
                    view,
                    || match crate::imp::keyboard::app_sink() {
                        Some(sink) => sink.key(&ev),
                        None => KeyOutcome::Default,
                    },
                    || ev.key == "Escape" && crate::imp::keyboard::escape_dismiss(),
                )
            }
            None => false,
        };
        if keys.ledger.borrow_mut().began(press as usize, swallow) {
            keys.held.borrow_mut().forwarded(press as usize);
            keep.push(press);
        }
    }
    crate::imp::keyboard::forward_set(presses, &all, &keep)
}

/// `pressesEnded:` / `pressesCancelled:`: an `on_key_up` and an app-level
/// `Up` for each keyed press; forward exactly the presses whose begin was.
pub(crate) unsafe fn presses_ended(host: &impl FocusHost, presses: *mut NSObject) -> Option<Retained<NSObject>> {
    let keys = host.focus_keys();
    let all = crate::imp::keyboard::presses_of(presses);
    if !keys.has_key_path() {
        return crate::imp::keyboard::forward_set(presses, &all, &all);
    }
    let mut keep = Vec::with_capacity(all.len());
    for &press in &all {
        if let Some(ev) = crate::imp::keyboard::app_key_event_from_press(press, KeyPhase::Up) {
            let up = keys.up.borrow().clone();
            if let Some(h) = up {
                let _ = h(&ev.to_key_event());
            }
            if let Some(sink) = crate::imp::keyboard::app_sink() {
                let _ = sink.key(&ev);
            }
        }
        keys.held.borrow_mut().ended(press as usize);
        if keys.ledger.borrow_mut().ended(press as usize) {
            keep.push(press);
        }
    }
    crate::imp::keyboard::forward_set(presses, &all, &keep)
}

/// `insertText:`: a forwarded hardware press, a soft key or dictation.
/// UIKit doesn't say which, and none is an input method's composition
/// (plain `UIKeyInput` has none), so all are `Typed`. A newline is Enter,
/// a key, never text: the soft keyboard's return arrives here as `"\n"`,
/// and is reported as an `Enter` key down instead.
pub(crate) fn insert_text(host: &impl FocusHost, text: String) {
    let keys = host.focus_keys();
    if !keys.takes_text() || text.is_empty() {
        return;
    }
    if text == "\n" {
        // A hardware Enter was reported at its press; the soft return has
        // no press.
        if keys.held.borrow().none_held() {
            let down = keys.down.borrow().clone();
            if let Some(h) = down {
                let _ = h(&runtime_shared::primitives::key::KeyEvent {
                    key: "Enter".into(),
                    source: runtime_shared::primitives::key::KeySource::SoftKeyboard,
                    ..Default::default()
                });
            }
        }
        return;
    }
    deliver(host, text, TextEventSource::Typed);
}

/// `deleteBackward`: the soft keyboard's delete becomes a `Backspace` key
/// down; a hardware Backspace was reported at its press.
pub(crate) fn delete_backward(host: &impl FocusHost) {
    let keys = host.focus_keys();
    if !keys.takes_text() {
        return;
    }
    let soft = keys.held.borrow().soft_backspace();
    if let Some(ev) = soft {
        let down = keys.down.borrow().clone();
        if let Some(h) = down {
            let _ = h(&ev);
        }
    }
}

/// `canPerformAction:withSender:` for `paste:` on a text-taking view.
pub(crate) fn offers_paste(host: &impl FocusHost) -> bool {
    host.focus_keys().takes_text() && clipboard::has_text()
}

/// `paste:`: the pasteboard's text, read inside the user's Paste (so iOS
/// shows no "Allow Paste" prompt).
pub(crate) fn paste(host: &impl FocusHost) {
    if !host.focus_keys().takes_text() {
        return;
    }
    if let Some(text) = clipboard::text_now() {
        deliver(host, text, TextEventSource::Paste);
    }
}

fn deliver(host: &impl FocusHost, text: String, source: TextEventSource) {
    if text.is_empty() {
        return;
    }
    let handler = host.focus_keys().text.borrow().clone();
    if let Some(h) = handler {
        h(&TextEvent::new(text, source));
    }
}

/// `UIKeyInput`'s protocol object, for `conformsToProtocol:`.
pub(crate) fn is_key_input_protocol(protocol: *mut AnyObject) -> bool {
    !protocol.is_null()
        && objc2::runtime::AnyProtocol::get("UIKeyInput")
            .is_some_and(|p| std::ptr::eq(p as *const _ as *const AnyObject, protocol as *const AnyObject))
}
