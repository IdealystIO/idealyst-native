use idealyst::{AllCaps, Registry};

/// Call this from the app's `register_scene_extensions`.
pub fn register<H: AllCaps + 'static>(registry: &mut Registry<H>) {
    // Web: say that a renderer for canvases will come later.
    #[cfg(target_arch = "wasm32")]
    registry.defer::<canvas_core::CanvasPrim>();

    // Everywhere else there is nothing to split, so register it now.
    #[cfg(not(target_arch = "wasm32"))]
    canvas_native::register(registry);
}
