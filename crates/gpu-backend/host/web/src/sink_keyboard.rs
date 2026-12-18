//! The keyboard the hidden text sink asks the browser for.
//!
//! The GPU engine draws every field into one canvas, so the browser's soft
//! keyboard opens for the hidden `<textarea>` beside it (see `web.rs`'s
//! `sync_text_sink`). Its attributes decide which keyboard: they follow the
//! focused field's `keyboard` and `return_key` (`Host::focused_soft_keyboard`)
//! through the same table `backend-web` writes on a real `<input>`
//! ([`KeyboardKind::html_attrs`], [`ReturnKey::enterkeyhint`]), so an email
//! field raises the email keyboard and a `Go` field labels its key "go" as
//! they do on the DOM backend.
//!
//! One difference, on purpose: where the kind sets nothing, the sink keeps
//! auto-complete, auto-correct, auto-capitalize and spellcheck OFF. The
//! sink is emptied after every input (its text is committed to the engine's
//! field), so a browser correction would rewrite text the sink no longer
//! holds; a real `<input>` keeps its text and can take the browser's.
//!
//! [`KeyboardKind::html_attrs`]: runtime_shared::primitives::text_input::KeyboardKind::html_attrs
//! [`ReturnKey::enterkeyhint`]: runtime_shared::primitives::text_input::ReturnKey::enterkeyhint

use render_wgpu::SoftKeyboard;
use runtime_shared::primitives::text_input::KeyboardKind;

/// The sink's value for an attribute the field's kind leaves unset.
const SINK_DEFAULTS: [(&str, &str); 4] =
    [("autocomplete", "off"), ("autocorrect", "off"), ("autocapitalize", "off"), ("spellcheck", "false")];

/// Every attribute the sink's keyboard owns, with its value for `keyboard`:
/// `Some` to set, `None` to remove. Covers each name every time, so moving
/// from an email field to a plain one leaves no email hint behind.
pub(crate) fn sink_attrs(keyboard: SoftKeyboard) -> Vec<(&'static str, Option<&'static str>)> {
    let kind = keyboard.kind.html_attrs();
    let lookup = |set: &[(&'static str, &'static str)], name: &str| set.iter().find(|(n, _)| *n == name).map(|(_, v)| *v);
    let mut attrs: Vec<_> = KeyboardKind::HTML_ATTRS
        .iter()
        .map(|&name| (name, lookup(kind, name).or_else(|| lookup(&SINK_DEFAULTS, name))))
        .collect();
    attrs.push(("enterkeyhint", keyboard.return_key.enterkeyhint()));
    attrs
}

#[cfg(test)]
mod tests {
    use super::*;
    use runtime_shared::primitives::text_input::ReturnKey;

    fn attr(keyboard: SoftKeyboard, name: &str) -> Option<&'static str> {
        sink_attrs(keyboard).into_iter().find(|(n, _)| *n == name).expect("owned").1
    }

    /// The web GPU host's sink always asked for the default keyboard and
    /// return key, whatever the focused field's `.keyboard` / `.return_key`.
    #[test]
    fn regression_web_gpu_sink_ignored_keyboard_and_return_key() {
        let email = SoftKeyboard { kind: KeyboardKind::Email, return_key: ReturnKey::Go, ..Default::default() };
        assert_eq!(attr(email, "inputmode"), Some("email"));
        assert_eq!(attr(email, "autocomplete"), Some("email"));
        assert_eq!(attr(email, "enterkeyhint"), Some("go"));
        let phone = SoftKeyboard { kind: KeyboardKind::Phone, ..Default::default() };
        assert_eq!(attr(phone, "inputmode"), Some("tel"));
        assert_eq!(attr(phone, "enterkeyhint"), None, "Default return key: no hint");
    }

    /// Each kind's attributes are backend-web's, and every name it leaves
    /// unset falls back to the sink's own off value (`inputmode`: removed).
    #[test]
    fn every_kind_writes_backend_webs_attributes_over_the_sink_defaults() {
        for kind in KeyboardKind::ALL {
            let attrs = sink_attrs(SoftKeyboard { kind, ..Default::default() });
            for (name, value) in kind.html_attrs() {
                assert!(attrs.contains(&(name, Some(value))), "{kind:?} {name}");
            }
            for name in KeyboardKind::HTML_ATTRS {
                let want = kind
                    .html_attrs()
                    .iter()
                    .find(|(n, _)| *n == name)
                    .map(|(_, v)| *v)
                    .or_else(|| SINK_DEFAULTS.iter().find(|(n, _)| *n == name).map(|(_, v)| *v));
                assert!(attrs.contains(&(name, want)), "{kind:?} {name}");
            }
        }
        let plain = SoftKeyboard::default();
        assert_eq!(attr(plain, "inputmode"), None);
        assert_eq!(attr(plain, "autocorrect"), Some("off"));
    }

    #[test]
    fn every_return_key_labels_the_sink_as_backend_web_labels_an_input() {
        for key in ReturnKey::ALL {
            let keyboard = SoftKeyboard { return_key: key, ..Default::default() };
            assert_eq!(attr(keyboard, "enterkeyhint"), key.enterkeyhint(), "{key:?}");
        }
    }
}
