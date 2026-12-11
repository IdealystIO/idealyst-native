//! GPU boot (the `gpu` feature): the app in a winit window, drawn by the
//! wgpu renderer with the macOS native skin.
//!
//! No `.app` bundle and no signing, the same as `idealyst run --macos
//! --gpu`. `asset!` files resolve from `<exe dir>/assets`, then
//! `<cwd>/assets`.

use std::rc::Rc;

use runtime_scene::Element;

use super::{AppConfig, SceneExtensions, WINDOW_SIZE};

/// Boot the app into a GPU-drawn window titled with the app's name.
/// `S` (the builtin set) is accepted for signature parity and ignored.
pub fn run<E: SceneExtensions, S: runtime_vocabulary::BuiltinSet>(
    app: impl FnOnce() -> Element + 'static,
    config: AppConfig,
) {
    let profile = host_winit::DeviceProfile {
        logical_size: WINDOW_SIZE,
        position: None,
        title: config.name.to_string(),
        // Follow the OS appearance, as the AppKit backend does.
        color_scheme: runtime_shared::ColorScheme::Auto,
    };
    // The skin names the platform the window runs on, so
    // `runtime_shared::platform()` branches as it would under AppKit.
    let skin = Rc::new(render_wgpu::NativeSkin::new(runtime_shared::Platform::MacOs));
    if let Err(e) = host_winit::run_with(profile, skin, super::registration::<E, _>(), app) {
        eprintln!("[{}] runtime error: {e:?}", config.name);
        std::process::exit(1);
    }
}
