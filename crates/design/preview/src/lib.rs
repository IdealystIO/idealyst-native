//! Stock kit renderer. The outer page owns the file picker and viewport.
#[cfg(target_arch = "wasm32")]
mod web;
#[cfg(target_arch = "wasm32")]
pub use web::app;
#[cfg(target_arch = "wasm32")]
pub fn register_scene_extensions<H: idealyst::AllCaps + 'static>(_: &mut idealyst::Registry<H>) {}
