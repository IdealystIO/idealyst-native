//! Windows native shell for the wgpu render backend — embed a live
//! idealyst preview inside another idealyst app.
//!
//! The framework's `graphics` primitive on Windows
//! (`backend-windows`) is a DirectComposition visual; the
//! `GraphicsSurface` it hands to the `on_ready` callback carries it
//! as a `ComposedTarget` (a raw Win32 window handle is accepted as a
//! fallback). We take that `GraphicsSurface`, build a wgpu DX12
//! surface on the visual, spin up the `render_wgpu::Host` + `Renderer`,
//! realize the caller's UI into the embedding app's world
//! (`backend_windows::newcore::mounted_world`), and drive per-frame
//! paint via `runtime_shared::driver::render_loop` (the raf-backed
//! driver `host-win32` installs at boot). The wgpu adapter and device
//! are requested on a worker thread, so the embedding app keeps
//! pumping messages while DX12 starts.
//!
//! The returned [`WindowsHostHandle`] owns the wgpu objects and the
//! render-loop subscription; drop it (or pass it through the
//! `Graphics` primitive's `on_lost` callback) to tear everything
//! down. On `on_resize`, call [`WindowsHostHandle::resize`] with the
//! new physical-pixel size so the wgpu surface reconfigures.
//!
//! See `host-macos-desktop` for the AppKit sibling — same shape,
//! NSView/Metal instead of HWND/DX12.

#![allow(clippy::new_without_default)]

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
mod off_thread;

#[cfg(target_os = "windows")]
mod windows_impl;

#[cfg(target_os = "windows")]
pub use windows_impl::{mount, MountError, WindowsHostHandle};

#[cfg(target_os = "windows")]
pub use render_api::DeviceProfile;

// Re-export `render_wgpu::Painter` so consumers (Simulator
// components, future preview embeds) don't need a direct
// `render-wgpu` dep just to name the painter type. Mirrors the
// `host-web` / `host-macos-desktop` re-exports.
#[cfg(target_os = "windows")]
pub use render_wgpu::Painter;

// Non-Windows targets: empty crate. Lets consumers list
// `host-windows-desktop` as an unconditional dep without a
// `cfg(target_os = "windows")` gate at each call site — the actual
// mount path is only reachable when the `Graphics` primitive is
// wired to the Windows backend.
