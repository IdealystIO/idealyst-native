//! Which Android family name a CSS-style font stack resolves to.
//!
//! `Typeface.create(name, style)` takes one family name and returns the
//! default sans face for a name it doesn't know, so a stack can't be
//! handed over whole: `"ui-monospace, SFMono-Regular, Menlo, monospace"`
//! is no family's name and drew proportional. The stack is walked with
//! the shared parser ([`runtime_shared::font_stack`]) instead: a generic
//! maps to Android's own alias, and a named entry is taken only when the
//! platform knows it (the caller's `is_known`, a JNI probe on device).
//!
//! Un-gated so the walk is tested on the host; the JNI half lives in
//! `imp/font.rs` and `imp/primitives/text.rs`.

use runtime_shared::font_stack::{parse, StackEntry};

/// The family name to hand `Typeface.create` / `TypefaceSpan` for
/// `stack`, or `None` when nothing in it resolves (the caller keeps the
/// platform default).
pub(crate) fn android_family<'a>(
    stack: &'a str,
    mut is_known: impl FnMut(&str) -> bool,
) -> Option<&'a str> {
    for entry in parse(stack) {
        match entry {
            StackEntry::Monospace => return Some("monospace"),
            StackEntry::SansSerif => return Some("sans-serif"),
            StackEntry::Serif => return Some("serif"),
            StackEntry::Named(name) if is_known(name) => return Some(name),
            StackEntry::Named(_) => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// REGRESSION (#3034): a plain `text` with ade's terminal stack handed
    /// the whole string to `Typeface.create`, which doesn't know it and
    /// returned the default sans face.
    #[test]
    fn regression_android_text_font_stack_falls_to_sans() {
        let stack = "ui-monospace, SFMono-Regular, Menlo, Consolas, monospace";
        assert_eq!(android_family(stack, |_| false), Some("monospace"));
    }

    #[test]
    fn a_known_named_entry_wins_over_a_later_generic() {
        assert_eq!(
            android_family("Roboto Mono, monospace", |n| n == "Roboto Mono"),
            Some("Roboto Mono")
        );
        assert_eq!(android_family("Menlo, serif", |_| false), Some("serif"));
    }

    #[test]
    fn nothing_known_keeps_the_platform_default() {
        assert_eq!(android_family("SF Pro, Helvetica", |_| false), None);
    }
}
