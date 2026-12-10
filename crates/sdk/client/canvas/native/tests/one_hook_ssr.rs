//! Regression: an app's one `register_scene_extensions` hook calls
//! `canvas_native::register`, and the SSR/SSG wrapper calls that hook with the
//! `Registry<SsrBackend>`. On that host the renderer's own handlers can't
//! run (no GPU, no platform view), so `register` must install canvas-core's
//! bare-`<canvas>` handler — the element the hydrating client adopts —
//! instead of the native placeholder (a `<div>`) or a GPU probe. Before it
//! read `HostOutput::Document`, an app needed a separate
//! `canvas_core::register_ssr` call in an SSR-only hook.
#![cfg(not(target_arch = "wasm32"))]

use canvas_core::{Canvas, CanvasProps};
use runtime_vocabulary::glue::IntoElement;

fn register_scene_extensions<H: runtime_vocabulary::AllCaps + 'static>(
    registry: &mut runtime_scene::Registry<H>,
) {
    canvas_native::register(registry);
}

#[test]
fn regression_one_hook_ssr_renders_a_canvas_element() {
    let page = backend_ssr::newcore::render_path_with("/", register_scene_extensions, || {
        Canvas(CanvasProps::default()).into_element()
    });
    assert!(page.html.contains("<canvas"), "SSR emits the adoptable <canvas>: {}", page.html);
}
