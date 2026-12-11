//! `text_input`'s return-key label as Android `EditorInfo` IME options.
//! Un-gated so the mapping is pinned on the host; the JNI half
//! (`setImeOptions`, then `InputMethodManager.restartInput` for a field the
//! keyboard is already up for) lives in `imp/primitives/text_input.rs`.
//!
//! A label only: the keyboard's action key still arrives as an editor
//! action, which `RustKeyListener.onEditorAction` reports to `on_key_down`
//! as Enter whichever action the key is labelled with.
//!
//! A text area (`TYPE_TEXT_FLAG_MULTI_LINE`) shows its newline key unless
//! `RustEditText.enterAction` clears the `IME_FLAG_NO_ENTER_ACTION` that
//! `TextView` adds to every multi-line field; [`text_area_action`] says when.

use runtime_shared::primitives::text_input::ReturnKey;

/// `EditorInfo.IME_ACTION_*` raw values.
pub(crate) fn ime_action(key: ReturnKey) -> i32 {
    match key {
        ReturnKey::Default => 0, // IME_ACTION_UNSPECIFIED
        ReturnKey::Go => 2,
        ReturnKey::Search => 3,
        ReturnKey::Send => 4,
        ReturnKey::Next => 5,
        ReturnKey::Done => 6,
    }
}

/// `EditorInfo.IME_MASK_ACTION`: the bits [`ime_action`] owns.
pub(crate) const IME_MASK_ACTION: i32 = 0xff;

/// `current` IME options with the action bits replaced by `key`'s, the
/// flags (`IME_FLAG_*`) kept.
pub(crate) fn with_action(current: i32, key: ReturnKey) -> i32 {
    (current & !IME_MASK_ACTION) | ime_action(key)
}

/// `InputType.TYPE_TEXT_FLAG_MULTI_LINE`: the field is a text area.
pub(crate) const TYPE_TEXT_FLAG_MULTI_LINE: i32 = 0x0002_0000;

/// For a field with `input_type`, the `RustEditText.enterAction` that
/// `key` asks for: `Some(true)` on a text area with a labelled return key
/// (show the action key), `Some(false)` on one with `Default` (keep the
/// newline key), `None` on a single-line field (its Enter is always an
/// action).
pub(crate) fn text_area_action(input_type: i32, key: ReturnKey) -> Option<bool> {
    (input_type & TYPE_TEXT_FLAG_MULTI_LINE != 0).then_some(key != ReturnKey::Default)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ime_actions_per_key() {
        let got: Vec<i32> = ReturnKey::ALL.iter().map(|k| ime_action(*k)).collect();
        assert_eq!(got, [0, 5, 2, 6, 4, 3]);
    }

    #[test]
    fn the_action_replaces_only_the_action_bits() {
        const IME_FLAG_NO_EXTRACT_UI: i32 = 0x1000_0000;
        let opts = with_action(IME_FLAG_NO_EXTRACT_UI | 6, ReturnKey::Next);
        assert_eq!(opts, IME_FLAG_NO_EXTRACT_UI | 5);
        assert_eq!(with_action(opts, ReturnKey::Default), IME_FLAG_NO_EXTRACT_UI);
    }

    #[test]
    fn a_text_area_shows_the_action_key_only_for_a_labelled_return_key() {
        const MULTI: i32 = 0x0002_0001;
        assert_eq!(text_area_action(MULTI, ReturnKey::Send), Some(true));
        assert_eq!(text_area_action(MULTI, ReturnKey::Default), Some(false));
        assert_eq!(text_area_action(1, ReturnKey::Send), None, "a single-line field is left alone");
    }
}
