//! Real-browser stacking of portal layers: what only a browser's
//! `z-index` and hit-testing can show. Run as `tests.rs`'s module docs
//! describe (`cargo test --target wasm32-unknown-unknown`).

use std::cell::RefCell;
use std::rc::Rc;

use runtime_scene::{realize, Registry};
use runtime_shared::primitives::overlay::BackdropMode;
use runtime_shared::primitives::portal::{PortalLayer, ViewportPlacement};
use runtime_shared::{Length, PointerEvents, StyleRules};
use runtime_vocabulary::builders::{overlay, view};
use runtime_vocabulary::StyleProp;
use runtime_world::World;
use wasm_bindgen_test::*;

use crate::WebBackend;

wasm_bindgen_test_configure!(run_in_browser);

fn harness() -> (Rc<RefCell<WebBackend>>, Rc<Registry<WebBackend>>, World) {
    let document = web_glue::dom::window().unwrap().document().unwrap();
    if let Some(prior) = document.get_element_by_id("app") {
        prior.remove();
    }
    let app = document.create_element("div").unwrap();
    app.set_id("app");
    document.body().unwrap().append_child(&app).unwrap();
    crate::scheduler::install_scheduler();
    let backend = Rc::new(RefCell::new(WebBackend::new("#app")));
    crate::install_global_self(&backend);
    let mut registry: Registry<WebBackend> = Registry::new();
    runtime_vocabulary::register_builtins(&mut registry);
    (backend, Rc::new(registry), World::new())
}

/// A 200×80 box that takes hits.
fn card() -> runtime_scene::Element {
    let px = |v: f32| Some(Length::Px(v).into());
    view()
        .style(StyleProp::Static(Rc::new(StyleRules {
            width: px(200.0),
            height: px(80.0),
            pointer_events: Some(PointerEvents::Auto),
            ..Default::default()
        })))
        .build()
}

/// CrewForge: a toast pushed while a drawer or modal was open drew under
/// it (dimmed by the modal's scrim, hidden by the drawer, never
/// dismissable) — portals stacked by mount order and the toast host
/// mounts first. A `Topmost` overlay mounted FIRST still takes the point
/// over a normal full-screen overlay with a `Dismiss` scrim mounted after
/// it, and its click-through strip lets the point beside its card through
/// to that scrim.
#[wasm_bindgen_test]
fn regression_a_topmost_overlay_stays_above_later_overlays() {
    let (backend, registry, world) = harness();
    let realized = world.enter(|| {
        let toasts = overlay()
            .placement(ViewportPlacement::Top)
            .backdrop(BackdropMode::None)
            .trap_focus(false)
            .click_through(true)
            .layer(PortalLayer::Topmost)
            .child(card())
            .build();
        let modal = overlay()
            .placement(ViewportPlacement::FullScreen)
            .backdrop(BackdropMode::Dismiss)
            .on_dismiss(|| {})
            .child(view().build())
            .build();
        realize(&backend, &registry, view().child(toasts).child(modal).build())
    });
    world.flush();
    let doc = web_glue::dom::window().unwrap().document().unwrap();
    // The toast host mounted first: the first portal root, holding its
    // content wrapper, holding the card.
    let toast_root = doc.query_selector("[data-portal-id]").unwrap().expect("the toast portal");
    let toast = toast_root
        .first_element_child()
        .and_then(|wrapper| wrapper.first_element_child())
        .expect("the toast card");
    let r = toast.get_bounding_client_rect();
    let hit = doc
        .element_from_point((r.x() + r.width() / 2.0) as f32, (r.y() + r.height() / 2.0) as f32)
        .expect("something at the toast");
    assert!(toast.contains(Some(&hit)), "the toast takes its own point, over the later modal");
    // Beside the card, the toast strip lets the point through to the
    // modal's scrim.
    let beside = doc
        .element_from_point((r.x() + r.width() + 40.0) as f32, (r.y() + r.height() / 2.0) as f32)
        .expect("something beside the toast");
    assert!(!toast.contains(Some(&beside)), "the strip beside the card is click-through");
    drop(realized);
}
