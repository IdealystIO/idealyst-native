//! Native Windows boot: the app in a Win32 top-level window.
//!
//! Sets the app's identity first (`AppConfig::bundle_id` as the
//! AppUserModelID, `name` as its display name): Windows shows toast
//! notifications only for an id it knows, and groups the app's taskbar
//! windows under it.
//!
//! Not done here: copying an SDK's runtime files (the webview SDK's
//! `WebView2Loader.dll`) next to the exe. A build script cannot see the
//! final exe directory reliably, so that stays a packaging step.

use runtime_scene::Element;

use super::{AppConfig, SceneExtensions, WINDOW_SIZE};

/// Boot the app into a Win32 window titled with the app's name, then exit
/// with the code the message loop returned.
/// `S` (the builtin set) is accepted for signature parity and ignored.
pub fn run<E: SceneExtensions, S: runtime_vocabulary::BuiltinSet>(
    app: impl FnOnce() -> Element + 'static,
    config: AppConfig,
) {
    host_win32::set_app_identity(config.bundle_id, config.name);
    let opts = host_win32::RunOptions {
        title: config.name.to_string(),
        width: WINDOW_SIZE.0 as i32,
        height: WINDOW_SIZE.1 as i32,
    };
    std::process::exit(host_win32::run_with(opts, super::registration::<E, _>(), app));
}
