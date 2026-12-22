//! The navigator outlet's two defaults in server-rendered CSS (#3855).
//!
//! A: an outlet filling a bounded parent keeps `flex: 1 1 0` and
//! `min-height: 0`. B: an outlet in a page scroller with a footer after it
//! grows with its screen (`flex-shrink: 0`, `flex-basis: auto`, no
//! `min-height: 0`); with the bounded default the outlet collapsed and the
//! footer drew over the screen, in SSR as on the client.

use runtime_shared::primitives::navigator::{Route, NAV_OUTLET_HYDRATION_ATTR};
use runtime_vocabulary::builders::{navigator_outlet, scroll_view, swap_navigator, text, view};

static HOME: Route<()> = Route::new("home", "/");

/// The CSS declarations (spaces removed) of every class the outlet wears.
fn outlet_css(layout: fn() -> runtime_scene::Element) -> String {
    let page = backend_ssr::newcore::render_path("/", move || {
        swap_navigator(&HOME)
            .screen(HOME.clone(), |()| view().child(text().content("screen")).build())
            .layout(layout)
            .build()
    });
    let marker = format!("{NAV_OUTLET_HYDRATION_ATTR}=\"\"");
    let at = page.html.find(&marker).unwrap_or_else(|| panic!("no outlet marker: {}", page.html));
    let tag_start = page.html[..at].rfind('<').expect("outlet tag");
    let tag = &page.html[tag_start..at + page.html[at..].find('>').expect("tag end")];
    let classes = tag
        .split("class=\"")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .unwrap_or_else(|| panic!("outlet has no class: {tag}"));
    let css: String = page.head_css.chars().filter(|c| !c.is_whitespace()).collect();
    let mut out = String::new();
    for class in classes.split_whitespace() {
        let selector = format!(".{class}{{");
        let mut from = 0;
        while let Some(i) = css[from..].find(&selector) {
            let body_start = from + i + selector.len();
            let body_end = body_start + css[body_start..].find('}').expect("rule end");
            out.push_str(&css[body_start..body_end]);
            out.push(';');
            from = body_end;
        }
    }
    assert!(!out.is_empty(), "no CSS for the outlet's classes {classes}: {}", page.head_css);
    out
}

fn footer() -> runtime_scene::Element {
    view().child(text().content("footer")).build()
}

#[test]
fn a_bounded_outlet_keeps_the_fill_default_in_ssr_css() {
    let css = outlet_css(|| view().child(text().content("header")).child(navigator_outlet()).build());
    assert!(css.contains("min-height:0"), "bounded fill keeps min-height:0: {css}");
    assert!(css.contains("flex-shrink:1"), "bounded fill shrinks: {css}");
}

#[test]
fn regression_outlet_in_a_scroll_view_collapsed_to_zero_height() {
    let css = outlet_css(|| scroll_view().child(navigator_outlet()).child(footer()).build());
    assert!(css.contains("flex-shrink:0"), "the outlet must not shrink below its screen: {css}");
    assert!(css.contains("flex-basis:auto"), "the outlet starts at its screen's height: {css}");
    assert!(!css.contains("min-height:0"), "no min-height:0 in scroll content: {css}");
}
