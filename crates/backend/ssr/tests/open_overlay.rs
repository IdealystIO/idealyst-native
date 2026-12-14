//! An overlay open at render time shows in the server-rendered page: its
//! portal root covers the viewport (not a box in document flow), and its
//! enter animation has landed on its target rather than its first frame.

use std::rc::Rc;
use std::time::Duration;

use runtime_shared::animation::{AnimProp, TweenTo};
use runtime_shared::primitives::portal::ViewportPlacement;
use runtime_shared::{Ref, StyleRules, Tokenized, ViewHandle};
use runtime_vocabulary::builders::{overlay, text, view};
use runtime_vocabulary::glue::animation::AnimatedValue;

/// Regression (#3047): a Modal held open under SSR was in the HTML but drew
/// nothing — the portal root was a plain `<div>` in document flow, and the
/// card kept its sheet's `opacity: 0` (the enter fade's first frame)
/// because SSR runs no frames. This is the Modal's shape: a static
/// `opacity: 0` sheet, an `AnimatedValue` bound to the view, and an effect
/// that animates it in.
#[test]
fn regression_ssr_open_overlay_draws_settled_and_viewport_fixed() {
    let page = backend_ssr::newcore::render_path("/", || {
        let card: Ref<ViewHandle> = Ref::new();
        let fade = AnimatedValue::new(0.0_f32);
        fade.bind(card, AnimProp::Opacity);
        let slide = AnimatedValue::new(400.0_f32);
        slide.bind(card, AnimProp::TranslateY);
        let _ = runtime_world::effect(move || {
            fade.animate(TweenTo::new(1.0, Duration::from_millis(200)).ease_out());
            slide.animate(TweenTo::new(0.0, Duration::from_millis(200)).ease_out());
        });
        let hidden = Rc::new(StyleRules { opacity: Some(Tokenized::Literal(0.0)), ..Default::default() });
        view()
            .child(text().content("page"))
            .child(
                overlay()
                    .placement(ViewportPlacement::FullScreen)
                    .child(
                        view()
                            .style(hidden)
                            .on_handle(move |h| card.fill(h))
                            .child(text().content("Delete this item?")),
                    )
                    .build(),
            )
            .build()
    });
    let html = &page.html;

    assert!(html.contains("Delete this item?"), "{html}");
    // The portal root is pinned to the viewport and stacks above the page.
    assert!(
        html.contains(r#"<div style="position: fixed; inset: 0; display: grid; grid-template-columns: 1fr;" data-ssr-portal="""#),
        "portal root placed like the web backend's: {html}"
    );
    assert!(page.head_css.contains(css::PORTAL_ROOT_RESET), "{}", page.head_css);
    // The card is at its settled value, written inline over the sheet's
    // `opacity: 0`.
    assert!(html.contains("opacity:1"), "enter fade settled: {html}");
    assert!(html.contains("translate:0px 0px"), "enter slide settled: {html}");
    assert!(!html.contains("opacity:0;") && !html.contains("opacity:0\""), "{html}");
}

/// A page with no portal keeps its head byte-identical: the portal rule is
/// only added when a portal root was rendered.
#[test]
fn ssr_page_without_portal_has_no_portal_rule() {
    let page = backend_ssr::newcore::render_path("/", || view().child(text().content("plain")).build());
    assert!(!page.head_css.contains("data-ssr-portal"), "{}", page.head_css);
}
