//! web: a new tab, or this tab for a URL another app handles.
//!
//! `_blank`: without a target the navigation replaces the app's own
//! document. `open_url` is for leaving to an external page; in-app
//! navigation goes through `link`, and leaving in place through
//! `open_url_in_place`.
//!
//! `mailto:`, `tel:` and `sms:` are the exception
//! (`runtime_shared::primitives::link::hands_off_to_another_app`): the
//! browser hands them to the mail, phone or messages app without leaving
//! the page, so they go through `location.assign`. In a new tab they left
//! an empty tab behind once the other app took over (#3863).
//!
//! `noopener` is not politeness. `window.open` (unlike an
//! `<a target=_blank>`, which browsers default to noopener) hands the
//! opened page a live `window.opener` back into this app, so an external
//! page could navigate the app's own tab (reverse tabnabbing). The cost is
//! that `window.open` returns `null`, which a fire-and-forget opener never
//! reads. Regression: backend-web's `open_url_opens_a_new_tab_without_an_opener`.

pub(crate) const SUPPORTED: bool = true;

/// The browser resolves a relative URL against the page's own address.
pub(crate) const RESOLVES_RELATIVE: bool = true;

pub(crate) fn open(url: &str) {
    let Some(win) = web_glue::dom::window() else { return };
    if runtime_shared::primitives::link::hands_off_to_another_app(url) {
        let _ = win.location().assign(url);
    } else {
        let _ = win.open_with_url_and_target_and_features(url, "_blank", "noopener");
    }
}
