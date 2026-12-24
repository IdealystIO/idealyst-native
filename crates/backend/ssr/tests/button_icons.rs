//! `button`'s `leading_icon` / `trailing_icon` in server-rendered markup
//! (#3982): the same row the web backend builds, so hydration adopts it.

use runtime_shared::{FillRule, IconData};
use runtime_vocabulary::builders::button;
use runtime_world::signal;

const LEAD: IconData = IconData { view_box: (24, 24), paths: &["M1 1h2"], fill_rule: FillRule::NonZero, filled: false };
const TRAIL: IconData = IconData { view_box: (24, 24), paths: &["M3 3h4"], fill_rule: FillRule::NonZero, filled: true };

/// The `<button>`'s markup.
fn button_html(page: &str) -> &str {
    let start = page.find("<button").expect("a button");
    let end = page.find("</button>").expect("a closed button");
    &page[start..end]
}

#[test]
fn regression_button_icons_drawn_3982() {
    let page = backend_ssr::newcore::render_to_string(|| {
        button().label("Save").leading_icon(LEAD).trailing_icon(TRAIL).build()
    });
    let html = button_html(&page);
    assert!(html.contains(css::BUTTON_CONTENT_STYLE), "{html}");
    let at = |needle: &str| html.find(needle).unwrap_or_else(|| panic!("{needle} missing: {html}"));
    assert!(at("d=\"M1 1h2\"") < at("<span>Save</span>"), "{html}");
    assert!(at("<span>Save</span>") < at("d=\"M3 3h4\""), "{html}");
    assert!(html.contains("width=\"1em\""), "{html}");
    assert!(html.contains("stroke=\"currentColor\""), "{html}");
    assert!(html.contains("fill=\"currentColor\""), "{html}");
}

#[test]
fn button_icon_change_swaps_in_place_3982() {
    let page = backend_ssr::newcore::render_to_string(|| {
        let swapped = signal(false);
        let element = button()
            .label(move || if swapped.get() { "Done".to_string() } else { "Save".to_string() })
            .leading_icon(move || if swapped.get() { TRAIL } else { LEAD })
            .build();
        swapped.set(true);
        element
    });
    let html = button_html(&page);
    assert!(html.contains("d=\"M3 3h4\"") && !html.contains("d=\"M1 1h2\""), "{html}");
    assert_eq!(html.matches("<svg").count(), 1, "{html}");
    assert!(html.contains("<span>Done</span>"), "{html}");
}
