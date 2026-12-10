//! Native Linux boot: the app in a GTK4 `ApplicationWindow`.
//!
//! `asset!` files resolve from `<exe dir>/assets`, then `<cwd>/assets`, so
//! `cargo run` from the project root finds them.

use runtime_scene::Element;

use super::{AppConfig, SceneExtensions, WINDOW_SIZE};

/// Boot the app into a GTK window titled with the app's name, then exit
/// with the code GTK's main loop returned.
/// `S` (the builtin set) is accepted for signature parity and ignored.
pub fn run<E: SceneExtensions, S: runtime_vocabulary::BuiltinSet>(
    app: impl FnOnce() -> Element + 'static,
    config: AppConfig,
) {
    let opts = host_gtk::RunOptions {
        title: config.name.to_string(),
        width: WINDOW_SIZE.0 as i32,
        height: WINDOW_SIZE.1 as i32,
    };
    std::process::exit(host_gtk::run_with(opts, super::registration::<E, _>(), app));
}
