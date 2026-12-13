//! Android keyboard input as `render-api` key events.
//!
//! The soft keyboard talks to the view through an `InputConnection`:
//! `commitText` for text (the shared
//! [`host_phone_policy::key_input_policy::insert_text`]),
//! `deleteSurroundingText(before, after)` for deletion, and
//! `sendKeyEvent` for the keys that are not text (backspace on some
//! keyboards, enter, arrows). A hardware keyboard arrives as `onKeyDown`
//! with the same key codes, and with a character for the text keys.

use host_phone_policy::key_input_policy::{modified_key, named_key};
use render_api::{Key, KeyEvent, KeyModifiers};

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
    pub const PAGE_UP: i32 = 92;
    pub const PAGE_DOWN: i32 = 93;
    pub const A: i32 = 29;
    pub const Z: i32 = 54;
}

/// `KeyEvent.META_*` bits of a key event's `getMetaState()`.
pub mod meta {
    pub const SHIFT_ON: i32 = 0x1;
    pub const ALT_ON: i32 = 0x2;
    pub const CTRL_ON: i32 = 0x1000;
    pub const META_ON: i32 = 0x10000;
}

/// The modifiers held in a key event's `getMetaState()`.
pub fn modifiers(meta_state: i32) -> KeyModifiers {
    KeyModifiers {
        shift: meta_state & meta::SHIFT_ON != 0,
        alt: meta_state & meta::ALT_ON != 0,
        ctrl: meta_state & meta::CTRL_ON != 0,
        meta: meta_state & meta::META_ON != 0,
    }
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
///
/// `modifiers` are the keys held (a hardware keyboard's; the soft
/// keyboard's key events hold none): a named key carries them (Shift+arrow
/// selects, Ctrl+arrow moves by word), and a letter with Control or Meta is
/// a shortcut on its physical key (`KeyC`) that types nothing.
pub fn key_code(code: i32, modifiers: KeyModifiers) -> Option<Vec<KeyEvent>> {
    use keycode::*;
    if (A..=Z).contains(&code) && (modifiers.ctrl || modifiers.meta) {
        let letter = char::from(b'A' + (code - A) as u8);
        return Some(modified_key(Key::Character, &format!("Key{letter}"), modifiers));
    }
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
        PAGE_UP => (Key::PageUp, "PageUp"),
        PAGE_DOWN => (Key::PageDown, "PageDown"),
        _ => return None,
    };
    Some(modified_key(key, name, modifiers))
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
        assert_eq!(presses(&key_code(keycode::DEL, KeyModifiers::default()).unwrap()), vec![Key::Backspace]);
    }

    #[test]
    fn both_enter_keys_submit() {
        assert_eq!(presses(&key_code(keycode::ENTER, KeyModifiers::default()).unwrap()), vec![Key::Enter]);
        assert_eq!(presses(&key_code(keycode::NUMPAD_ENTER, KeyModifiers::default()).unwrap()), vec![Key::Enter]);
    }

    /// #3015: a hardware keyboard's Ctrl+C reached the Android GPU host
    /// as a typed "c" (the meta state was dropped), so no shortcut worked.
    #[test]
    fn regression_hardware_shortcut_arrived_as_a_typed_letter() {
        let ctrl = modifiers(meta::CTRL_ON);
        let events = key_code(keycode::A + 2, ctrl).expect("Ctrl+C is the host's");
        assert_eq!((events[0].key, events[0].code.as_str(), events[0].text.as_deref()), (Key::Character, "KeyC", None));
        assert!(events[0].modifiers.ctrl);
        assert!(key_code(keycode::A + 2, KeyModifiers::default()).is_none(), "a plain letter is typed as text");
        assert!(key_code(keycode::A, modifiers(meta::SHIFT_ON)).is_none(), "Shift+letter is typed as text");
    }

    #[test]
    fn named_keys_carry_the_meta_state() {
        let m = modifiers(meta::SHIFT_ON | meta::ALT_ON);
        assert!(m.shift && m.alt && !m.ctrl && !m.meta);
        let ev = &key_code(keycode::DPAD_LEFT, modifiers(meta::SHIFT_ON)).unwrap()[0];
        assert_eq!((ev.key, ev.modifiers.shift), (Key::ArrowLeft, true));
        assert!(modifiers(meta::META_ON).meta);
    }

    #[test]
    fn system_keys_are_left_to_android() {
        // KEYCODE_BACK (4) and KEYCODE_VOLUME_UP (24).
        assert!(key_code(4, KeyModifiers::default()).is_none());
        assert!(key_code(24, KeyModifiers::default()).is_none());
    }
}
