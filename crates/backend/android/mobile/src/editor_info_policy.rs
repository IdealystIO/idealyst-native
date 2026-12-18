//! The `EditorInfo` an Android text editor hands the soft keyboard: its
//! `inputType` (the keyboard layout and the password mask) and
//! `imeOptions` (the return key's action). The Android backend sets these
//! on its `EditText` (`setInputType` / `setImeOptions`, through
//! `return_key_policy`), and the Android GPU shell, whose one `SurfaceView`
//! is the editor the keyboard connects to, fills them in from
//! [`editor_info`] in `onCreateInputConnection`. One table, so a typed
//! field gets the same keyboard on both (CLAUDE.md §7a).
//!
//! Un-gated so the mapping is pinned on the host; the JNI halves live with
//! each caller.

use runtime_shared::primitives::text_input::{KeyboardKind, ReturnKey};

use crate::return_key_policy::{ime_action, TYPE_TEXT_FLAG_MULTI_LINE};

// `android.text.InputType` bits. A `text_input`'s soft-keyboard hint
// (`KeyboardKind`) and its `secure` mask are ONE native setting on Android
// (`setInputType`), so they are computed together.
const TYPE_CLASS_TEXT: i32 = 0x0000_0001;
const TYPE_CLASS_NUMBER: i32 = 0x0000_0002;
const TYPE_CLASS_PHONE: i32 = 0x0000_0003;
const TYPE_TEXT_VARIATION_URI: i32 = 0x0000_0010;
const TYPE_TEXT_VARIATION_EMAIL_ADDRESS: i32 = 0x0000_0020;
const TYPE_TEXT_VARIATION_PASSWORD: i32 = 0x0000_0080;
const TYPE_NUMBER_VARIATION_PASSWORD: i32 = 0x0000_0010;
const TYPE_NUMBER_FLAG_DECIMAL: i32 = 0x0000_2000;
const TYPE_NUMBER_FLAG_SIGNED: i32 = 0x0000_1000;

/// The single-line `EditText` input type for a keyboard kind + mask.
///
/// The variation is a 4-bit field, so a masked field can't also say
/// "email": `secure` wins the variation, and the CLASS keeps the keyboard
/// where Android has a masked form of it — the numeric kinds become
/// `NUMBER | VARIATION_PASSWORD` (a masked digit pad: a PIN), the text kinds
/// `TEXT | VARIATION_PASSWORD`. `TYPE_CLASS_PHONE` has no password
/// variation, so a masked phone field takes the masked digit pad too.
/// Never `TYPE_TEXT_FLAG_MULTI_LINE`: `text_input` is single-line on every
/// backend (see `imp::primitives::text_input::create_inner`).
pub fn input_type(kind: runtime_shared::primitives::text_input::KeyboardKind, secure: bool) -> i32 {
    use runtime_shared::primitives::text_input::KeyboardKind as K;
    match (kind, secure) {
        (K::Default, false) => TYPE_CLASS_TEXT,
        (K::Email, false) => TYPE_CLASS_TEXT | TYPE_TEXT_VARIATION_EMAIL_ADDRESS,
        (K::Url, false) => TYPE_CLASS_TEXT | TYPE_TEXT_VARIATION_URI,
        (K::Phone, false) => TYPE_CLASS_PHONE,
        (K::Number, false) => TYPE_CLASS_NUMBER,
        (K::Decimal, false) => TYPE_CLASS_NUMBER | TYPE_NUMBER_FLAG_DECIMAL,
        (K::SignedDecimal, false) => TYPE_CLASS_NUMBER | TYPE_NUMBER_FLAG_DECIMAL | TYPE_NUMBER_FLAG_SIGNED,
        (K::Default | K::Email | K::Url, true) => TYPE_CLASS_TEXT | TYPE_TEXT_VARIATION_PASSWORD,
        (K::Phone | K::Number, true) => TYPE_CLASS_NUMBER | TYPE_NUMBER_VARIATION_PASSWORD,
        (K::Decimal, true) => {
            TYPE_CLASS_NUMBER | TYPE_NUMBER_FLAG_DECIMAL | TYPE_NUMBER_VARIATION_PASSWORD
        }
        (K::SignedDecimal, true) => {
            TYPE_CLASS_NUMBER
                | TYPE_NUMBER_FLAG_DECIMAL
                | TYPE_NUMBER_FLAG_SIGNED
                | TYPE_NUMBER_VARIATION_PASSWORD
        }
    }
}

/// The keyboard kind an `inputType` shows — the robot's `native_keyboard`
/// (`IntrospectionOps::keyboard_kind`): the kind whose [`input_type`]
/// writes it. A masked type is shared by several kinds (`Default`, `Email`
/// and `Url` all mask to text-password); it reads as the first of them, the
/// keyboard the user actually gets. `None`: a type no kind writes.
pub fn kind_of_input_type(t: i32) -> Option<runtime_shared::primitives::text_input::KeyboardKind> {
    use runtime_shared::primitives::text_input::KeyboardKind as K;
    K::ALL
        .into_iter()
        .find(|k| input_type(*k, false) == t)
        .or_else(|| K::ALL.into_iter().find(|k| input_type(*k, true) == t))
}

/// `EditorInfo.IME_FLAG_NO_ENTER_ACTION`: the keyboard shows its newline
/// key whatever action `imeOptions` names.
pub const IME_FLAG_NO_ENTER_ACTION: i32 = 0x4000_0000;

/// The `EditorInfo` fields for one field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EditorInfo {
    /// `EditorInfo.inputType`.
    pub input_type: i32,
    /// `EditorInfo.imeOptions`: the return key's action, and
    /// [`IME_FLAG_NO_ENTER_ACTION`] on a text area with the default key.
    pub ime_options: i32,
}

/// What the Android backend's `EditText` hands the keyboard for a field:
/// a text input's [`input_type`] with its return key's action, or a text
/// area's `TYPE_CLASS_TEXT | TYPE_TEXT_FLAG_MULTI_LINE`, which `TextView`
/// gives `IME_FLAG_NO_ENTER_ACTION` (the newline key) unless the return key
/// is labelled, when `RustEditText.enterAction` clears it to show the
/// action key ([`crate::return_key_policy::text_area_action`]). A text
/// area has no keyboard kind and no mask, so `kind` and `secure` only
/// apply to a text input.
pub fn editor_info(kind: KeyboardKind, return_key: ReturnKey, secure: bool, multiline: bool) -> EditorInfo {
    if multiline {
        let input_type = TYPE_CLASS_TEXT | TYPE_TEXT_FLAG_MULTI_LINE;
        let newline_key = crate::return_key_policy::text_area_action(input_type, return_key) == Some(false);
        let flags = if newline_key { IME_FLAG_NO_ENTER_ACTION } else { 0 };
        return EditorInfo { input_type, ime_options: ime_action(return_key) | flags };
    }
    EditorInfo { input_type: input_type(kind, secure), ime_options: ime_action(return_key) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use runtime_shared::primitives::text_input::KeyboardKind as K;

    /// Pins the `android.text.InputType` values per kind and their
    /// composition with `secure` (the two share `setInputType`).
    #[test]
    fn input_type_per_kind_and_secure() {
        assert_eq!(input_type(K::Default, false), 0x01);
        assert_eq!(input_type(K::Email, false), 0x21);
        assert_eq!(input_type(K::Url, false), 0x11);
        assert_eq!(input_type(K::Phone, false), 0x03);
        assert_eq!(input_type(K::Number, false), 0x02);
        assert_eq!(input_type(K::Decimal, false), 0x2002);
        assert_eq!(input_type(K::Default, true), 0x81);
        assert_eq!(input_type(K::Email, true), 0x81);
        assert_eq!(input_type(K::Url, true), 0x81);
        assert_eq!(input_type(K::Number, true), 0x12);
        assert_eq!(input_type(K::Phone, true), 0x12);
        assert_eq!(input_type(K::Decimal, true), 0x2012);
        assert_eq!(input_type(K::SignedDecimal, false), 0x3002);
        assert_eq!(input_type(K::SignedDecimal, true), 0x3012);
        for k in K::ALL {
            for secure in [false, true] {
                assert_eq!(
                    input_type(k, secure) & 0x0002_0000,
                    0,
                    "{k:?}/{secure}: text_input is never multi-line"
                );
            }
        }
        for k in K::ALL {
            assert_eq!(kind_of_input_type(input_type(k, false)), Some(k), "{k:?} reads back");
        }
        assert_eq!(kind_of_input_type(0x81), Some(K::Default), "masked text reads as text");
    }

    /// A text input: its kind's input type and its return key's action, no
    /// newline flag.
    #[test]
    fn a_text_input_gets_its_input_type_and_action() {
        assert_eq!(
            editor_info(K::Email, ReturnKey::Next, false, false),
            EditorInfo { input_type: 0x21, ime_options: 5 }
        );
        assert_eq!(editor_info(K::Number, ReturnKey::Done, true, false), EditorInfo { input_type: 0x12, ime_options: 6 });
        assert_eq!(editor_info(K::Default, ReturnKey::Default, false, false), EditorInfo { input_type: 0x01, ime_options: 0 });
    }

    /// A text area keeps the newline key under the default return key and
    /// shows the labelled action key otherwise, as `TextView` +
    /// `RustEditText.enterAction` do; it never takes a kind or a mask.
    #[test]
    fn a_text_area_shows_the_newline_key_unless_its_return_key_is_labelled() {
        let area = editor_info(K::Default, ReturnKey::Default, false, true);
        assert_eq!(area, EditorInfo { input_type: 0x0002_0001, ime_options: IME_FLAG_NO_ENTER_ACTION });
        let send = editor_info(K::Default, ReturnKey::Send, false, true);
        assert_eq!(send, EditorInfo { input_type: 0x0002_0001, ime_options: 4 });
        assert_eq!(editor_info(K::Email, ReturnKey::Send, true, true), send, "kind and mask are a text input's");
    }
}
