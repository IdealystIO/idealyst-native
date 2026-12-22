//! A server-rendered `Canvas` hydrates in place: the web leg takes the
//! server's `<canvas>` from the hydration cursor, so the canvas's later
//! siblings are adopted too instead of each diverging.
//!
//! REGRESSION (#3850, shared with the video SDK): the web leg built its
//! `<canvas>` straight from `document`, never claiming the server node at
//! the cursor. The cursor stayed on it and every later sibling mismatched
//! and was rebuilt. A divergence swaps the stale server node for a fresh
//! one, so "no divergence" is checked as: every element the server sent
//! is still in the document after hydration, with none added.
//!
//! Run with `cargo test -p canvas-native --target wasm32-unknown-unknown`
//! (the workspace runner supplies web-glue's JS).

#![cfg(target_arch = "wasm32")]

use canvas_core::{Canvas, CanvasProps};
use runtime_scene::Element;
use runtime_vocabulary::builders::{text, view};
use runtime_vocabulary::glue::IntoElement;
use wasm_bindgen_test::*;
use web_glue::dom::{window, Node};

wasm_bindgen_test_configure!(run_in_browser);

fn page() -> Element {
    view()
        .child(Canvas(CanvasProps::default()).into_element())
        .child(view().child(view().build()).build())
        .child(text().content("After the canvas").build())
        .build()
}

fn elements(host: &web_glue::dom::Element) -> Vec<Node> {
    let list = host.query_selector_all("*").unwrap();
    (0..list.length()).filter_map(|i| list.item(i)).collect()
}

#[wasm_bindgen_test]
fn regression_canvas_hydration_shifts_every_later_sibling() {
    let ssr_html = backend_ssr::newcore::render_path_with("/", canvas_native::register, page).html;
    assert!(ssr_html.contains("<canvas"), "the server renders the real element: {ssr_html}");

    backend_web::newcore::stop();
    let doc = window().unwrap().document().unwrap();
    if let Some(old) = doc.get_element_by_id("app") {
        old.remove();
    }
    let host = doc.create_element("div").unwrap();
    host.set_id("app");
    host.set_inner_html(&ssr_html);
    doc.body().unwrap().append_child(&host).unwrap();
    let served = elements(&host);
    let served_canvas: Node = host.query_selector("canvas").unwrap().expect("server <canvas>").into();

    backend_web::newcore::hydrate_in("#app", canvas_native::register, page);

    let canvas: Node = host.query_selector("canvas").unwrap().expect("a <canvas> after hydration").into();
    assert!(canvas.is_same_node(Some(&served_canvas)), "the web leg adopted the server's <canvas>");
    for (i, node) in served.iter().enumerate() {
        assert!(host.contains(Some(node)), "server element {i} was replaced: {}", host.inner_html());
    }
    assert_eq!(elements(&host).len(), served.len(), "no element built beside the adopted ones: {}", host.inner_html());
    backend_web::newcore::stop();
}
