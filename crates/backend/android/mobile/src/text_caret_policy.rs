//! Where a text field's caret goes after the app writes its value.
//!
//! The rule every backend follows: a value the app writes (the field's
//! first value, or a later programmatic one) leaves the caret at the END of
//! that value. The web's `value` setter does this, and so does a
//! `UITextField`'s `text`; `EditText.setText` leaves it at 0, so the backend
//! moves it (`imp/primitives/text_input.rs`, `caret_to_end`).
//!
//! Un-gated so the offset arithmetic is tested on the host; the JNI call
//! and the end-to-end check (type into an autofocused field opened on
//! existing text) live in the `tests/text-caret` on-device probe.

/// The caret offset after writing `value`, in the UTF-16 code units Java
/// counts: a character outside the Basic Multilingual Plane (an emoji)
/// is two of them, so a count of `char`s would land the caret short of the
/// end, inside the text.
pub(crate) fn caret_after_write(value: &str) -> i32 {
    value.encode_utf16().count() as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    /// REGRESSION (#467): an autofocused editor opened on "team-payments"
    /// had its caret at 0, so typing "billing" gave
    /// "billingteam-payments". The caret goes after the last character.
    #[test]
    fn regression_android_caret_lands_after_the_written_value() {
        assert_eq!(caret_after_write("team-payments"), 13);
        assert_eq!(caret_after_write(""), 0);
    }

    /// Java offsets are UTF-16 units: an emoji counts two, an accented
    /// letter one, so the caret is past the emoji, not inside it.
    #[test]
    fn caret_counts_utf16_units() {
        assert_eq!(caret_after_write("ops 🚀"), 6);
        assert_eq!(caret_after_write("café"), 4);
    }
}
