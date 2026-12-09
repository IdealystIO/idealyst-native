//! Android keyboard input as `render-api` key events.
//!
//! The soft keyboard talks to the view through an `InputConnection`:
//! `commitText` for text (the shared
//! [`host_phone_policy::key_input_policy::insert_text`]),
//! `deleteSurroundingText(before, after)` for deletion, and
//! `sendKeyEvent` for the keys that are not text (backspace on some
//! keyboards, enter, arrows). A hardware keyboard arrives as `onKeyDown`
//! with the same key codes, and with a character for the text keys.

use host_phone_policy::key_input_policy::named_key;
use render_api::{Key, KeyEvent};

/// `KeyEvent.KEYCODE_*` values this shell handles as named keys.
pub mod keycode {
    pub const DPAD_UP: i32 = 19;
    pub const DPAD_DOWN: i32 = 20;
    pub const DPAD_LEFT: i32 = 21;
    pub const DPAD_RIGHT: i32 = 22;
    pub const TAB: i32 = 61;
    pub const ENTER: i32 = 66;
    pub const DEL: i32 = 67;
    pub const ESCAPE: i32 = 111;
    pub const FORWARD_DEL: i32 = 112;
    pub const MOVE_HOME: i32 = 122;
    pub const MOVE_END: i32 = 123;
    pub const NUMPAD_ENTER: i32 = 160;
}

/// The events for `deleteSurroundingText(before, after)`: `before`
/// backspaces, then `after` forward deletes. Negative counts are
/// treated as zero.
pub fn delete_surrounding(before: i32, after: i32) -> Vec<KeyEvent> {
    let mut out = Vec::new();
    for _ in 0..before.max(0) {
        out.extend(named_key(Key::Backspace, "Backspace"));
    }
    for _ in 0..after.max(0) {
        out.extend(named_key(Key::Delete, "Delete"));
    }
    out
}

/// The events for a non-text key press, or `None` for a key this shell
/// leaves to Android (volume, back, media keys).
pub fn key_code(code: i32) -> Option<Vec<KeyEvent>> {
    use keycode::*;
    let (key, name) = match code {
        DEL => (Key::Backspace, "Backspace"),
        FORWARD_DEL => (Key::Delete, "Delete"),
        ENTER | NUMPAD_ENTER => (Key::Enter, "Enter"),
        TAB => (Key::Tab, "Tab"),
        ESCAPE => (Key::Escape, "Escape"),
        DPAD_UP => (Key::ArrowUp, "ArrowUp"),
        DPAD_DOWN => (Key::ArrowDown, "ArrowDown"),
        DPAD_LEFT => (Key::ArrowLeft, "ArrowLeft"),
        DPAD_RIGHT => (Key::ArrowRight, "ArrowRight"),
        MOVE_HOME => (Key::Home, "Home"),
        MOVE_END => (Key::End, "End"),
        _ => return None,
    };
    Some(named_key(key, name))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn presses(events: &[KeyEvent]) -> Vec<Key> {
        events.iter().filter(|e| e.pressed).map(|e| e.key).collect()
    }

    #[test]
    fn delete_surrounding_backspaces_then_forward_deletes() {
        assert_eq!(
            presses(&delete_surrounding(2, 1)),
            vec![Key::Backspace, Key::Backspace, Key::Delete]
        );
        assert!(delete_surrounding(-3, 0).is_empty());
    }

    #[test]
    fn regression_soft_keyboard_backspace_key_event_deletes() {
        // The connection holds no text, so keyboards see nothing before
        // the cursor and send backspace as a KEYCODE_DEL key event
        // instead of deleteSurroundingText; it must still delete.
        assert_eq!(presses(&key_code(keycode::DEL).unwrap()), vec![Key::Backspace]);
    }

    #[test]
    fn both_enter_keys_submit() {
        assert_eq!(presses(&key_code(keycode::ENTER).unwrap()), vec![Key::Enter]);
        assert_eq!(presses(&key_code(keycode::NUMPAD_ENTER).unwrap()), vec![Key::Enter]);
    }

    #[test]
    fn system_keys_are_left_to_android() {
        // KEYCODE_BACK (4) and KEYCODE_VOLUME_UP (24).
        assert!(key_code(4).is_none());
        assert!(key_code(24).is_none());
    }
}
