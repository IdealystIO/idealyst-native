//! `<img>` hints in a real browser (#3859): `srcset` / `sizes`, `loading`,
//! `fetchpriority` and `width` / `height` are on the element the mount
//! created. That they go on BEFORE `src` is `primitives::image::
//! create_hinted`'s statement order (`apply_hints`, then `apply_src`);
//! web-glue exposes no attribute list to observe it here. Run as
//! `tests.rs`'s module docs describe (`scripts/wasm-test-headless.sh`).

use std::cell::RefCell;
use std::rc::Rc;

use runtime_scene::{realize, Registry};
use runtime_shared::{FetchPriority, ImageLoading, ImageSize, ImageSrcSet};
use runtime_vocabulary::builders::image;
use runtime_world::{signal, World};
use wasm_bindgen_test::*;
use web_glue::JsCast;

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

#[wasm_bindgen_test]
fn img_carries_every_hint() {
    let (backend, registry, world) = harness();
    let realized = world.enter(|| {
        let el = image()
            .src("https://img.test/a-400.jpg")
            .srcset(
                ImageSrcSet::new()
                    .width("https://img.test/a-400.jpg", 400)
                    .width("https://img.test/a-800.jpg", 800)
                    .sizes("50vw"),
            )
            .loading(ImageLoading::Lazy)
            .fetch_priority(FetchPriority::High)
            .intrinsic_size((1600, 900))
            .build();
        realize(&backend, &registry, el)
    });
    world.flush();
    let img: web_glue::dom::Element = realized.collect_nodes().pop().unwrap().dyn_into().unwrap();
    assert_eq!(
        img.get_attribute("srcset").as_deref(),
        Some("https://img.test/a-400.jpg 400w, https://img.test/a-800.jpg 800w")
    );
    assert_eq!(img.get_attribute("sizes").as_deref(), Some("50vw"));
    assert_eq!(img.get_attribute("loading").as_deref(), Some("lazy"));
    assert_eq!(img.get_attribute("fetchpriority").as_deref(), Some("high"));
    assert_eq!(img.get_attribute("width").as_deref(), Some("1600"));
    assert_eq!(img.get_attribute("height").as_deref(), Some("900"));
    drop(realized);
}

#[wasm_bindgen_test]
fn a_live_intrinsic_size_rewrites_width_and_height() {
    let (backend, registry, world) = harness();
    let (realized, size) = world.enter(|| {
        let size = signal(ImageSize::new(640.0, 480.0));
        let el = image().src("https://img.test/b.jpg").intrinsic_size(size).build();
        (realize(&backend, &registry, el), size)
    });
    world.flush();
    let img: web_glue::dom::Element = realized.collect_nodes().pop().unwrap().dyn_into().unwrap();
    assert_eq!(img.get_attribute("width").as_deref(), Some("640"));
    world.enter(|| size.set(ImageSize::new(800.5, 600.0)));
    world.flush();
    assert_eq!(img.get_attribute("width").as_deref(), Some("801"), "HTML wants integers");
    assert_eq!(img.get_attribute("height").as_deref(), Some("600"));
    assert!(img.get_attribute("srcset").is_none() && img.get_attribute("loading").is_none());
    drop(realized);
}
