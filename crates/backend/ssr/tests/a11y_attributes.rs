//! The server render writes the same role and ARIA attributes the web
//! backend writes on every primitive (`AccessibilityProps::dom_attributes`),
//! so the static HTML that crawlers and no-JS readers get has its headings,
//! lists and hidden decorations, and hydration finds them already in place.
//!
//! REGRESSION (#3852): `SsrBackend::create_text` (and every form, media and
//! container primitive but the view and pressable) ignored its a11y bag. A
//! `text` with `Role::Header` came out as a bare `<span>`, so an SSG page had
//! no headings until the bundle hydrated.

use runtime_shared::accessibility::Role;
use runtime_vocabulary::glue::primitives::{activity_indicator::activity_indicator, toggle::toggle};
use runtime_vocabulary::glue::{text, view, IntoElement};

#[test]
fn regression_ssr_drops_a11y_attributes_on_text_and_views() {
    let html = backend_ssr::newcore::render_to_string(|| {
        view(vec![
            text("Our services").a11y_role(Role::Header).into_element(),
            view(vec![view(vec![text("Drilling").into_element()]).a11y_role(Role::ListItem).into_element()])
                .a11y_role(Role::List)
                .a11y_label("Services")
                .into_element(),
            view(vec![]).a11y_hidden(true).into_element(),
            text("note").a11y_hint("Read me").into_element(),
        ])
        .into_element()
    });
    assert!(html.contains(r#"<span role="heading">Our services</span>"#), "heading text: {html}");
    assert!(html.contains(r#"role="list" aria-label="Services""#), "list view: {html}");
    assert!(html.contains(r#"role="listitem""#), "list item view: {html}");
    assert!(html.contains(r#"aria-hidden="true""#), "hidden view: {html}");
    assert!(html.contains(r#"<span title="Read me">note</span>"#), "text hint: {html}");
}

/// Primitives whose web element carries an inferred role print it without
/// an authored one, as the web backend writes it on the live element.
#[test]
fn ssr_writes_inferred_roles_the_web_backend_writes() {
    let html = backend_ssr::newcore::render_to_string(|| {
        view(vec![toggle(true, |_| {}).into_element(), activity_indicator().into_element()]).into_element()
    });
    assert!(html.contains(r#"role="switch""#), "toggle: {html}");
    assert!(html.contains(r#"role="progressbar""#), "spinner: {html}");
}

/// A heading level reaches the static HTML as `aria-level` beside
/// `role="heading"` (LumiTask #3862), so the exported page has its outline
/// before hydration. `a11y_heading_level` alone makes the text a heading.
#[test]
fn ssr_writes_the_heading_level_as_aria_level() {
    let html = backend_ssr::newcore::render_to_string(|| {
        view(vec![
            text("Moran Group").a11y_heading_level(1).into_element(),
            text("Services").a11y_role(Role::Header).a11y_heading_level(2).into_element(),
            text("Not a heading").a11y_role(Role::Text).a11y_heading_level(3).into_element(),
        ])
        .into_element()
    });
    assert!(html.contains(r#"<span role="heading" aria-level="1">Moran Group</span>"#), "{html}");
    assert!(html.contains(r#"<span role="heading" aria-level="2">Services</span>"#), "{html}");
    assert!(html.contains("<span>Not a heading</span>"), "no level under a non-heading role: {html}");
}
