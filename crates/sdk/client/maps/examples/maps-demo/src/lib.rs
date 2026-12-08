//! `maps-demo` — one `MapView`, to try the `maps` SDK. On web the map is
//! the `maps-web` OpenStreetMap iframe, built through web-glue, so this app
//! builds in own mode (no wasm-bindgen CLI); on iOS it is a native
//! `MKMapView`.

use idea_ui::{install_idea_theme, light_theme, Stack, StackGap, StackPadding, Typography};
use maps::{MapView, MapViewProps};
use runtime_core::{ui, Element, IntoElement, Length, StyleRules};

/// SDK-handler registration seam: the maps payload handler for this target.
pub use maps::register as register_scene_extensions;

/// Android entry: the generated wrapper mounts `scene_app()`.
pub fn scene_app() -> Element {
    app()
}

/// The demo screen.
pub fn app() -> Element {
    install_idea_theme(light_theme());
    // The SDK sizes nothing itself: the author's style does.
    let map_box = StyleRules {
        width: Some(Length::pct(100.0).into()),
        height: Some(Length::Px(320.0).into()),
        ..Default::default()
    };
    // A third-party primitive is a plain constructor, so it is built here
    // and placed as a child below.
    let map = MapView(MapViewProps { lat: 37.7749, lon: -122.4194, zoom: 12.0 }).with_style(map_box).into_element();
    ui! {
        Stack(gap = StackGap::Md, padding = StackPadding::Xl) {
            Typography(content = "Maps".to_string(), kind = idea_ui::typography_kind::H1)
            Typography(content = "San Francisco, zoom 12".to_string())
            map
        }
    }
}
