//! Pure half of a focusable `view`'s keys on iOS (`imp/focus_view.rs`,
//! LumiTask #3034).
//!
//! A hardware press reaches the focused view's `pressesBegan:`; a press it
//! does not swallow goes on to UIKit, which turns it into the view's
//! `UIKeyInput` calls (`insertText:`, `deleteBackward`). The soft keyboard
//! makes those calls with no press at all. So:
//!
//! - [`swallows`] decides a press-down from the framework's key order: the
//!   view's `on_key_down`, then the app's `on_key` listeners (which hear it
//!   whatever the view did), then, if neither prevented it, Escape closing
//!   the topmost overlay.
//! - [`HeldPresses`] remembers the presses forwarded to UIKit until they
//!   end. A `deleteBackward` while one is held is that press's own edit
//!   (its Backspace was already reported); with none held it came from the
//!   soft keyboard and is reported as a `Backspace` key down with
//!   `KeySource::SoftKeyboard`.
//!
//! Un-gated (no `target_os`) so the tests run from any host.

use runtime_shared::primitives::key::{KeyEvent, KeyOutcome, KeySource};

/// Whether a press-down is swallowed (not forwarded to UIKit, so it types
/// nothing). `app` runs whatever `view` answered (a `document` listener on
/// web hears a prevented key); `escape` runs only when neither prevented
/// the key, and says whether it closed an overlay.
pub(crate) fn swallows(view: KeyOutcome, app: impl FnOnce() -> KeyOutcome, escape: impl FnOnce() -> bool) -> bool {
    let app = app();
    view == KeyOutcome::PreventDefault || app == KeyOutcome::PreventDefault || escape()
}

/// The presses forwarded to UIKit and not yet ended.
#[derive(Default, Debug)]
pub(crate) struct HeldPresses {
    held: Vec<usize>,
}

impl HeldPresses {
    pub(crate) fn forwarded(&mut self, press: usize) {
        if !self.held.contains(&press) {
            self.held.push(press);
        }
    }

    pub(crate) fn ended(&mut self, press: usize) {
        self.held.retain(|&p| p != press);
    }

    pub(crate) fn clear(&mut self) {
        self.held.clear();
    }

    /// Whether no forwarded press is held: an edit now came from the soft
    /// keyboard (or dictation), not from a press already reported.
    pub(crate) fn none_held(&self) -> bool {
        self.held.is_empty()
    }

    /// A `deleteBackward` now: the Backspace key down to report, when it
    /// came from the soft keyboard.
    pub(crate) fn soft_backspace(&self) -> Option<KeyEvent> {
        self.none_held().then(|| KeyEvent {
            key: "Backspace".into(),
            source: KeySource::SoftKeyboard,
            ..KeyEvent::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn prevented_by_the_view_still_reaches_the_app_and_skips_escape() {
        let app_heard = Cell::new(false);
        let escaped = Cell::new(false);
        let swallowed = swallows(
            KeyOutcome::PreventDefault,
            || {
                app_heard.set(true);
                KeyOutcome::Default
            },
            || {
                escaped.set(true);
                true
            },
        );
        assert!(swallowed);
        assert!(app_heard.get(), "the app's listeners hear a key the view prevented");
        assert!(!escaped.get(), "a prevented Escape closes no overlay (vi in a modal)");
    }

    #[test]
    fn unprevented_key_goes_to_escape_then_uikit() {
        assert!(swallows(KeyOutcome::Default, || KeyOutcome::Default, || true), "Escape closed an overlay");
        assert!(!swallows(KeyOutcome::Default, || KeyOutcome::Default, || false), "forwarded: UIKit types it");
        assert!(swallows(KeyOutcome::Default, || KeyOutcome::PreventDefault, || false), "the app claimed it");
    }

    #[test]
    fn delete_backward_is_reported_only_from_the_soft_keyboard() {
        let mut held = HeldPresses::default();
        let soft = held.soft_backspace().expect("no press held: the soft keyboard");
        assert_eq!((soft.key.as_str(), soft.source), ("Backspace", KeySource::SoftKeyboard));
        held.forwarded(7);
        assert!(held.soft_backspace().is_none(), "a hardware Backspace was already reported at its press");
        held.ended(7);
        assert!(held.soft_backspace().is_some());
        held.forwarded(8);
        held.clear();
        assert!(held.soft_backspace().is_some(), "losing focus drops held presses");
    }
}
