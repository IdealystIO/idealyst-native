//! A server-rendered `Svg` hydrates in place: the server writes the
//! host `<div>` the web leg builds, and the web leg takes it from the
//! hydration cursor, so the later siblings are adopted too instead of
//! each diverging.
//!
//! REGRESSION (#3850, shared with the video SDK): the web leg built its
//! node straight from `document`, never claiming the server node at the
//! cursor. The cursor stayed on it and every later sibling mismatched and
//! was rebuilt. A divergence swaps the stale server node for a fresh one,
//! so "no divergence" is checked as: every element the server sent is
//! still in the document after hydration, with none added.
//!
//! The server half runs natively (`cargo test -p svg`). The
//! hydration half needs a browser: `cargo test -p svg --target
//! wasm32-unknown-unknown` (the workspace runner supplies web-glue's JS).

use runtime_scene::Element;
use runtime_vocabulary::builders::{text, view};
use runtime_vocabulary::glue::IntoElement;
use svg::prelude::*;

fn page() -> Element {
    view()
        .child(Svg(SvgProps { markup: markup(r#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><rect width="4" height="4"/></svg>"#), ..Default::default() }).into_element())
        .child(view().child(view().build()).build())
        .child(text().content("After it").build())
        .build()
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn ssr_renders_the_node_the_web_leg_adopts() {
    let html = backend_ssr::newcore::render_path_with("/", svg::register, page).html;
    // The web leg fills the host with markup it never builds through the
    // backend, so the server's host must have no children for the cursor
    // to step over.
    assert!(html.contains(r#"data-external-kind="svg::SvgProps"></div>"#), "an empty host: {html}");
    assert!(html.contains("After it"), "later siblings follow: {html}");
}

#[cfg(target_arch = "wasm32")]
mod browser {
    use super::*;
    use wasm_bindgen_test::*;
    use web_glue::dom::{window, Node};
    use web_glue::JsCast;

    wasm_bindgen_test_configure!(run_in_browser);

    fn elements(host: &web_glue::dom::Element) -> Vec<Node> {
        let list = host.query_selector_all("*").unwrap();
        (0..list.length()).filter_map(|i| list.item(i)).collect()
    }

    #[wasm_bindgen_test]
    fn regression_svg_hydration_shifts_every_later_sibling() {
        let ssr_html = backend_ssr::newcore::render_path_with("/", svg::register, page).html;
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
        let served_node: Node = host.query_selector("[data-external-kind='svg::SvgProps']").unwrap().expect("server node").into();

        backend_web::newcore::hydrate_in("#app", svg::register, page);

        let adopted: Node = host.query_selector("[data-external-kind='svg::SvgProps']").unwrap().expect("the node after hydration").into();
        assert!(adopted.is_same_node(Some(&served_node)), "the web leg adopted the server's node: {}", host.inner_html());
        let drawing = adopted.unchecked_ref::<web_glue::dom::Element>().shadow_root().expect("the markup's shadow root");
        assert!(drawing.query_selector("svg").unwrap().is_some(), "the markup lands in the adopted host");
        for (i, node) in served.iter().enumerate() {
            assert!(host.contains(Some(node)), "server element {i} was replaced: {}", host.inner_html());
        }
        backend_web::newcore::stop();
    }
}
