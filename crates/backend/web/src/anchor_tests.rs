//! In-page anchors in a real browser (#3864): the anchor's `id` and the two
//! offsets land on the DOM (the browser's own `#name` jump reads them),
//! and `navigate("#team")` moves the real scroller so the anchor sits
//! under the sticky-header band, through the backend-neutral
//! `nav_anchor` path and real `getBoundingClientRect` frames. Run as
//! `tests.rs`'s module docs describe (`scripts/wasm-test-headless.sh`).

// idealyst-lint-disable-file prefer-ui-macro -- backend tests sit below `runtime-macros` (no dependency on it), so trees are built with the glue builders

use std::cell::RefCell;
use std::rc::Rc;

use runtime_scene::{realize, Registry};
use runtime_vocabulary::builders::{scroll_view, view};
use runtime_world::World;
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

async fn sleep_ms(ms: i32) {
    let promise = web_glue::js::Promise::new(&mut |resolve, _reject| {
        web_glue::dom::window()
            .unwrap()
            .set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, ms)
            .unwrap();
    });
    let _ = web_glue::JsFuture::new(&promise).await;
}

fn sized(el: &web_glue::dom::Element, height: &str) {
    let el: &web_glue::dom::HtmlElement = el.dyn_ref().unwrap();
    let _ = el.style().set_property("height", height);
    let _ = el.style().set_property("flex-shrink", "0");
}

#[wasm_bindgen_test]
async fn anchor_writes_id_and_offsets_and_navigate_scrolls_to_it() {
    let (backend, registry, world) = harness();
    let realized = world.enter(|| {
        let el = scroll_view()
            .scroll_padding_top(72.0)
            .child(view().build())
            .child(view().anchor("team").scroll_margin_top(8.0).build())
            .child(view().build())
            .build();
        realize(&backend, &registry, el)
    });
    world.flush();
    let document = web_glue::dom::window().unwrap().document().unwrap();
    let scroller: web_glue::dom::Element = realized.collect_nodes().pop().unwrap().dyn_into().unwrap();
    document.get_element_by_id("app").unwrap().append_child(&scroller).unwrap();
    let anchor = document.get_element_by_id("team").expect("the anchor's id is on the element");
    let scroller_html: &web_glue::dom::HtmlElement = scroller.dyn_ref().unwrap();
    assert_eq!(scroller_html.style().get_property_value("scroll-padding-top").unwrap(), "72px");
    let anchor_html: &web_glue::dom::HtmlElement = anchor.dyn_ref().unwrap();
    assert_eq!(anchor_html.style().get_property_value("scroll-margin-top").unwrap(), "8px");

    // A 200 px window over 900 px of intro, the 50 px section, and room
    // below it to scroll that far.
    sized(&scroller, "200px");
    sized(&anchor.previous_element_sibling().unwrap(), "900px");
    sized(&anchor, "50px");
    sized(&anchor.next_element_sibling().unwrap(), "2000px");
    assert_eq!(scroller.scroll_top(), 0);

    assert!(world.enter(|| runtime_vocabulary::handlers::navigate("#team")));
    sleep_ms(20).await;
    assert_eq!(
        scroller.scroll_top(),
        900 - 72 - 8,
        "the section sits under the band (anchor y {}, scroller y {})",
        anchor.get_bounding_client_rect().y(),
        scroller.get_bounding_client_rect().y(),
    );
    drop(realized);
}
