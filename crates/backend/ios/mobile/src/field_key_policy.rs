//! Pure half of a text field's hardware-key path (`imp/text_inset.rs`'s
//! `pressesBegan:` on `IdealystTextView` and `IdealystTextField`, and
//! `imp/callbacks.rs`'s `TextKeyDelegate::dispatch_key`).
//!
//! A key reaches a field's `on_key_down` from two UIKit hooks:
//!
//! - `pressesBegan:` sees a hardware keyboard's press with its real
//!   `UIKeyModifierFlags`, before UIKit types anything. That is where
//!   Shift+Enter is told apart from Enter.
//! - `textView:shouldChangeTextInRange:replacementText:` sees every edit,
//!   from the soft keyboard and the hardware one alike, with no modifiers.
//!
//! A hardware press is reported from `pressesBegan:`, so the edit it then
//! types must not be reported a second time. [`HeldPress`] remembers the
//! press until it ends: the FIRST text change after it is the press's own
//! and is skipped; any later change while it is still held is the key's
//! auto-repeat and is reported with the press's modifiers. A text change
//! with no press held came from the soft keyboard (or dictation, a paste
//! menu) and is reported as [`KeySource::SoftKeyboard`], without
//! modifiers.
//!
//! Un-gated (no `target_os`) so the tests run from any host.

use runtime_shared::primitives::key::{KeyEvent, KeySource};

/// What `shouldChangeTextInRange:` does with an edit.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum TextChange {
    /// The edit a press already reported from `pressesBegan:` typed: allow
    /// it without calling `on_key_down` again.
    AlreadyReported,
    /// Report the edit as this key press.
    Report(KeyEvent),
}

/// The hardware press a text area last reported, until it ends.
#[derive(Default, Debug)]
pub(crate) struct HeldPress {
    held: Option<Held>,
}

#[derive(Debug)]
struct Held {
    /// The `UIPress`'s address: stable for its whole lifecycle.
    press: usize,
    event: KeyEvent,
    /// Whether the press's own edit has arrived.
    typed: bool,
}

impl HeldPress {
    /// `pressesBegan:` reported `event` for `press` and let UIKit have it.
    pub(crate) fn began(&mut self, press: usize, event: KeyEvent) {
        self.held = Some(Held { press, event, typed: false });
    }

    /// `pressesEnded:` / `pressesCancelled:` for `press`. Another press
    /// that began since keeps its own hold.
    pub(crate) fn ended(&mut self, press: usize) {
        if self.held.as_ref().is_some_and(|h| h.press == press) {
            self.held = None;
        }
    }

    /// An edit arrived at `shouldChangeTextInRange:` as `key` (named from
    /// its replacement text) over the UTF-16 range `start..end`, with an
    /// IME composition open or not.
    pub(crate) fn text_change(&mut self, key: String, start: usize, end: usize, composing: bool) -> TextChange {
        let base = KeyEvent { selection_start: start, selection_end: end, composing, ..KeyEvent::new(key) };
        match self.held.as_mut() {
            Some(h) if !h.typed => {
                h.typed = true;
                TextChange::AlreadyReported
            }
            Some(h) => {
                let e = &h.event;
                TextChange::Report(KeyEvent { shift: e.shift, ctrl: e.ctrl, alt: e.alt, meta: e.meta, ..base })
            }
            None => TextChange::Report(KeyEvent { source: KeySource::SoftKeyboard, ..base }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(key: &str, shift: bool) -> KeyEvent {
        KeyEvent { shift, ..KeyEvent::new(key) }
    }

    fn reported(c: TextChange) -> KeyEvent {
        match c {
            TextChange::Report(e) => e,
            other => panic!("expected a report, got {other:?}"),
        }
    }

    /// A hardware Shift+Enter was reported to `on_key_down` twice: once
    /// with its modifiers from `pressesBegan:`, then again as a plain
    /// Enter from the newline it typed, which an Enter-to-send handler
    /// took as a send.
    #[test]
    fn regression_hardware_press_is_reported_once_not_again_from_its_edit() {
        let mut p = HeldPress::default();
        p.began(1, press("Enter", true));
        assert_eq!(p.text_change("Enter".into(), 3, 3, false), TextChange::AlreadyReported);
        p.ended(1);
        // The next edit with nothing held is the soft keyboard's.
        let e = reported(p.text_change("Enter".into(), 4, 4, false));
        assert!(!e.shift && e.key == "Enter" && e.selection_start == 4);
        assert_eq!(e.source, KeySource::SoftKeyboard);
    }

    #[test]
    fn auto_repeat_while_held_reports_with_the_press_modifiers() {
        let mut p = HeldPress::default();
        p.began(1, press("A", true));
        assert_eq!(p.text_change("A".into(), 0, 0, false), TextChange::AlreadyReported);
        let e = reported(p.text_change("A".into(), 1, 1, false));
        assert!(e.shift && e.key == "A");
        assert_eq!(e.source, KeySource::Keyboard, "a held key's repeat is the keyboard's");
    }

    #[test]
    fn a_later_press_takes_the_hold_and_an_earlier_end_leaves_it() {
        let mut p = HeldPress::default();
        p.began(1, press("Shift", true));
        p.began(2, press("A", true));
        p.ended(1);
        assert_eq!(p.text_change("A".into(), 0, 0, false), TextChange::AlreadyReported);
        p.ended(2);
        assert!(matches!(p.text_change("b".into(), 1, 1, false), TextChange::Report(_)));
    }

    #[test]
    fn soft_keyboard_edits_report_as_soft_without_modifiers() {
        let mut p = HeldPress::default();
        let e = reported(p.text_change("Backspace".into(), 2, 3, false));
        assert_eq!((e.key.as_str(), e.selection_start, e.selection_end), ("Backspace", 2, 3));
        assert!(!e.shift && !e.ctrl && !e.alt && !e.meta);
        assert_eq!(e.source, KeySource::SoftKeyboard);
    }

    #[test]
    fn an_edit_with_marked_text_open_reports_composing() {
        let mut p = HeldPress::default();
        assert!(reported(p.text_change("Enter".into(), 0, 0, true)).composing);
    }
}
