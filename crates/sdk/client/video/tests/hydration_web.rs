//! A server-rendered `Video` hydrates in place: the web leg takes the
//! server's `<video>` from the hydration cursor, so the video's later
//! siblings are adopted too instead of each diverging.
//!
//! REGRESSION (#3850): the web leg built its `<video>` straight from
//! `document`, never claiming the server node at the cursor. The cursor
//! stayed on it, every later sibling mismatched ("SSR/client diverge —
//! remounting just this subtree", 16 times on one page) and the remounts
//! landed under the wrong parents: a heading's text ended up inside an
//! empty sibling `<div>`, one letter per line.
//!
//! "Zero divergences" is checked as "no server element was replaced": a
//! divergence swaps the stale server node for a freshly built one, so
//! every element the server sent must still be in the document after
//! hydration, with none added.
//!
//! Run with `cargo test -p video --target wasm32-unknown-unknown` (the
//! workspace runner supplies web-glue's JS).

#![cfg(target_arch = "wasm32")]

use runtime_scene::Element;
use runtime_vocabulary::builders::{text, view};
use runtime_vocabulary::glue::IntoElement;
use video::prelude::*;
use wasm_bindgen_test::*;
use web_glue::dom::{window, Node};

wasm_bindgen_test_configure!(run_in_browser);

fn page() -> Element {
    view()
        .child(
            Video(VideoProps { source: url("/hero.mp4"), autoplay: true, loop_playback: true, ..Default::default() })
                .into_element(),
        )
        .child(view().child(view().build()).build())
        .child(text().content("Moran Group").build())
        .child(view().child(text().content("Since 1972").build()).build())
        .build()
}

fn elements(host: &web_glue::dom::Element) -> Vec<Node> {
    let list = host.query_selector_all("*").unwrap();
    (0..list.length()).filter_map(|i| list.item(i)).collect()
}

#[wasm_bindgen_test]
fn regression_video_hydration_shifts_every_later_sibling() {
    let ssr_html = backend_ssr::newcore::render_path_with("/", video::register, page).html;
    assert!(ssr_html.contains("<video"), "the server renders the real element: {ssr_html}");
    assert!(ssr_html.contains(r#"src="/hero.mp4""#), "with its URL: {ssr_html}");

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
    let served_video: Node = host.query_selector("video").unwrap().expect("server <video>").into();

    backend_web::newcore::hydrate_in("#app", video::register, page);

    let live = elements(&host);
    let video: Node = host.query_selector("video").unwrap().expect("a <video> after hydration").into();
    assert!(video.is_same_node(Some(&served_video)), "the web leg adopted the server's <video>");
    for (i, node) in served.iter().enumerate() {
        assert!(host.contains(Some(node)), "server element {i} was replaced: {}", host.inner_html());
    }
    assert_eq!(live.len(), served.len(), "no element built beside the adopted ones: {}", host.inner_html());
    backend_web::newcore::stop();
}
