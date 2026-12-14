//! Pure half of a focusable `view`'s keys on Android (`imp/focus_view.rs`,
//! LumiTask #3034).
//!
//! While the view holds focus, `RustView.dispatchKeyEvent` hands each key
//! down and up to the backend before Android acts on it. The root's
//! app-level key listener only hears keys while the root holds focus, so the
//! view runs the framework's whole order itself:
//!
//! 1. the view's `on_key_down` / `on_key_up`;
//! 2. the app's `on_key` sink, which hears the key whatever the view did;
//! 3. if neither prevented a down: [`plan_down`] decides whether it is the
//!    view's text (a character, a dead key's accented letter, the paste
//!    chord) or goes on to Android (Tab's focus move, Escape to the modal
//!    overlay around the view, which closes on a release nothing consumed).
//!
//! A down that was swallowed swallows its release too ([`SwallowedKeys`]),
//! so a modal never sees half of an Escape the view claimed.
//!
//! Un-gated (no `target_os`) so the tests run from any host.

use runtime_shared::TextEventSource;

/// `KeyCharacterMap.COMBINING_ACCENT`: the flag `KeyEvent.getUnicodeChar`
/// sets on a dead key's accent.
pub(crate) const COMBINING_ACCENT: u32 = 0x8000_0000;
/// `KeyCharacterMap.COMBINING_ACCENT_MASK`.
pub(crate) const COMBINING_ACCENT_MASK: u32 = 0x7FFF_FFFF;

/// `KeyEvent.KEYCODE_V`.
const KEYCODE_V: i32 = 50;
/// `KeyEvent.KEYCODE_PASTE`.
const KEYCODE_PASTE: i32 = 279;

/// What a key down the view and the app left alone does.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum DownPlan {
    /// Swallowed: prevented, or a dead key held for the next character.
    Swallow,
    /// Not the view's: Android acts on it (Tab moves focus, Escape reaches
    /// the overlay, Enter and the arrows do nothing).
    Pass,
    /// The view's `on_text`.
    Text(String, TextEventSource),
    /// The paste chord: the clipboard's text as `on_text` `Paste`.
    Paste,
}

/// The parts of a key down [`plan_down`] reads.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct DownKey {
    pub(crate) key_code: i32,
    /// `KeyEvent.getUnicodeChar()`, [`COMBINING_ACCENT`] included.
    pub(crate) unicode: u32,
    pub(crate) ctrl: bool,
    pub(crate) alt: bool,
    pub(crate) meta: bool,
}

/// Decide a key down. `prevented` is whether the view's `on_key_down` or the
/// app's sink prevented it; `takes_text` whether the view has `on_text`.
/// `dead` is the accent a dead key left for the next character, and
/// `dead_char` is `KeyCharacterMap.getDeadChar` (0 when the two don't
/// combine).
pub(crate) fn plan_down(
    prevented: bool,
    takes_text: bool,
    key: DownKey,
    dead: &mut Option<u32>,
    dead_char: impl FnOnce(u32, u32) -> u32,
) -> DownPlan {
    if prevented {
        *dead = None;
        return DownPlan::Swallow;
    }
    if !takes_text {
        return DownPlan::Pass;
    }
    if key.key_code == KEYCODE_PASTE || (key.ctrl && !key.alt && !key.meta && key.key_code == KEYCODE_V) {
        *dead = None;
        return DownPlan::Paste;
    }
    // A Ctrl or Meta chord is a shortcut, never text (as on web, where it
    // fires no `input`). Alt is AltGr on many layouts, so its characters
    // are text.
    if key.ctrl || key.meta || key.unicode == 0 {
        return DownPlan::Pass;
    }
    if key.unicode & COMBINING_ACCENT != 0 {
        *dead = Some(key.unicode & COMBINING_ACCENT_MASK);
        return DownPlan::Swallow;
    }
    let Some(c) = char::from_u32(key.unicode).filter(|c| !c.is_control()) else {
        // Enter ("\n"), Tab, Escape: keys, not text.
        return DownPlan::Pass;
    };
    match dead.take() {
        Some(accent) => {
            let text = match char::from_u32(dead_char(accent, key.unicode)).filter(|&c| c != '\0') {
                Some(combined) => combined.to_string(),
                // The accent doesn't combine with this letter: both, as
                // Android's own text editing types them.
                None => char::from_u32(accent).into_iter().chain([c]).collect(),
            };
            DownPlan::Text(text, TextEventSource::Ime)
        }
        None => DownPlan::Text(c.to_string(), TextEventSource::Typed),
    }
}

/// The keys whose down was swallowed and that haven't been released.
#[derive(Default, Debug)]
pub(crate) struct SwallowedKeys {
    keys: Vec<i32>,
}

impl SwallowedKeys {
    /// Record a down's fate.
    pub(crate) fn down(&mut self, key_code: i32, swallowed: bool) {
        self.keys.retain(|&k| k != key_code);
        if swallowed {
            self.keys.push(key_code);
        }
    }

    /// A release: whether to swallow it (its down was).
    pub(crate) fn up(&mut self, key_code: i32) -> bool {
        let held = self.keys.contains(&key_code);
        self.keys.retain(|&k| k != key_code);
        held
    }

    /// Focus left the view: its releases go elsewhere now.
    pub(crate) fn clear(&mut self) {
        self.keys.clear();
    }
}

/// `RustView.SOURCE_*` → the event's source.
pub(crate) fn text_source(code: i32) -> TextEventSource {
    match code {
        1 => TextEventSource::Ime,
        _ => TextEventSource::Typed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: i32, unicode: u32) -> DownKey {
        DownKey { key_code: code, unicode, ..DownKey::default() }
    }

    fn no_dead(_: u32, _: u32) -> u32 {
        panic!("no dead key is held")
    }

    #[test]
    fn a_character_is_typed_text_only_on_a_text_view() {
        let mut dead = None;
        assert_eq!(
            plan_down(false, true, key(29, 'a' as u32), &mut dead, no_dead),
            DownPlan::Text("a".into(), TextEventSource::Typed)
        );
        assert_eq!(plan_down(false, false, key(29, 'a' as u32), &mut dead, no_dead), DownPlan::Pass, "keys-only view");
    }

    #[test]
    fn a_prevented_key_is_swallowed_and_never_text() {
        let mut dead = Some('´' as u32);
        assert_eq!(plan_down(true, true, key(29, 'a' as u32), &mut dead, no_dead), DownPlan::Swallow);
        assert_eq!(dead, None, "a prevented key drops a held accent");
    }

    #[test]
    fn enter_tab_escape_and_chords_go_on_to_android() {
        let mut dead = None;
        for (code, unicode) in [(66, '\n' as u32), (61, '\t' as u32), (111, 0x1b), (19, 0), (67, 0)] {
            assert_eq!(plan_down(false, true, key(code, unicode), &mut dead, no_dead), DownPlan::Pass, "keycode {code}");
        }
        let chord = DownKey { ctrl: true, ..key(29, 'a' as u32) };
        assert_eq!(plan_down(false, true, chord, &mut dead, no_dead), DownPlan::Pass, "Ctrl+A is a shortcut");
        let alt_gr = DownKey { alt: true, ..key(9, '@' as u32) };
        assert_eq!(
            plan_down(false, true, alt_gr, &mut dead, no_dead),
            DownPlan::Text("@".into(), TextEventSource::Typed),
            "AltGr's character is text"
        );
    }

    #[test]
    fn ctrl_v_and_the_paste_key_paste() {
        let mut dead = None;
        let ctrl_v = DownKey { ctrl: true, ..key(KEYCODE_V, 0) };
        assert_eq!(plan_down(false, true, ctrl_v, &mut dead, no_dead), DownPlan::Paste);
        assert_eq!(plan_down(false, true, key(KEYCODE_PASTE, 0), &mut dead, no_dead), DownPlan::Paste);
        assert_eq!(plan_down(false, false, ctrl_v, &mut dead, no_dead), DownPlan::Pass, "no on_text: no paste");
        assert_eq!(plan_down(true, true, ctrl_v, &mut dead, no_dead), DownPlan::Swallow, "the app claimed Ctrl+V");
    }

    #[test]
    fn a_dead_key_combines_with_the_next_character_as_ime_text() {
        let mut dead = None;
        let acute = 0x301; // COMBINING ACUTE ACCENT, as KeyCharacterMap reports it
        assert_eq!(plan_down(false, true, key(33, COMBINING_ACCENT | acute), &mut dead, no_dead), DownPlan::Swallow);
        assert_eq!(dead, Some(acute));
        let combined = plan_down(false, true, key(33, 'e' as u32), &mut dead, |a, c| {
            assert_eq!((a, c), (acute, 'e' as u32));
            'é' as u32
        });
        assert_eq!(combined, DownPlan::Text("é".into(), TextEventSource::Ime));
        assert_eq!(dead, None);

        plan_down(false, true, key(33, COMBINING_ACCENT | '`' as u32), &mut dead, no_dead);
        let apart = plan_down(false, true, key(46, 'q' as u32), &mut dead, |_, _| 0);
        assert_eq!(apart, DownPlan::Text("`q".into(), TextEventSource::Ime), "an accent that doesn't combine types both");
    }

    #[test]
    fn regression_a_swallowed_escape_down_swallows_its_release() {
        // The modal overlay closes on an Escape release nothing consumed: a
        // view that claimed the down must consume the release too.
        let mut keys = SwallowedKeys::default();
        keys.down(111, true);
        assert!(keys.up(111));
        keys.down(111, false);
        assert!(!keys.up(111), "an Escape the view let through reaches the overlay");
        keys.down(29, true);
        keys.clear();
        assert!(!keys.up(29), "losing focus forgets held keys");
    }

    #[test]
    fn source_codes_match_rust_view() {
        let kt = include_str!("../runtime/kotlin/io/idealyst/runtime/RustView.kt");
        assert!(kt.contains("const val SOURCE_TYPED = 0"), "{kt}");
        assert!(kt.contains("const val SOURCE_IME = 1"), "{kt}");
        assert_eq!(text_source(0), TextEventSource::Typed);
        assert_eq!(text_source(1), TextEventSource::Ime);
    }
}
