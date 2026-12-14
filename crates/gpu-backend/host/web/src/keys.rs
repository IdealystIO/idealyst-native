//! DOM `KeyboardEvent` → engine [`render_api::KeyEvent`]. Un-gated so it
//! tests on the host.
//!
//! The canvas (or, while the engine wants text, the hidden text sink) hears
//! every key; each goes to `Host::key`. A browser names keys in the same Web
//! vocabulary the engine speaks (`key`, `code`), so this is a mapping of the
//! named keys onto [`render_api::Key`] plus the typed text a key carries.

use render_api::{Key, KeyEvent, KeyModifiers};

/// The fields of a DOM `KeyboardEvent` the engine needs.
pub(crate) struct DomKey<'a> {
    pub key: &'a str,
    pub code: &'a str,
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub meta: bool,
    pub repeat: bool,
}

/// The engine's key event for a DOM `keydown` (`pressed`) or `keyup`.
///
/// A press of a key that types a character carries it as `text` (none with
/// Ctrl or Meta held: those are shortcuts); a release carries none, as a
/// native shell's does, and the engine names it from its `code`.
pub(crate) fn key_event(dom: &DomKey<'_>, pressed: bool) -> KeyEvent {
    let key = key_of(dom.key);
    let text = (pressed && key == Key::Character && !dom.ctrl && !dom.meta).then(|| dom.key.to_string());
    KeyEvent {
        key,
        text,
        modifiers: KeyModifiers { shift: dom.shift, ctrl: dom.ctrl, alt: dom.alt, meta: dom.meta },
        pressed,
        code: dom.code.to_string(),
        repeat: pressed && dom.repeat,
    }
}

/// `KeyboardEvent.key` → [`Key`]. One character is a [`Key::Character`];
/// `"Dead"`, `"Process"` and anything else unnamed are [`Key::Unknown`].
pub(crate) fn key_of(key: &str) -> Key {
    match key {
        "Backspace" => Key::Backspace,
        "Delete" => Key::Delete,
        "Enter" => Key::Enter,
        "Escape" => Key::Escape,
        "Tab" => Key::Tab,
        "ArrowLeft" => Key::ArrowLeft,
        "ArrowRight" => Key::ArrowRight,
        "ArrowUp" => Key::ArrowUp,
        "ArrowDown" => Key::ArrowDown,
        "Home" => Key::Home,
        "End" => Key::End,
        "PageUp" => Key::PageUp,
        "PageDown" => Key::PageDown,
        "Insert" => Key::Insert,
        "Shift" => Key::Shift,
        "Control" => Key::Control,
        "Alt" => Key::Alt,
        "Meta" => Key::Meta,
        "CapsLock" => Key::CapsLock,
        _ if key.chars().count() == 1 => Key::Character,
        _ => match key.strip_prefix('F').and_then(|n| n.parse::<u8>().ok()) {
            Some(n) if (1..=24).contains(&n) => Key::F(n),
            _ => Key::Unknown,
        },
    }
}

/// Whether a `keydown` belongs to an input method: its `isComposing`, or
/// the `keyCode` 229 an IME-processed key carries (Safari sends the Enter
/// that ends a composition with `isComposing` already false).
pub(crate) fn is_composing(is_composing: bool, key_code: u32) -> bool {
    /// `keyCode` for a key an input method processed.
    const IME_PROCESSED: u32 = 229;
    is_composing || key_code == IME_PROCESSED
}

/// Whether the browser keeps a `keydown`'s default. Every key the canvas
/// forwards is the engine's, so its default is prevented (no page scroll,
/// no focus move, no text typed into the sink a second time), except:
///
/// - a key inside an input method's composition: the input method needs it;
/// - the paste shortcut (`Ctrl+V`, `⌘V`): a page can't read the clipboard
///   on a key, so the browser's own `paste` event carries the text
///   (`Host::paste_text`).
pub(crate) fn keeps_default(dom: &DomKey<'_>, composing: bool) -> bool {
    composing || ((dom.ctrl || dom.meta) && !dom.alt && dom.key.eq_ignore_ascii_case("v"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dom(key: &str) -> DomKey<'_> {
        DomKey { key, code: "", shift: false, ctrl: false, alt: false, meta: false, repeat: false }
    }

    #[test]
    fn named_keys_characters_and_function_keys_map() {
        assert_eq!(key_of("ArrowUp"), Key::ArrowUp);
        assert_eq!(key_of("Enter"), Key::Enter);
        assert_eq!(key_of("a"), Key::Character);
        assert_eq!(key_of("é"), Key::Character);
        assert_eq!(key_of(" "), Key::Character);
        assert_eq!(key_of("F5"), Key::F(5));
        assert_eq!(key_of("F25"), Key::Unknown);
        assert_eq!(key_of("Dead"), Key::Unknown);
        assert_eq!(key_of("Process"), Key::Unknown);
    }

    #[test]
    fn a_press_carries_its_text_and_a_shortcut_or_release_none() {
        assert_eq!(key_event(&dom("a"), true).text.as_deref(), Some("a"));
        assert_eq!(key_event(&dom("a"), false).text, None, "a release types nothing");
        assert_eq!(key_event(&DomKey { ctrl: true, ..dom("c") }, true).text, None);
        assert_eq!(key_event(&DomKey { meta: true, ..dom("c") }, true).text, None);
        assert_eq!(key_event(&DomKey { alt: true, ..dom("å") }, true).text.as_deref(), Some("å"));
        assert_eq!(key_event(&dom("Enter"), true).text, None);
        let up = key_event(&DomKey { code: "KeyA", repeat: true, ..dom("a") }, false);
        assert_eq!((up.code.as_str(), up.repeat, up.pressed), ("KeyA", false, false));
    }

    #[test]
    fn only_composing_keys_and_the_paste_shortcut_keep_their_default() {
        assert!(!keeps_default(&dom("Tab"), false));
        assert!(!keeps_default(&dom("a"), false));
        assert!(keeps_default(&dom("a"), true));
        assert!(keeps_default(&DomKey { ctrl: true, ..dom("v") }, false));
        assert!(keeps_default(&DomKey { meta: true, ..dom("V") }, false));
        assert!(!keeps_default(&DomKey { ctrl: true, ..dom("c") }, false));
        assert!(is_composing(false, 229));
        assert!(!is_composing(false, 65));
    }
}
