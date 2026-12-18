//! The `UITextInputTraits` a text field's soft keyboard shows, for every
//! UIKit host: the iOS backend sets them on its `UITextField` /
//! `UITextView`, and the iOS GPU shell answers them from its own view
//! (the first responder UIKit asks when it brings the keyboard up). One
//! table, so a typed field gets the same keyboard on both (CLAUDE.md §7a).
//!
//! One [`KeyboardKind`] sets four traits together: `keyboardType` (the
//! layout), `textContentType` (the AutoFill hint: the QuickType bar offers
//! the user's own email / phone / URL), and auto-capitalization /
//! auto-correction / spell-checking, which an email or URL must not get (a
//! capitalized or "corrected" address is a wrong address). They are set as
//! a unit so a kind flipping back to `Default` restores every trait, not
//! only the layout. `secureTextEntry` is a separate trait, so `secure`
//! composes with any kind.
//!
//! NOT OS-gated: raw enum values, so the mapping is pinned by host-run
//! tests. [`content_type_name`] (the `UITextContentType` constant) is
//! UIKit's and iOS-only.

use runtime_shared::primitives::text_input::{KeyboardKind, ReturnKey};

/// Which `UITextContentType` constant a kind sets (`None` = nil).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContentType {
    EmailAddress,
    TelephoneNumber,
    Url,
}

/// The `UITextInputTraits` values for one kind, as UIKit's raw enum values.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Traits {
    /// `UIKeyboardType`.
    pub keyboard_type: isize,
    pub content_type: Option<ContentType>,
    /// `UITextAutocapitalizationType`.
    pub autocapitalization: isize,
    /// `UITextAutocorrectionType`.
    pub autocorrection: isize,
    /// `UITextSpellCheckingType`.
    pub spell_checking: isize,
}

// UIKeyboardType.
const KEYBOARD_DEFAULT: isize = 0;
const KEYBOARD_NUMBERS_AND_PUNCTUATION: isize = 2;
const KEYBOARD_URL: isize = 3;
const KEYBOARD_NUMBER_PAD: isize = 4;
const KEYBOARD_PHONE_PAD: isize = 5;
const KEYBOARD_EMAIL_ADDRESS: isize = 7;
const KEYBOARD_DECIMAL_PAD: isize = 8;
// UITextAutocapitalizationType: `.none` / `.sentences` (UITextField's
// default, restored for `Default`).
const AUTOCAP_NONE: isize = 0;
const AUTOCAP_SENTENCES: isize = 2;
// UITextAutocorrectionType / UITextSpellCheckingType: `.default` / `.no`.
const TRAIT_DEFAULT: isize = 0;
const TRAIT_NO: isize = 1;

/// The traits `kind` sets.
pub fn traits(kind: KeyboardKind) -> Traits {
    let (keyboard_type, content_type, address) = match kind {
        KeyboardKind::Default => (KEYBOARD_DEFAULT, None, false),
        KeyboardKind::Email => (KEYBOARD_EMAIL_ADDRESS, Some(ContentType::EmailAddress), true),
        KeyboardKind::Phone => (KEYBOARD_PHONE_PAD, Some(ContentType::TelephoneNumber), false),
        KeyboardKind::Number => (KEYBOARD_NUMBER_PAD, None, false),
        KeyboardKind::Decimal => (KEYBOARD_DECIMAL_PAD, None, false),
        KeyboardKind::Url => (KEYBOARD_URL, Some(ContentType::Url), true),
        // UIKit has no number pad with a minus key. This layout has one, and
        // can switch to letters, which must not be capitalized or "corrected".
        KeyboardKind::SignedDecimal => (KEYBOARD_NUMBERS_AND_PUNCTUATION, None, true),
    };
    Traits {
        keyboard_type,
        content_type,
        autocapitalization: if address { AUTOCAP_NONE } else { AUTOCAP_SENTENCES },
        autocorrection: if address { TRAIT_NO } else { TRAIT_DEFAULT },
        spell_checking: if address { TRAIT_NO } else { TRAIT_DEFAULT },
    }
}

/// The kind whose [`traits`] write `keyboard_type` (the Robot's
/// `native_keyboard` reads a field's `keyboardType` back through this).
pub fn kind_of_keyboard_type(keyboard_type: isize) -> Option<KeyboardKind> {
    KeyboardKind::ALL.into_iter().find(|k| traits(*k).keyboard_type == keyboard_type)
}

/// `UIReturnKeyType` for a return key (raw values of UIKit's enum).
pub fn return_key_type(key: ReturnKey) -> isize {
    match key {
        ReturnKey::Default => 0,
        ReturnKey::Go => 1,
        ReturnKey::Next => 4,
        ReturnKey::Search => 6,
        ReturnKey::Send => 7,
        ReturnKey::Done => 9,
    }
}

// `UITextContentType` constants. Linked from UIKit rather than spelled as
// string literals: the constants' values are not API, the symbols are.
#[cfg(any(target_os = "ios", target_os = "tvos"))]
#[link(name = "UIKit", kind = "framework")]
extern "C" {
    static UITextContentTypeEmailAddress: &'static objc2_foundation::NSString;
    static UITextContentTypeTelephoneNumber: &'static objc2_foundation::NSString;
    static UITextContentTypeURL: &'static objc2_foundation::NSString;
}

/// UIKit's `UITextContentType` constant for `content`.
#[cfg(any(target_os = "ios", target_os = "tvos"))]
pub fn content_type_name(content: ContentType) -> &'static objc2_foundation::NSString {
    // SAFETY: immutable NSString constants UIKit exports for the life of
    // the process.
    unsafe {
        match content {
            ContentType::EmailAddress => UITextContentTypeEmailAddress,
            ContentType::TelephoneNumber => UITextContentTypeTelephoneNumber,
            ContentType::Url => UITextContentTypeURL,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Pins the `UIReturnKeyType` raw values, one per kind.
    #[test]
    fn return_key_types() {
        let got: Vec<isize> = ReturnKey::ALL.iter().map(|k| return_key_type(*k)).collect();
        assert_eq!(got, [0, 4, 1, 9, 7, 6]);
    }

    /// Pins the `UIKeyboardType` raw values (UIKit's `UIKeyboardType` enum)
    /// and that Email/Url/SignedDecimal — and only they — turn off
    /// auto-capitalization, auto-correction and spell-checking.
    #[test]
    fn traits_per_kind() {
        let t = traits(KeyboardKind::Email);
        assert_eq!((t.keyboard_type, t.content_type), (7, Some(ContentType::EmailAddress)));
        assert_eq!((t.autocapitalization, t.autocorrection, t.spell_checking), (0, 1, 1));
        let t = traits(KeyboardKind::Url);
        assert_eq!((t.keyboard_type, t.content_type), (3, Some(ContentType::Url)));
        assert_eq!((t.autocapitalization, t.autocorrection, t.spell_checking), (0, 1, 1));
        let t = traits(KeyboardKind::Phone);
        assert_eq!((t.keyboard_type, t.content_type), (5, Some(ContentType::TelephoneNumber)));
        assert_eq!(traits(KeyboardKind::Number).keyboard_type, 4);
        assert_eq!(traits(KeyboardKind::Decimal).keyboard_type, 8);
        let t = traits(KeyboardKind::SignedDecimal);
        assert_eq!((t.keyboard_type, t.content_type), (2, None));
        assert_eq!((t.autocapitalization, t.autocorrection, t.spell_checking), (0, 1, 1));
        // `Default` restores UITextField's own defaults, so a live kind
        // flipping back leaves no trait behind.
        assert_eq!(
            traits(KeyboardKind::Default),
            Traits { keyboard_type: 0, content_type: None, autocapitalization: 2, autocorrection: 0, spell_checking: 0 }
        );
        for k in [KeyboardKind::Phone, KeyboardKind::Number, KeyboardKind::Decimal] {
            let t = traits(k);
            assert_eq!((t.autocapitalization, t.autocorrection), (2, 0), "{k:?}");
        }
    }

    /// Every kind's `UIKeyboardType` reads back as that kind; a type no
    /// kind writes reads as none.
    #[test]
    fn every_keyboard_type_reads_back_as_its_kind() {
        for k in KeyboardKind::ALL {
            assert_eq!(kind_of_keyboard_type(traits(k).keyboard_type), Some(k), "{k:?}");
        }
        assert_eq!(kind_of_keyboard_type(1), None, "ASCII-capable is no kind's");
    }
}
