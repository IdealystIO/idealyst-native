//! Browser tests for the web `Svg` handler: the wrapper `<div>` holding
//! the markup in its shadow root (with nothing in it that runs script, and
//! its `<style>` styling only itself), the reactive markup effect, and the
//! `intrinsic_size` op reading the mounted `<svg>` through the host node.
//!
//! Run with `cargo test -p svg --target wasm32-unknown-unknown` (the
//! workspace runner supplies web-glue's JS; `wasm-pack test` cannot).

#![cfg(target_arch = "wasm32")]

use std::cell::Cell;
use std::rc::Rc;

use runtime_shared::Ref;
use runtime_vocabulary::glue::IntoElement;
use runtime_world::signal;
use svg::prelude::*;
use wasm_bindgen_test::*;
use web_glue::dom::{window, Element, ShadowRoot};
use web_glue::js::Promise;
use web_glue::{JsCast, JsFuture};

wasm_bindgen_test_configure!(run_in_browser);

async fn next_frames() {
    // Two timer turns: the mount's microtask flush, then layout.
    for _ in 0..2 {
        let promise = Promise::new(&mut |resolve, _| {
            window()
                .unwrap()
                .set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, 30)
                .unwrap();
        });
        JsFuture::from(web_glue::JsValue::from(promise)).await.unwrap();
    }
}

fn fresh_host() -> Element {
    let doc = window().unwrap().document().unwrap();
    backend_web::newcore::stop();
    if let Some(old) = doc.get_element_by_id("app") {
        old.remove();
    }
    let host = doc.create_element("div").unwrap();
    host.set_id("app");
    doc.body().unwrap().append_child(&host).unwrap();
    host
}

/// The wrapper's shadow root, which holds the drawing (`set_svg_markup`).
fn drawing(host: &Element) -> ShadowRoot {
    host.query_selector("[data-external-kind='svg::SvgProps']")
        .unwrap()
        .expect("the svg wrapper is mounted")
        .shadow_root()
        .expect("the markup's shadow root")
}

fn computed(el: &Element, property: &str) -> String {
    window().unwrap().get_computed_style(el).unwrap().unwrap().get_property_value(property).unwrap()
}

const SQUARE: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 48 32"><rect width="48" height="32" fill="red"/></svg>"#;
const WIDE: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="120px" height="20px"><rect width="120" height="20"/></svg>"#;

/// The mounted wrapper carries the markup and the external-kind marker,
/// and the bound handle's `intrinsic_size` reads the `<svg>` behind the
/// host node. The host node is a `web_glue::dom::Node`; an op that downcast it to any other type would get `None`
/// and silently report no size.
#[wasm_bindgen_test]
async fn mounts_markup_and_reads_intrinsic_size_through_the_host_node() {
    let host = fresh_host();
    let r: Ref<SvgHandle> = Ref::new();
    let r_app = r.clone();
    backend_web::newcore::start_in("#app", svg::register, move || {
        Svg(SvgProps { markup: markup(SQUARE), ..Default::default() })
            .bind(r_app.clone())
            .into_element()
    });
    next_frames().await;

    assert!(drawing(&host).query_selector("svg rect").unwrap().is_some(), "markup became DOM");
    let size = r.with(|h| h.intrinsic_size()).expect("ref filled at mount");
    assert_eq!(size, Some((48.0, 32.0)), "viewBox extents");
    backend_web::newcore::stop();
}

/// Reactive markup: a new string replaces the DOM and fires `on_load`; an
/// identical string is skipped (rewriting the markup would restart
/// the SVG's animations), and width/height attributes are the fallback
/// intrinsic size.
#[wasm_bindgen_test]
async fn reactive_markup_updates_and_skips_identical_markup() {
    let host = fresh_host();
    let loads = Rc::new(Cell::new(0u32));
    let r: Ref<SvgHandle> = Ref::new();
    let src = Rc::new(Cell::new(None));
    let (loads_app, r_app, src_app) = (loads.clone(), r.clone(), src.clone());
    backend_web::newcore::start_in("#app", svg::register, move || {
        let m = signal(SQUARE.to_string());
        src_app.set(Some(m));
        let loads = loads_app.clone();
        Svg(SvgProps {
            markup: markup(move || m.get()),
            on_load: Some(Rc::new(move || loads.set(loads.get() + 1))),
            ..Default::default()
        })
        .bind(r_app.clone())
        .into_element()
    });
    next_frames().await;
    assert_eq!(loads.get(), 1, "first render fires on_load once");
    let first_svg = drawing(&host).query_selector("svg").unwrap().expect("svg");

    let m = src.get().expect("signal created");
    m.set(SQUARE.to_string());
    backend_web::newcore::flush_sync();
    next_frames().await;
    assert_eq!(loads.get(), 1, "identical markup is not re-applied");
    let same_svg = drawing(&host).query_selector("svg").unwrap().expect("svg");
    assert!(same_svg.is_same_node(Some(&first_svg)), "the DOM was not rebuilt");

    m.set(WIDE.to_string());
    backend_web::newcore::flush_sync();
    next_frames().await;
    assert_eq!(loads.get(), 2, "new markup fires on_load again");
    assert_eq!(
        r.with(|h| h.intrinsic_size()).flatten(),
        Some((120.0, 20.0)),
        "width/height attributes (units stripped) when there is no viewBox"
    );
    backend_web::newcore::stop();
}

/// #4252: the markup went in as `innerHTML`, so an `onload`, an
/// `<image onerror>`, an HTML `<img onerror>` beside the `<svg>`, a
/// `javascript:` link or an `<iframe>` in a `<foreignObject>` ran script in
/// the app's page, where the native renderers run nothing. None of them
/// runs now, and the SVG itself still draws.
#[wasm_bindgen_test]
async fn regression_script_in_svg_markup_never_runs() {
    const HOSTILE: &str = concat!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10" onload="window.__svg_ran='onload'">"#,
        r#"<rect width="10" height="10" fill="currentColor" onclick="window.__svg_ran='onclick'"/>"#,
        r#"<image href="missing.png" onerror="window.__svg_ran='image onerror'"/>"#,
        r#"<a id="js" href=" JavaScript:void(window.__svg_ran='javascript href')"><circle r="1"/></a>"#,
        r#"<a id="anim"><animate attributeName="xlink:href" values="javascript:void(window.__svg_ran='animate')"/><circle r="1"/></a>"#,
        r#"<a id="web" href="https://example.com/"><circle r="1"/></a>"#,
        r#"<foreignObject><iframe srcdoc="<script>parent.__svg_ran='iframe'</script>"></iframe></foreignObject>"#,
        r#"<script>window.__svg_ran='script'</script>"#,
        r#"</svg><img src="missing.png" onerror="window.__svg_ran='img onerror'">"#,
    );
    let host = fresh_host();
    backend_web::newcore::start_in("#app", svg::register, || {
        Svg(SvgProps { markup: markup(HOSTILE), ..Default::default() }).into_element()
    });
    next_frames().await;
    let wrapper = drawing(&host);
    for sel in ["rect", "#js", "#anim"] {
        let init = web_glue::dom::MouseEventInit::new();
        init.set_bubbles(true);
        init.set_cancelable(true);
        let click: web_glue::dom::Event =
            web_glue::dom::MouseEvent::new_with_mouse_event_init_dict("click", &init).unwrap().unchecked_into();
        wrapper.query_selector(sel).unwrap().expect(sel).dispatch_event(&click).unwrap();
    }
    next_frames().await;
    next_frames().await;

    let ran = web_glue::js::Reflect::get(&window().unwrap(), &web_glue::JsValue::from_str("__svg_ran")).unwrap();
    assert!(ran.is_undefined(), "script ran from the markup: {:?}", ran.as_string());
    for gone in ["img", "iframe", "script", "foreignObject", "animate", "[onload]", "[onclick]", "[onerror]", "#js[href]"] {
        assert!(wrapper.query_selector(gone).unwrap().is_none(), "{gone} survived");
    }
    let rect = wrapper.query_selector("svg rect").unwrap().expect("the drawing stays");
    assert_eq!(rect.get_attribute("fill").as_deref(), Some("currentColor"));
    let web = wrapper.query_selector("#web").unwrap().expect("a web link stays");
    assert_eq!(web.get_attribute("href").as_deref(), Some("https://example.com/"));
    backend_web::newcore::stop();
}

/// #4308: the markup sat in the page's own DOM, where an SVG's `<style>` is
/// a stylesheet for the whole document. `* { outline: … }` outlined the app,
/// and one SVG's `.a` rule filled another SVG's `.a` shapes. On native,
/// usvg scopes the same CSS to its one SVG. Now it styles its own drawing
/// and nothing else, and `currentColor` still inherits from the page.
#[wasm_bindgen_test]
async fn regression_an_svg_style_never_styles_the_page() {
    const STYLED: &str = concat!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10">"#,
        r#"<style>* { outline: 5px solid red } .a { fill: rgb(255, 0, 0) }</style>"#,
        r#"<rect class="a" width="10" height="10"/></svg>"#,
    );
    const PLAIN: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10" overflow="visible"><rect class="a" width="10" height="10" fill="currentColor"/></svg>"#;
    let host = fresh_host();
    host.set_attribute("style", "color: rgb(0, 128, 0)").unwrap();
    backend_web::newcore::start_in("#app", svg::register, || {
        runtime_vocabulary::builders::view()
            .child(Svg(SvgProps { markup: markup(STYLED), ..Default::default() }).into_element())
            .child(Svg(SvgProps { markup: markup(PLAIN), ..Default::default() }).into_element())
            .child(runtime_vocabulary::builders::text().content("outside").build())
            .build()
    });
    next_frames().await;

    let doc = window().unwrap().document().unwrap();
    for (name, el) in [("body", doc.body().unwrap().unchecked_into::<Element>()), ("#app", host.clone())] {
        assert_eq!(computed(&el, "outline-style"), "none", "{name} is outlined by an SVG's <style>");
    }
    let all = host.query_selector_all("*").unwrap();
    for i in 0..all.length() {
        let el: Element = all.item(i).unwrap().unchecked_into();
        assert_eq!(computed(&el, "outline-style"), "none", "{} is outlined by an SVG's <style>", el.local_name());
    }
    let wrappers = host.query_selector_all("[data-external-kind='svg::SvgProps']").unwrap();
    assert_eq!(wrappers.length(), 2);
    let root_of = |i: u32| -> ShadowRoot {
        let w: Element = wrappers.item(i).unwrap().unchecked_into();
        w.shadow_root().expect("the markup's shadow root")
    };
    let styled_rect = root_of(0).query_selector("rect").unwrap().unwrap();
    let plain_rect = root_of(1).query_selector("rect").unwrap().unwrap();
    assert_eq!(computed(&styled_rect, "fill"), "rgb(255, 0, 0)", "the style styles its own SVG");
    assert_eq!(computed(&styled_rect, "outline-style"), "solid");
    assert_eq!(computed(&plain_rect, "fill"), "rgb(0, 128, 0)", "the other SVG keeps currentColor");
    assert_eq!(computed(&plain_rect, "outline-style"), "none", "nor reaches another SVG");
    let plain_svg = root_of(1).query_selector("svg").unwrap().unwrap();
    assert_eq!(computed(&plain_svg, "overflow"), "visible", "overflow=\"visible\" still lets it draw past its box");
    backend_web::newcore::stop();
}
