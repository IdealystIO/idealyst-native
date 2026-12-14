//! A focusable `view` (`view(focusable = …)`) on Android: focus, keys,
//! `on_text` and its own focus (LumiTask #3034).
//!
//! Every `view` is a `RustView` (Kotlin; its docs cover the Android side:
//! focus on a press, `dispatchKeyEvent`, the `TYPE_NULL` input connection).
//! The first focus call on a view leaks one [`FocusSlot`] and hands its
//! pointer to the view; the JNI exports in `jni_exports.rs` deref it. Leaked
//! like the other per-view JNI callbacks (`callbacks::leak`): the input
//! dispatcher can reach a detached view after its scope dropped, and the
//! handlers are scope-guarded by the vocabulary, so a late event is inert.
//!
//! Key order, swallowing and which keys are text are the host-tested
//! `focus_view_policy`. Paste reads the clipboard through the clipboard SDK.
//!
//! A staged Kotlin runtime without `RustView` (CLI not reinstalled) makes a
//! view a plain `FrameLayout`; the method lookups fail, the pending
//! exception is cleared, and the view stays an unfocusable plain view.

use std::cell::{Cell, RefCell};

use jni::objects::{GlobalRef, JValue};
use jni::JNIEnv;
use runtime_shared::primitives::key::{KeyDownHandler, KeyOutcome, KeySource};
use runtime_shared::{FocusWithinHandler, KeyUpHandler, TextEvent, TextEventSource, TextHandler};

use crate::focus_view_policy::{plan_down, DownKey, DownPlan, SwallowedKeys};
use crate::imp::callbacks::leak;
use crate::imp::with_env;

/// What `RustView`'s natives deref.
#[derive(Default)]
pub(crate) struct FocusSlot {
    down: RefCell<Option<KeyDownHandler>>,
    up: RefCell<Option<KeyUpHandler>>,
    text: RefCell<Option<TextHandler>>,
    own_focus: RefCell<Option<FocusWithinHandler>>,
    swallowed: RefCell<SwallowedKeys>,
    /// A dead key's accent, held for the next character.
    dead: Cell<Option<u32>>,
}

/// `node`'s slot, made on first use. `None` when `node` isn't a `RustView`.
fn slot_of(env: &mut JNIEnv, node: &GlobalRef) -> Option<&'static FocusSlot> {
    let ptr = match env.call_method(node.as_obj(), "getFocusPtr", "()J", &[]).and_then(|v| v.j()) {
        Ok(p) => p,
        Err(_) => {
            let _ = env.exception_clear();
            return None;
        }
    };
    if ptr != 0 {
        // SAFETY: a pointer `RustView` holds came from `leak(FocusSlot)`
        // below and is never freed.
        return Some(unsafe { &*(ptr as *const FocusSlot) });
    }
    let ptr = leak(FocusSlot::default());
    if env.call_method(node.as_obj(), "setFocusPtr", "(J)V", &[JValue::Long(ptr)]).is_err() {
        let _ = env.exception_clear();
        // SAFETY: just leaked, never handed out.
        unsafe { drop(Box::from_raw(ptr as *mut FocusSlot)) };
        return None;
    }
    // SAFETY: as above; the view now holds it for good.
    Some(unsafe { &*(ptr as *const FocusSlot) })
}

fn call_void(env: &mut JNIEnv, node: &GlobalRef, name: &str, on: bool) {
    if env.call_method(node.as_obj(), name, "(Z)V", &[JValue::Bool(on.into())]).is_err() {
        let _ = env.exception_clear();
    }
}

/// `InputOps::set_focusable`.
pub(crate) fn set_focusable(node: &GlobalRef, focusable: bool) {
    with_env(|env| {
        if slot_of(env, node).is_some() {
            call_void(env, node, "setFocusTarget", focusable);
        }
    });
}

/// `InputOps::install_key_handlers`.
pub(crate) fn set_key_handlers(node: &GlobalRef, down: Option<KeyDownHandler>, up: Option<KeyUpHandler>) {
    with_env(|env| {
        if let Some(slot) = slot_of(env, node) {
            *slot.down.borrow_mut() = down;
            *slot.up.borrow_mut() = up;
        }
    });
}

/// `InputOps::install_text_handler`: the view becomes a text editor to the
/// input method.
pub(crate) fn set_text_handler(node: &GlobalRef, handler: TextHandler) {
    with_env(|env| {
        if let Some(slot) = slot_of(env, node) {
            *slot.text.borrow_mut() = Some(handler);
            call_void(env, node, "setTakesText", true);
        }
    });
}

/// `InputOps::install_own_focus_handler`.
pub(crate) fn set_own_focus_handler(node: &GlobalRef, handler: FocusWithinHandler) {
    with_env(|env| {
        if let Some(slot) = slot_of(env, node) {
            *slot.own_focus.borrow_mut() = Some(handler);
        }
    });
}

/// `ViewHandle::focus`: now, or once the view is attached. A view that
/// isn't focusable refuses `requestFocus` by itself.
pub(crate) fn focus(node: &GlobalRef) {
    crate::imp::pending_focus::request_focus(node, crate::imp::primitives::text_input::focus_edit_text);
}

/// `ViewHandle::blur`: cancel a pending focus and drop focus.
pub(crate) fn blur(node: &GlobalRef) {
    crate::imp::pending_focus::cancel(node);
    crate::imp::primitives::text_input::blur_edit_text(node);
}

/// `RustView.nativeFocusChanged`. Reported on the next main-loop turn: a
/// focus change can happen inside a flush (`ViewHandle::focus` from a
/// handler), and the handler runs author code. The vocabulary drops
/// repeats.
pub(crate) fn focus_changed(slot: &FocusSlot, focused: bool) {
    if !focused {
        slot.swallowed.borrow_mut().clear();
        slot.dead.set(None);
    }
    let handler = slot.own_focus.borrow().clone();
    if let Some(h) = handler {
        runtime_shared::schedule_microtask(move || runtime_shared::cycle(|| h(focused)));
    }
}

/// `RustView.nativeFocusKey`: whether to swallow the key.
pub(crate) fn key(
    env: &mut JNIEnv,
    slot: &FocusSlot,
    ev: runtime_shared::primitives::key::AppKeyEvent,
    key_code: i32,
    unicode_char: i32,
    soft: bool,
) -> bool {
    let mut view_event = ev.to_key_event();
    if soft {
        view_event.source = KeySource::SoftKeyboard;
    }
    let sink = crate::imp::keyboard::app_sink();
    if ev.phase == runtime_shared::primitives::key::KeyPhase::Up {
        let up = slot.up.borrow().clone();
        if let Some(h) = up {
            let _ = h(&view_event);
        }
        if let Some(sink) = sink {
            let _ = sink.key(&ev);
        }
        return slot.swallowed.borrow_mut().up(key_code);
    }
    let down = slot.down.borrow().clone();
    let view = down.map_or(KeyOutcome::Default, |h| h(&view_event));
    // The app hears the key whatever the view answered.
    let app = sink.map_or(KeyOutcome::Default, |sink| sink.key(&ev));
    let prevented = view == KeyOutcome::PreventDefault || app == KeyOutcome::PreventDefault;
    let takes_text = slot.text.borrow().is_some();
    let facts = DownKey {
        key_code,
        unicode: unicode_char as u32,
        ctrl: ev.ctrl,
        alt: ev.alt,
        meta: ev.meta,
    };
    let mut dead = slot.dead.get();
    let plan = plan_down(prevented, takes_text, facts, &mut dead, |accent, c| dead_char(env, accent, c));
    slot.dead.set(dead);
    let swallowed = match plan {
        DownPlan::Swallow => true,
        DownPlan::Pass => false,
        DownPlan::Text(text, source) => {
            deliver(slot, text, source);
            true
        }
        DownPlan::Paste => {
            paste(slot);
            true
        }
    };
    slot.swallowed.borrow_mut().down(key_code, swallowed);
    swallowed
}

/// `KeyCharacterMap.getDeadChar(accent, c)`.
fn dead_char(env: &mut JNIEnv, accent: u32, c: u32) -> u32 {
    match env
        .call_static_method(
            "android/view/KeyCharacterMap",
            "getDeadChar",
            "(II)I",
            &[JValue::Int(accent as i32), JValue::Int(c as i32)],
        )
        .and_then(|v| v.i())
    {
        Ok(v) => v as u32,
        Err(_) => {
            let _ = env.exception_clear();
            0
        }
    }
}

/// `RustView.nativeFocusText`: the input method's text, or characters with
/// no key behind them.
pub(crate) fn text(slot: &FocusSlot, text: String, source: TextEventSource) {
    deliver(slot, text, source);
}

/// The clipboard's text as `Paste` (`Ctrl+V`, the paste key, the input
/// method's Paste).
pub(crate) fn paste(slot: &FocusSlot) {
    if let Some(text) = clipboard::text_now() {
        deliver(slot, text, TextEventSource::Paste);
    }
}

fn deliver(slot: &FocusSlot, text: String, source: TextEventSource) {
    if text.is_empty() {
        return;
    }
    let handler = slot.text.borrow().clone();
    if let Some(h) = handler {
        h(&TextEvent::new(text, source));
    }
}
