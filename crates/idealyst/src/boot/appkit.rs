//! Native macOS boot: the app in an AppKit window.
//!
//! `host-appkit` owns the world, the scene registry, the flush driver and
//! the viewport source; this hands it the app and the app's scene
//! extensions, which run after the builtins (an unregistered SDK payload
//! panics at realize).
//!
//! `asset!` files resolve from the `.app` bundle's resources, then from
//! `<exe dir>/assets` and `<cwd>/assets`, so `cargo run` from the project
//! root finds them without a bundle step.

use runtime_scene::Element;

use super::{AppConfig, SceneExtensions, WINDOW_SIZE};

/// Boot the app into an AppKit window titled with the app's name.
/// `S` (the builtin set) is accepted for signature parity and ignored, as
/// on every native shell.
pub fn run<E: SceneExtensions, S: runtime_vocabulary::BuiltinSet>(
    app: impl FnOnce() -> Element,
    config: AppConfig,
) {
    let opts = host_appkit::RunOptions {
        title: config.name.to_string(),
        width: f64::from(WINDOW_SIZE.0),
        height: f64::from(WINDOW_SIZE.1),
    };
    if let Err(e) = host_appkit::run_with(app, opts, E::register) {
        eprintln!("[{}] runtime error: {e}", config.name);
        std::process::exit(1);
    }
}
