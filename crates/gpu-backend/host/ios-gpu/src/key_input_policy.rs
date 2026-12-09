//! The software keyboard's edits as `render-api` key events.
//!
//! The GPU view adopts `UIKeyInput`: UIKit calls `insertText:` with the
//! text a key (or an autocorrection, or a paste from the keyboard's
//! suggestion bar) produced, and `deleteBackward` for backspace. Neither
//! reports a release, so each edit becomes a press followed by a release
//! (`render_api::KeyEvent::pressed` requires that of shells that only
//! see presses, so no key looks held).
//!
//! A newline is the keyboard's return key: it becomes [`Key::Enter`] so
//! a text field submits instead of inserting a line break the engine
//! would treat as text.

use render_api::{Key, KeyEvent, KeyModifiers};

/// The events for one `insertText:` call, in order.
pub fn insert_text(text: &str) -> Vec<KeyEvent> {
    let mut out = Vec::new();
    let mut run = String::new();
    for ch in text.chars() {
        if ch == '\n' || ch == '\r' {
            if !run.is_empty() {
                tap(&mut out, Key::Character, Some(std::mem::take(&mut run)), "");
            }
            tap(&mut out, Key::Enter, None, "Enter");
        } else {
            run.push(ch);
        }
    }
    if !run.is_empty() {
        tap(&mut out, Key::Character, Some(run), "");
    }
    out
}

/// The events for one `deleteBackward` call.
pub fn delete_backward() -> Vec<KeyEvent> {
    let mut out = Vec::new();
    tap(&mut out, Key::Backspace, None, "Backspace");
    out
}

fn tap(out: &mut Vec<KeyEvent>, key: Key, text: Option<String>, code: &str) {
    let press = KeyEvent {
        key,
        text,
        modifiers: KeyModifiers::default(),
        pressed: true,
        code: code.to_string(),
        repeat: false,
    };
    let release = KeyEvent { pressed: false, text: None, ..press.clone() };
    out.push(press);
    out.push(release);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn summary(events: &[KeyEvent]) -> Vec<(Key, Option<String>, bool)> {
        events.iter().map(|e| (e.key, e.text.clone(), e.pressed)).collect()
    }

    #[test]
    fn a_typed_word_is_one_character_press_and_release() {
        assert_eq!(
            summary(&insert_text("héllo")),
            vec![
                (Key::Character, Some("héllo".into()), true),
                (Key::Character, None, false),
            ]
        );
    }

    #[test]
    fn regression_return_key_submits_instead_of_inserting_a_newline() {
        assert_eq!(
            summary(&insert_text("\n")),
            vec![(Key::Enter, None, true), (Key::Enter, None, false)]
        );
    }

    #[test]
    fn text_around_a_newline_keeps_its_order() {
        let keys: Vec<Key> = insert_text("a\nb").iter().filter(|e| e.pressed).map(|e| e.key).collect();
        assert_eq!(keys, vec![Key::Character, Key::Enter, Key::Character]);
    }

    #[test]
    fn backspace_is_a_tap() {
        assert_eq!(
            summary(&delete_backward()),
            vec![(Key::Backspace, None, true), (Key::Backspace, None, false)]
        );
    }

    #[test]
    fn empty_insert_sends_nothing() {
        assert!(insert_text("").is_empty());
    }
}
