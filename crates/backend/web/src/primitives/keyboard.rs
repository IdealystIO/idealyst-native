//! App-level keyboard handling + the shared browser→framework key-event
//! translator. Kept apart from `text_input`: global shortcuts
//! (`set_keyboard_sink`) are an app-level capability independent of the
//! text-input primitive.

use crate::WebBackend;
use runtime_shared::primitives::key::{AppKeyEvent, KeyEvent, KeyOutcome, KeyPhase, KeySource, KeyboardSink};

/// Convert a browser `KeyboardEvent` into the framework's `KeyEvent`. Shared
/// by the per-input listener (`text_input`, gated) and the app-level document
/// listener below; the global path has no input, so it passes `0`/`0` for the
/// selection range.
///
/// `composing` is `isComposing`, or `keyCode` 229: Safari ends a
/// composition with `compositionend` BEFORE the Enter's `keydown`, so that
/// Enter has `isComposing == false` and only its 229 says the IME took it.
/// A browser can't tell a soft keyboard's keys from a physical one's, so
/// the source is always [`KeySource::Keyboard`].
pub(crate) fn key_event_from(ke: &web_glue::dom::KeyboardEvent, sel_start: usize, sel_end: usize) -> KeyEvent {
    KeyEvent {
        key: ke.key(),
        shift: ke.shift_key(),
        ctrl: ke.ctrl_key(),
        alt: ke.alt_key(),
        meta: ke.meta_key(),
        selection_start: sel_start,
        selection_end: sel_end,
        composing: is_composing(ke.is_composing(), ke.key_code()),
        source: KeySource::Keyboard,
    }
}

/// Whether a `keydown` belongs to an open IME composition: its
/// `isComposing`, or the `keyCode` 229 an IME-processed key carries.
pub(crate) fn is_composing(is_composing: bool, key_code: u32) -> bool {
    /// `keyCode` for a key an input method processed.
    const IME_PROCESSED: u32 = 229;
    is_composing || key_code == IME_PROCESSED
}

/// Build the framework's [`AppKeyEvent`] from a browser `KeyboardEvent`. The
/// DOM already speaks the vocabulary the framework normalizes to (`key` and
/// `code` ARE the Web spec values), so this is a field copy.
pub(crate) fn app_key_event_from(ke: &web_glue::dom::KeyboardEvent, phase: KeyPhase) -> AppKeyEvent {
    AppKeyEvent {
        phase,
        key: ke.key(),
        code: ke.code(),
        repeat: phase == KeyPhase::Down && ke.repeat(),
        shift: ke.shift_key(),
        ctrl: ke.ctrl_key(),
        alt: ke.alt_key(),
        meta: ke.meta_key(),
    }
}

/// Install (or, with `None`, remove) the APP-LEVEL key source: `keydown` and
/// `keyup` listeners on `document` — they fire for every key regardless of
/// focus (the events bubble from a focused input) — plus a window `blur`
/// listener that reports focus loss. The blur matters for games: switch
/// tabs or alt-tab while holding a key and the browser never sends that
/// key's `keyup` to this page, so without it the key would stay "held".
/// macOS browsers likewise send no `keyup` for a key released while ⌘ is
/// down; the dispatcher (`runtime_shared::key_input`) releases those when
/// an event reports `metaKey` false, so this source only copies `metaKey`.
/// Replacing removes the prior listeners first; `None` removes + drops them.
pub(crate) fn install_keyboard_sink(b: &mut WebBackend, sink: Option<KeyboardSink>) {
    // Tear down any existing listeners (each `Listener` detaches as it drops).
    b._app_key_listeners.clear();
    let Some(sink) = sink else {
        return;
    };
    for (ty, phase) in [("keydown", KeyPhase::Down), ("keyup", KeyPhase::Up)] {
        let sink = sink.clone();
        b._app_key_listeners.push(crate::glue_dom::listen(
            &b.doc,
            ty,
            web_glue::dom::ListenerOptions::default(),
            move |e| {
                let ke: web_glue::dom::KeyboardEvent = web_glue::JsCast::unchecked_into(e);
                let event = app_key_event_from(&ke, phase);
                // PreventDefault on keydown stops typing / page scroll
                // (Space, arrows); on keyup it is harmless.
                if sink.key(&event) == KeyOutcome::PreventDefault {
                    ke.prevent_default();
                }
            },
        ));
    }
    if let Some(win) = web_glue::dom::window() {
        b._app_key_listeners.push(crate::glue_dom::listen(
            &win,
            "blur",
            web_glue::dom::ListenerOptions::default(),
            move |_| sink.focus_lost(),
        ));
    }
}
