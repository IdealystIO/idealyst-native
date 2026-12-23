//! Live setters on the server (spec 3868 §9.5, T-17): a signal written
//! during the render reaches the serialized markup through each prop's
//! update path. The write is staged while the tree mounts, so the create
//! calls see the old value and the render's flush applies the new one.

use runtime_shared::primitives::portal::ViewportPlacement;
use runtime_shared::primitives::link::LinkTarget;
use runtime_vocabulary::builders::{link, overlay, slider, text, text_area};
use runtime_world::signal;

/// Render `build` with a signal that starts at `before` and is written to
/// `after` once the tree is described.
fn render<T: 'static + Clone + PartialEq>(
    before: T,
    after: T,
    build: impl FnOnce(runtime_world::Signal<T>) -> runtime_scene::Element,
) -> String {
    backend_ssr::newcore::render_to_string(move || {
        let value = signal(before);
        let element = build(value);
        value.set(after);
        element
    })
}

#[test]
fn text_selectable_is_live() {
    let on = render(false, true, |s| text().content("x").selectable(move || s.get()).build());
    assert!(on.contains("user-select:text") || on.contains("user-select: text"), "{on}");
    let off = render(true, false, |s| text().content("x").selectable(move || s.get()).build());
    assert!(!off.contains("user-select"), "{off}");
}

#[test]
fn slider_range_and_step_are_live() {
    let html = render(1.0f32, 40.0, |s| slider().range(0.0, move || s.get()).step(move || s.get() / 4.0).build());
    assert!(html.contains("max=\"40\""), "{html}");
    assert!(html.contains("step=\"10\""), "{html}");
}

#[test]
fn link_url_and_target_are_live() {
    let html = render(false, true, |s| {
        link()
            .on_activate(|| {})
            .url(move || if s.get() { "/after".to_string() } else { "/before".to_string() })
            .target(move || if s.get() { LinkTarget::NewTab } else { LinkTarget::SameWindow })
            .build()
    });
    assert!(html.contains("href=\"/after\""), "{html}");
    assert!(html.contains("target=\"_blank\""), "{html}");
    assert!(html.contains("rel=\"noopener noreferrer\""), "{html}");
}

#[test]
fn text_area_placeholder_and_wrap_are_live() {
    let html = render(false, true, |s| {
        text_area()
            .placeholder(move || if s.get() { "after".to_string() } else { "before".to_string() })
            .wrap(move || !s.get())
            .build()
    });
    assert!(html.contains("placeholder=\"after\""), "{html}");
    assert!(html.contains("wrap=\"off\""), "{html}");
}

#[test]
fn overlay_placement_is_live() {
    let build = |p: ViewportPlacement| {
        render(ViewportPlacement::Center, p, |s| overlay().placement(move || s.get()).build())
    };
    let bottom = build(ViewportPlacement::Bottom);
    let fixed = backend_ssr::newcore::render_to_string(|| overlay().placement(ViewportPlacement::Bottom).build());
    assert_ne!(bottom, build(ViewportPlacement::Center));
    assert_eq!(bottom, fixed, "the moved overlay renders as one created there");
}
