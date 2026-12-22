//! The navigator outlet's two defaults laid out by a real browser (#3855).
//!
//! A: an outlet filling a bounded parent takes exactly the space left. B:
//! an outlet in a page scroller with a footer after it is as tall as its
//! screen and the footer follows; with the bounded default it collapsed
//! and the footer drew over the screen. Run as `tests.rs`'s module docs
//! describe (`scripts/wasm-test-headless.sh`).

use std::cell::RefCell;
use std::rc::Rc;

use runtime_scene::{realize, Registry};
use runtime_shared::primitives::navigator::Route;
use runtime_shared::{Length, StyleRules};
use runtime_vocabulary::builders::{navigator_outlet, scroll_view, swap_navigator, text, view};
use runtime_world::World;
use wasm_bindgen_test::*;
use web_glue::JsCast;

use crate::WebBackend;

wasm_bindgen_test_configure!(run_in_browser);

const HOME: Route<()> = Route::new("home", "/");
const VIEW_H: f64 = 400.0;
const HEADER_H: f32 = 50.0;
const FOOTER_H: f32 = 80.0;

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

fn height(h: f32) -> StyleRules {
    StyleRules { height: Some(Length::Px(h).into()), ..Default::default() }
}

/// A view of fixed height holding one text, found again by that text.
fn block(label: &'static str, h: f32) -> runtime_scene::Element {
    view().style(height(h)).child(text().content(label)).build()
}

/// The view holding the text `label`.
fn block_el(host: &web_glue::dom::Element, label: &str) -> web_glue::dom::Element {
    let mut stack = vec![host.clone()];
    while let Some(el) = stack.pop() {
        if el.first_element_child().is_none() && el.text_content().as_deref() == Some(label) {
            return el.parent_element().expect("the text's view");
        }
        let mut child = el.first_element_child();
        while let Some(c) = child {
            child = c.next_element_sibling();
            stack.push(c);
        }
    }
    panic!("no element with text {label}");
}

/// Realize a swap navigator with `layout` under a 300×400 host and
/// return the outlet height and the screen and footer tops relative to it.
fn lay_out(screen_h: f32, layout: fn() -> runtime_scene::Element) -> (f64, f64, Option<f64>) {
    let (backend, registry, world) = harness();
    let realized = world.enter(|| {
        let nav = swap_navigator(&HOME)
            .screen(HOME, move |_| block("screen", screen_h))
            .layout(layout)
            .build();
        realize(&backend, &registry, nav)
    });
    world.flush();
    let root = realized.collect_nodes().pop().expect("one root");
    let doc = web_glue::dom::window().unwrap().document().unwrap();
    let host = doc.create_element("div").unwrap();
    host.set_attribute("style", &format!("width:300px;height:{VIEW_H}px;display:flex;flex-direction:column"))
        .unwrap();
    host.append_child(&root).unwrap();
    doc.get_element_by_id("app").unwrap().append_child(&host).unwrap();
    let top = host.get_bounding_client_rect().top();
    let screen = block_el(&host, "screen");
    let outlet = screen.parent_element().expect("the outlet");
    let outlet_h = outlet.get_bounding_client_rect().height();
    let screen_top = screen.get_bounding_client_rect().top() - top;
    let footer_top = (host.text_content().unwrap_or_default().contains("footer"))
        .then(|| block_el(&host, "footer").get_bounding_client_rect().top() - top);
    drop(realized);
    (outlet_h, screen_top, footer_top)
}

fn bounded() -> runtime_scene::Element {
    view()
        .style(StyleRules { height: Some(Length::Percent(100.0).into()), ..Default::default() })
        .child(block("header", HEADER_H))
        .child(navigator_outlet())
        .build()
}

fn page_scroller() -> runtime_scene::Element {
    scroll_view()
        .style(StyleRules { height: Some(Length::Percent(100.0).into()), ..Default::default() })
        .child(navigator_outlet())
        .child(block("footer", FOOTER_H))
        .build()
}

#[wasm_bindgen_test]
fn a_bounded_outlet_fills_the_space_left_in_the_browser() {
    for screen_h in [100.0, 1000.0] {
        let (outlet_h, _, _) = lay_out(screen_h, bounded);
        assert_eq!(outlet_h, VIEW_H - HEADER_H as f64, "a {screen_h}px screen: the outlet fills under the header");
    }
}

#[wasm_bindgen_test]
fn regression_outlet_in_a_scroll_view_collapsed_to_zero_height() {
    let (outlet_h, screen_top, footer_top) = lay_out(1000.0, page_scroller);
    assert_eq!(outlet_h, 1000.0, "the outlet grows with its screen");
    assert_eq!(footer_top, Some(screen_top + 1000.0), "the footer follows the screen");

    let (outlet_h, _, footer_top) = lay_out(100.0, page_scroller);
    assert_eq!(outlet_h, VIEW_H - FOOTER_H as f64, "a short screen still fills the page");
    assert_eq!(footer_top, Some(VIEW_H - FOOTER_H as f64), "the footer sits at the bottom");
}
