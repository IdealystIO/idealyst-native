//! Stock kit renderer. The outer page owns the file picker and viewport.
//! Format-3 uploads draw through [`v3`], with design-live's interpreter.
//!
//! A project renderer is this app with one project's crate linked, so the
//! project's hand-written components draw as themselves
//! (docs/specs/3868-design-primitives.md §8.7). design-mcp generates its
//! crate, which calls `app_with` from its own `app`.
#[cfg(not(target_arch = "wasm32"))]
pub mod stock;
pub mod v3;
#[cfg(target_arch = "wasm32")]
mod web;
#[cfg(target_arch = "wasm32")]
pub use web::{app, app_with};
#[cfg(target_arch = "wasm32")]
pub fn register_scene_extensions<H: idealyst::AllCaps + 'static>(_: &mut idealyst::Registry<H>) {}
