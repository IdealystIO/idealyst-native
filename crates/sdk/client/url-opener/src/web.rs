//! web: a new tab.
//!
//! `_blank`: without a target the navigation replaces the app's own
//! document. `open_url` is for leaving to an external page; in-app
//! navigation goes through `link`, and leaving in place through
//! `open_url_in_place`.
//!
//! `noopener` is not politeness. `window.open` (unlike an
//! `<a target=_blank>`, which browsers default to noopener) hands the
//! opened page a live `window.opener` back into this app, so an external
//! page could navigate the app's own tab (reverse tabnabbing). The cost is
//! that `window.open` returns `null`, which a fire-and-forget opener never
//! reads. Regression: backend-web's `open_url_opens_a_new_tab_without_an_opener`.

pub(crate) const SUPPORTED: bool = true;

pub(crate) fn open(url: &str) {
    if let Some(win) = web_glue::dom::window() {
        let _ = win.open_with_url_and_target_and_features(url, "_blank", "noopener");
    }
}
