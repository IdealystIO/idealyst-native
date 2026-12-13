//! iOS boot: the app in the `UIView` a Swift host hands over.
//!
//! iOS does not start from `main`. The process belongs to the Swift host
//! (`UIApplicationMain`), and the app arrives as a `staticlib` whose C
//! entries the host calls: `ios_main(view)` from its view controller's
//! `viewDidLoad`, `ios_teardown()` from its `deinit`, and the two link
//! entries from its app delegate. [`ios_entry!`](crate::ios_entry) emits
//! those four entries over the functions here, so a crate's whole iOS
//! entry point is one line.
//!
//! The renderer follows the `gpu` feature: UIKit widgets
//! (`backend_ios::newcore::run_in_view`) without it, the GPU renderer
//! (`host_ios_gpu::run_in_view`, iOS native skin) with it. Both keep the
//! same four entries, so one Swift host serves either.
//!
//! The view controller carries two methods the backend calls through
//! `respondsToSelector:`: `applyFullscreen:` (a `.fullscreen(true)`
//! screen hides the status bar and home indicator) and
//! `applyPointerLock:` (`request_pointer_lock()`). Without them both
//! requests do nothing. The `pack` crate's Xcode template and the CLI's
//! generated host both implement them.

use std::cell::RefCell;
use std::ffi::{c_char, c_void, CStr};

use runtime_scene::Element;

use super::SceneExtensions;

#[cfg(not(feature = "gpu"))]
type Mounted = backend_ios::newcore::NewCoreApp;
#[cfg(feature = "gpu")]
type Mounted = host_ios_gpu::GpuApp;

thread_local! {
    /// The running app. It owns the world and the realized tree, so it
    /// must outlive `main` returning; [`teardown`] (and a second
    /// [`main`]) stops it.
    static APP: RefCell<Option<Mounted>> = const { RefCell::new(None) };
}

/// Mount `app` full size in `root_view`, after the builtins and `E`'s
/// scene extensions are registered. A mount already running is stopped
/// first, so a host that calls this twice gets one app.
///
/// Installs a panic hook that prints `RUST PANIC: …` to stderr (the
/// simulator's and the device's console), since a panic across the C
/// boundary otherwise aborts with no message.
///
/// # Safety
/// Main thread only. `root_view` must be a valid, non-null `UIView *`
/// that outlives the mount.
pub unsafe fn main<E: SceneExtensions>(root_view: *mut c_void, app: fn() -> Element) {
    std::panic::set_hook(Box::new(|info| eprintln!("RUST PANIC: {info}")));
    stop_running();
    let mounted = unsafe { mount::<E>(root_view, app) };
    APP.with(|slot| *slot.borrow_mut() = Some(mounted));
}

#[cfg(not(feature = "gpu"))]
unsafe fn mount<E: SceneExtensions>(root_view: *mut c_void, app: fn() -> Element) -> Mounted {
    // `run_in_view` does the idempotent installs (scheduler, logger, the
    // backend's global handle) before it registers and realizes.
    unsafe { backend_ios::newcore::run_in_view(root_view, E::register, app) }
}

#[cfg(feature = "gpu")]
unsafe fn mount<E: SceneExtensions>(root_view: *mut c_void, app: fn() -> Element) -> Mounted {
    // The skin names the platform, so `runtime_shared::platform()`
    // answers `Ios` as it does under UIKit.
    let skin = std::rc::Rc::new(host_ios_gpu::NativeSkin::new(runtime_shared::Platform::Ios));
    unsafe { host_ios_gpu::run_in_view(root_view, skin, super::registration::<E, _>(), app) }
}

/// Stop the running mount. Idempotent: nothing mounted, nothing done.
///
/// # Safety
/// Main thread only.
pub unsafe fn teardown() {
    stop_running();
}

fn stop_running() {
    if let Some(app) = APP.with(|slot| slot.borrow_mut().take()) {
        app.stop();
    }
}

/// The link that launched the app (a custom scheme or a universal link),
/// before [`main`]: recorded, and the navigators open its screen on their
/// first mount. A null, empty or non-UTF-8 `url` is no link.
///
/// # Safety
/// Main thread, before [`main`]. `url` is null or a valid NUL-terminated
/// C string.
pub unsafe fn launch_url(url: *const c_char) {
    if let Some(url) = unsafe { c_url(url) } {
        runtime_shared::inbound_link::launch(url);
    }
}

/// A link that arrived while the app runs: routed through the live
/// navigators, then flushed, since the host calls this outside every
/// framework handler.
///
/// # Safety
/// Main thread. `url` as for [`launch_url`].
pub unsafe fn open_url(url: *const c_char) {
    let Some(url) = (unsafe { c_url(url) }) else { return };
    #[cfg(not(feature = "gpu"))]
    backend_ios::newcore::deliver_inbound_link(url);
    #[cfg(feature = "gpu")]
    {
        runtime_shared::inbound_link::deliver(url);
        render_wgpu::newcore::schedule_flush();
    }
}

/// Borrow a non-empty UTF-8 string from a host C string.
unsafe fn c_url<'a>(url: *const c_char) -> Option<&'a str> {
    if url.is_null() {
        return None;
    }
    match unsafe { CStr::from_ptr(url) }.to_str() {
        Ok(s) if !s.is_empty() => Some(s),
        _ => None,
    }
}
