//! Browser test: a `code_block` line wider than its frame scrolls
//! sideways on the web, as the native handlers' scroll views do.
//!
//! Run with `cargo test -p codeblock --target wasm32-unknown-unknown` (the
//! workspace runner supplies web-glue's JS; `wasm-pack test` cannot).

#![cfg(target_arch = "wasm32")]

use codeblock::code_block;
use runtime_shared::Color;
use runtime_vocabulary::glue::IntoElement;
use wasm_bindgen_test::*;
use web_glue::dom::{window, HtmlElement};
use web_glue::js::Promise;
use web_glue::{JsCast, JsFuture, JsValue};

wasm_bindgen_test_configure!(run_in_browser);

/// The reported line (idealyst.io's Try it block): far wider than 240px.
const LONG: &str = "cargo install idealyst --index sparse+https://crates.idealyst.io/index/ --locked";

async fn next_frames() {
    for _ in 0..2 {
        let promise = Promise::new(&mut |resolve, _| {
            window()
                .unwrap()
                .set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, 30)
                .unwrap();
        });
        JsFuture::from(JsValue::from(promise)).await.unwrap();
    }
}

/// LumiTask #2869: the portable handler built a bare `<pre>`, so in a
/// frame that clips (a rounded panel with `overflow: hidden`) a long
/// line was cut off on the web while iOS, Android, macOS and GTK scroll
/// it. The block itself scrolls: its content is wider than its box and
/// it can be scrolled to the line's end.
#[wasm_bindgen_test]
async fn regression_a_long_code_line_scrolls_inside_a_clipping_frame() {
    let doc = window().unwrap().document().unwrap();
    if let Some(old) = doc.get_element_by_id("app") {
        old.remove();
    }
    let host = doc.create_element("div").unwrap();
    host.set_id("app");
    host.set_attribute("style", "width: 240px; overflow: hidden; display: flex; flex-direction: column").unwrap();
    doc.body().unwrap().append_child(&host).unwrap();

    backend_web::newcore::start_in("#app", codeblock::register, || {
        code_block(vec![(LONG.to_string(), Color("#333".into()))]).into_element()
    });
    next_frames().await;

    let pre: HtmlElement = doc
        .query_selector("#app pre")
        .unwrap()
        .expect("the block's <pre>")
        .dyn_into()
        .unwrap();
    assert!(pre.client_width() <= 240, "the block keeps its frame's width: {}", pre.client_width());
    assert!(
        pre.scroll_width() > pre.client_width() + 100,
        "the line is wider than the block: scrollWidth {} clientWidth {}",
        pre.scroll_width(),
        pre.client_width()
    );
    pre.set_scroll_left(10_000);
    assert!(
        pre.scroll_left() >= pre.scroll_width() - pre.client_width() - 1,
        "the block scrolls to the line's end: scrollLeft {} of {}",
        pre.scroll_left(),
        pre.scroll_width() - pre.client_width()
    );
}
