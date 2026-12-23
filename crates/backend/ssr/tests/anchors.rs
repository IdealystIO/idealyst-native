//! In-page anchors in the first paint (#3864): a `#team` URL must reach its
//! section before the bundle hydrates, so the server writes the anchor as
//! the element's `id`, the offsets as the CSS the browser's own fragment
//! jump honors (`scroll-margin-top`, `scroll-padding-top`), and an anchored
//! route link's href as `path#team`.

// idealyst-lint-disable-file prefer-ui-macro -- backend tests sit below `runtime-macros` (no dependency on it), so trees are built with the glue builders

use runtime_shared::primitives::navigator::Route;
use runtime_vocabulary::glue::primitives::link::link;
use runtime_vocabulary::glue::primitives::scroll_view::scroll_view;
use runtime_vocabulary::glue::{text, view, IntoElement};

const ABOUT: Route<()> = Route::new("about", "/about");

#[test]
fn anchor_renders_as_id_with_scroll_margin_and_padding() {
    let html = backend_ssr::newcore::render_to_string(|| {
        scroll_view(vec![
            text("intro").into_element(),
            view(vec![text("Team").into_element()]).anchor("team").scroll_margin_top(8.0).into_element(),
        ])
        .scroll_padding_top(72.0)
        .into_element()
    });
    assert!(html.contains(r#"id="team""#), "{html}");
    assert!(html.contains("scroll-margin-top:8px"), "{html}");
    assert!(html.contains("scroll-padding-top:72px"), "{html}");
}

#[test]
fn anchored_route_link_href_carries_the_fragment() {
    let html = backend_ssr::newcore::render_to_string(|| {
        link(&ABOUT, (), vec![text("Our team").into_element()]).anchor("our team").into_element()
    });
    assert!(html.contains(r#"href="/about#our%20team""#), "{html}");
}
