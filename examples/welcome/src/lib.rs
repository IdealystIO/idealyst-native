//! `welcome` — three-act cinematic intro driven by springs + tweens
//! + a raf-driven sun/vignette/planet pulse.
//!
//! - Act 1: "Welcome to Idealyst" rises into a light frame.
//! - Act 2: frame washes dark, a warm sun blooms from the top-right.
//! - Act 3: subtitle materializes below the shuffled-up headline.
//!
//! Each animated property is an `AnimatedValue` bound to a `Ref` via
//! [`AnimatedValue::bind`] (or `bind_color` / `bind_gradient_stop` /
//! `bind_text_color`). The framework owns all per-platform dispatch —
//! this library is pure platform-agnostic Rust. The entry point is
//! `src/main.rs`, one `idealyst::entry!(welcome)` line whose shell the
//! target triple selects; the iOS / Android wrappers the CLI still
//! generates depend on this crate as an `rlib`.

mod brand;
mod color;
#[macro_use]
mod components;
mod app;
mod constants;
mod coordinator;
mod style_helpers;
mod typeface;

pub use app::app;

// The one registration hook. Every boot path calls it after
// `runtime_vocabulary::register_builtins`: `src/main.rs`'s `entry!`, the
// CLI-generated native wrappers, the SSR/SSG wrapper and `idealyst dev`'s
// recorder. A project that adds an SDK rendering its own element
// (codeblock, table, canvas, …) calls that SDK's `register` here, once;
// the SDK picks what each host can show, and `AllCaps` covers whatever
// capability it asks for. `idealyst lint` names an SDK you depend on but
// left out.
//
// Registration is mandatory for anything the tree renders: an
// unregistered payload panics at realize.
pub fn register_scene_extensions<H: idealyst::AllCaps + 'static>(
    _registry: &mut idealyst::Registry<H>,
) {
}

// Android entry: the generated Android wrapper's `attach` mounts
// `scene_app()` through `backend_android::newcore::start` (see
// crates/tools/build/android). `app()` already returns the scene
// `Element`, so this is a plain re-export shim with the conventional
// name.
pub fn scene_app() -> idealyst::Element {
    app()
}
