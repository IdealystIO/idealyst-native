//! Browser test for the leaf's node builder: `build_map_element` returns a
//! web-glue `<iframe>` carrying the OpenStreetMap embed for the requested
//! point, with no inline size.
//!
//! Run with `cargo test -p maps-web --target wasm32-unknown-unknown` (the
//! workspace runner supplies web-glue's JS).

#![cfg(target_arch = "wasm32")]

use std::rc::Rc;

use maps_core::MapViewProps;
use wasm_bindgen_test::*;

wasm_bindgen_test_configure!(run_in_browser);

#[wasm_bindgen_test]
fn build_map_element_returns_the_embed_iframe() {
    let props = Rc::new(MapViewProps { lat: 37.7749, lon: -122.4194, zoom: 12.0 });
    let iframe = maps_web::build_map_element(&props);

    assert_eq!(iframe.tag_name().to_ascii_lowercase(), "iframe");
    let src = iframe.get_attribute("src").unwrap_or_default();
    assert!(src.starts_with("https://www.openstreetmap.org/export/embed.html?bbox="), "{src}");
    assert!(src.ends_with("&marker=37.7749,-122.4194"), "{src}");
    assert_eq!(iframe.get_attribute("loading").as_deref(), Some("lazy"));
    assert_eq!(iframe.get_attribute("referrerpolicy").as_deref(), Some("no-referrer"));
    assert_eq!(iframe.get_attribute("style").as_deref(), Some("border: 0"));
    assert_eq!(
        iframe.get_attribute("data-external-kind").as_deref(),
        Some("maps_core::MapViewProps")
    );
}
