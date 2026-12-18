//! Browser shell for the wgpu render backend.
//!
//! Sits behind a single async `mount(...)` entry. The caller is
//! whoever already owns a framework `Graphics` surface (the docs
//! Simulator component, future preview embeds, an `idealyst dev`
//! web-host shim). On `Graphics` `on_ready` they pass the surface +
//! a build closure here and forget about wgpu, pointer translation,
//! or render-loop bookkeeping.
//!
//! What this crate does, in order:
//!
//! 1. Extracts the underlying `HtmlCanvasElement` from the framework's
//!    `GraphicsSurface` (backend-web's `raw_window_handle::WebWindowHandle`
//!    id, matched by the canvas's `data-raw-handle` attribute).
//! 2. Runs the async wgpu init — instance, adapter, device, queue,
//!    surface configure. WebGL2-only — wgpu 22 unconditionally
//!    serializes `maxInterStageShaderComponents` into `requestDevice`,
//!    and modern Chrome rejects any non-undefined value for that
//!    field (the WebGPU spec removed it). The GL backend dodges the
//!    WebGPU code path entirely.
//! 3. Builds the `render_wgpu::Host` + `Renderer` and realizes the
//!    caller's `build_ui` closure into the embedding page's world.
//!    [`mount_with`] first installs the app's scene extensions (an SDK's
//!    `register`, as a boot entry's `register` argument does). The
//!    canvas gets a `data-native-parent` id, and the backend is made
//!    with it as its `render_api::native_view` parent, so an SDK can lay
//!    a platform element over the canvas (`webview`'s `<iframe>`).
//! 4. Starts a `runtime_shared::driver::render_loop` that draws one
//!    frame per `rAF` tick + advances the host's tween / momentum
//!    / caret state via `Host::tick`.
//! 5. Attaches `pointerdown` / `pointermove` / `pointerup` /
//!    `pointercancel` / `wheel` listeners to the canvas, translates
//!    each event to the `render_api` vocabulary (canvas-relative CSS
//!    px → logical px), and hands them to the host through
//!    `EventSink`. This is the parallel to `host-winit`'s
//!    `WindowEvent → EventSink` translation.
//!
//! The returned [`WebHostHandle`] owns everything: drop it (or call
//! [`WebHostHandle::resize`] on resize) from the caller's lifecycle
//! callbacks. `Drop` removes the JS listeners, cancels the render
//! loop, releases the wgpu surface + device + queue, and tears down
//! the host (which clears every reactive scope the embedded app
//! built).

#![allow(clippy::new_without_default)]

#[cfg(target_arch = "wasm32")]
mod web;

#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
mod pointer_ids;

#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
mod wheel;
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
mod keys;
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
mod sink_keyboard;

#[cfg(target_arch = "wasm32")]
pub use web::{mount, mount_with, MountError, WebHostHandle};

/// Alias of [`mount`] under its former name; kept so external call
/// sites spelling `mount_newcore` keep resolving.
#[cfg(target_arch = "wasm32")]
pub use web::mount as mount_newcore;

// Re-export the shapes consumers most often need so they can depend
// on `host-web` alone and not also pull `render-wgpu` / `render-api`
// directly. The Simulator-style consumer only needs `Painter` and
// `DeviceProfile`; richer integrations can still drop down to
// `render_wgpu::*` and `render_api::*` directly.
pub use render_api::DeviceProfile;
pub use render_wgpu::Painter;

// On non-wasm targets the crate is empty — the public surface
// requires `wasm-bindgen` / `web-sys` types that don't exist there.
// We leave it buildable so the workspace's `cargo check` from any
// host platform doesn't trip; anyone calling `mount` from non-wasm
// gets a compile error at the use site.
#[cfg(not(target_arch = "wasm32"))]
mod stub {
    // Intentionally empty.
}
