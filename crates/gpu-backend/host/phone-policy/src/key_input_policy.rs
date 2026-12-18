//! The software keyboard's edits as `render-api` key events.
//!
//! A software keyboard reports edits, not key presses: iOS calls
//! `UIKeyInput`'s `insertText:` with the text a key (or an
//! autocorrection, or a suggestion) produced and `deleteBackward` for
//! backspace; Android's `InputConnection` gets `commitText` and
//! `deleteSurroundingText`. None of them reports a release, so each edit
//! becomes a press followed by a release (`render_api::KeyEvent::pressed`
//! requires that of shells that only see presses, so no key looks held).
//!
//! A newline is the keyboard's return key: it becomes [`Key::Enter`] so
//! a text field submits instead of inserting a line break the engine
//! would treat as text.

use render_api::{Key, KeyEvent, KeyModifiers};

/// The events for one inserted run of text (`insertText:`,
/// `commitText`), in order.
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
    named_key(Key::Backspace, "Backspace")
}

/// A press and release of a named (non-text) key, with its
/// `KeyboardEvent.code` name.
pub fn named_key(key: Key, code: &str) -> Vec<KeyEvent> {
    let mut out = Vec::new();
    tap(&mut out, key, None, code);
    out
}

/// A hardware keyboard's press, by its USB HID usage (what iOS's
/// `UIKey.keyCode` reports), with `modifiers` held: the keys a phone
/// shell's text path can't carry. That is a named key with a modifier
/// (Shift+arrow selects, Alt/Ctrl+arrow moves by word, Cmd+Backspace
/// deletes the line), a bare arrow, Tab, Escape, Home, End, Page Up/Down
/// or forward delete, and a letter with Command or Control (copy, paste,
/// select all, undo). The letter's code is its physical key (`KeyC`), where
/// the engine reads a chord's letter from. `None` for the rest (plain
/// characters, and plain Return and Backspace), which the shell leaves to
/// its text path (`insertText:` / `deleteBackward`), so the system's key
/// repeat and autocorrection keep working there.
pub fn hid_usage_key(usage: u32, modifiers: KeyModifiers) -> Option<Vec<KeyEvent>> {
    use hid::*;
    let chord = modifiers.ctrl || modifiers.meta || modifiers.alt || modifiers.shift;
    let (key, code) = match usage {
        LETTER_A..=LETTER_Z if modifiers.ctrl || modifiers.meta => {
            let letter = char::from(b'A' + (usage - LETTER_A) as u8);
            let mut out = Vec::new();
            press_release(&mut out, Key::Character, None, &format!("Key{letter}"), modifiers);
            return Some(out);
        }
        RETURN if chord => (Key::Enter, "Enter"),
        BACKSPACE if chord => (Key::Backspace, "Backspace"),
        ESCAPE => (Key::Escape, "Escape"),
        TAB => (Key::Tab, "Tab"),
        HOME => (Key::Home, "Home"),
        PAGE_UP => (Key::PageUp, "PageUp"),
        DELETE_FORWARD => (Key::Delete, "Delete"),
        END => (Key::End, "End"),
        PAGE_DOWN => (Key::PageDown, "PageDown"),
        RIGHT => (Key::ArrowRight, "ArrowRight"),
        LEFT => (Key::ArrowLeft, "ArrowLeft"),
        DOWN => (Key::ArrowDown, "ArrowDown"),
        UP => (Key::ArrowUp, "ArrowUp"),
        _ => return None,
    };
    let mut out = Vec::new();
    press_release(&mut out, key, None, code, modifiers);
    Some(out)
}

/// The modifiers in a `UIKey.modifierFlags` (`UIKeyModifierFlags`). Caps
/// Lock is not a modifier here.
pub fn uikit_modifiers(flags: i64) -> KeyModifiers {
    const SHIFT: i64 = 1 << 17;
    const CONTROL: i64 = 1 << 18;
    const ALTERNATE: i64 = 1 << 19;
    const COMMAND: i64 = 1 << 20;
    KeyModifiers {
        shift: flags & SHIFT != 0,
        ctrl: flags & CONTROL != 0,
        alt: flags & ALTERNATE != 0,
        meta: flags & COMMAND != 0,
    }
}

/// USB HID keyboard usages (HID Usage Tables, page 0x07), as iOS reports
/// them in `UIKeyboardHIDUsage`.
mod hid {
    pub const LETTER_A: u32 = 0x04;
    pub const LETTER_Z: u32 = 0x1D;
    pub const RETURN: u32 = 0x28;
    pub const ESCAPE: u32 = 0x29;
    pub const BACKSPACE: u32 = 0x2A;
    pub const TAB: u32 = 0x2B;
    pub const HOME: u32 = 0x4A;
    pub const PAGE_UP: u32 = 0x4B;
    pub const DELETE_FORWARD: u32 = 0x4C;
    pub const END: u32 = 0x4D;
    pub const PAGE_DOWN: u32 = 0x4E;
    pub const RIGHT: u32 = 0x4F;
    pub const LEFT: u32 = 0x50;
    pub const DOWN: u32 = 0x51;
    pub const UP: u32 = 0x52;
}

/// The hardware keyboard keys held down, so a shell can tell whose edit a
/// text call carries. iOS sends a hardware key's typed text through
/// `insertText:` just as it sends the on-screen keyboard's, but always
/// while the key's `UIPress` is down (between `pressesBegan:` and
/// `pressesEnded:`). An edit made while no hardware key is held came from
/// the on-screen keyboard (or dictation, a suggestion), and reaches the
/// field as `KeySource::SoftKeyboard` (`Host::soft_key`); one made while
/// a key is held is the hardware key's (`Host::key`), as on the iOS
/// backend (`field_key_policy`). That matters to a text area: the soft
/// return key types a line break unless it is labelled, while a hardware
/// Enter submits.
///
/// Presses are told apart by an id (the `UIPress`'s address), since
/// several keys can be down at once.
#[derive(Clone, Debug, Default)]
pub struct HeldPresses {
    held: Vec<usize>,
}

impl HeldPresses {
    /// A hardware key went down.
    pub fn press(&mut self, id: usize) {
        if !self.held.contains(&id) {
            self.held.push(id);
        }
    }

    /// A hardware key came up, or its press was cancelled.
    pub fn release(&mut self, id: usize) {
        self.held.retain(|h| *h != id);
    }

    /// Whether an edit arriving now came from the on-screen keyboard.
    pub fn edit_is_soft(&self) -> bool {
        self.held.is_empty()
    }
}

/// A named key, or a chord on one, as a press and a release with
/// `modifiers` held.
pub fn modified_key(key: Key, code: &str, modifiers: KeyModifiers) -> Vec<KeyEvent> {
    let mut out = Vec::new();
    press_release(&mut out, key, None, code, modifiers);
    out
}

fn tap(out: &mut Vec<KeyEvent>, key: Key, text: Option<String>, code: &str) {
    press_release(out, key, text, code, KeyModifiers::default());
}

fn press_release(out: &mut Vec<KeyEvent>, key: Key, text: Option<String>, code: &str, modifiers: KeyModifiers) {
    let press = KeyEvent {
        key,
        text,
        modifiers,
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

    /// A hardware Return reaches `insertText:` like the soft keyboard's;
    /// only the held press tells them apart, and a text area submits on the
    /// first and types a line break on the second.
    #[test]
    fn an_edit_is_soft_only_while_no_hardware_key_is_held() {
        let mut held = HeldPresses::default();
        assert!(held.edit_is_soft());
        held.press(1);
        held.press(2);
        assert!(!held.edit_is_soft(), "a hardware key's own text");
        held.release(1);
        assert!(!held.edit_is_soft(), "another key is still down");
        held.release(2);
        held.release(2);
        assert!(held.edit_is_soft(), "every key up");
    }

    #[test]
    fn empty_insert_sends_nothing() {
        assert!(insert_text("").is_empty());
    }

    fn mods(spec: &str) -> KeyModifiers {
        KeyModifiers { shift: spec.contains('S'), ctrl: spec.contains('C'), alt: spec.contains('A'), meta: spec.contains('M') }
    }

    /// #3015: a hardware keyboard's Cmd+C reached the iOS GPU host as a
    /// typed "c" (`UIKeyInput` has no modifiers), so no shortcut worked.
    /// A letter with Command or Control is a chord on its physical key.
    #[test]
    fn regression_hardware_shortcut_arrived_as_a_typed_letter() {
        let events = hid_usage_key(0x06, mods("M")).expect("Cmd+C is the host's");
        assert_eq!(events[0].key, Key::Character);
        assert_eq!(events[0].code, "KeyC");
        assert_eq!(events[0].text, None, "a chord types nothing");
        assert!(events[0].modifiers.meta && events[0].pressed && !events[1].pressed);
        assert_eq!(hid_usage_key(0x04, mods("C")).unwrap()[0].code, "KeyA", "Control too (Ctrl+A)");
        assert!(hid_usage_key(0x06, mods("")).is_none(), "a plain letter is typed through insertText");
        assert!(hid_usage_key(0x06, mods("S")).is_none(), "Shift+letter is typed through insertText");
    }

    #[test]
    fn uikit_modifier_flags() {
        let m = uikit_modifiers((1 << 20) | (1 << 17) | (1 << 16));
        assert!(m.meta && m.shift && !m.ctrl && !m.alt, "Command+Shift, Caps Lock ignored");
        assert!(uikit_modifiers(1 << 18).ctrl && uikit_modifiers(1 << 19).alt);
    }

    #[test]
    fn hardware_named_keys_carry_their_modifiers() {
        let shift_left = hid_usage_key(0x50, mods("S")).unwrap();
        assert_eq!((shift_left[0].key, shift_left[0].modifiers.shift), (Key::ArrowLeft, true));
        assert_eq!(hid_usage_key(0x2B, mods("S")).unwrap()[0].key, Key::Tab, "Shift+Tab");
        assert_eq!(hid_usage_key(0x52, mods("")).unwrap()[0].key, Key::ArrowUp, "a bare arrow");
        assert_eq!(hid_usage_key(0x2A, mods("A")).unwrap()[0].key, Key::Backspace, "Option+Backspace");
        assert!(hid_usage_key(0x2A, mods("")).is_none(), "plain Backspace stays with deleteBackward (key repeat)");
        assert!(hid_usage_key(0x28, mods("")).is_none(), "plain Return stays with insertText");
    }

    #[test]
    fn a_named_key_is_a_press_and_release_with_its_code() {
        let events = named_key(Key::Delete, "Delete");
        assert_eq!(summary(&events), vec![(Key::Delete, None, true), (Key::Delete, None, false)]);
        assert!(events.iter().all(|e| e.code == "Delete"));
    }
}
