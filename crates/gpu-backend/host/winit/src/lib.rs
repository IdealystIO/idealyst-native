//! Winit native shell for the wgpu render backend.
//!
//! Translates `winit::event::WindowEvent` → the
//! [`render_api`] event vocabulary, owns the wgpu surface
//! (built from a winit `Window`), and drives
//! `render_wgpu::Renderer` per frame.
//!
//! Variant crates (`variant-phone`, `-tablet`, `-tv`) call [`run`] /
//! [`run_with`] with a [`DeviceProfile`].
//!
//! # Frame pacing
//!
//! While the window is in front, `raf_loop` and `after_animation_frame` run
//! once per display refresh (120 Hz on ProMotion): from a `CADisplayLink`
//! on macOS 14+, elsewhere from a timer at the current monitor's refresh
//! rate. Both follow the window to another monitor. An unfocused or covered
//! window is paced slower.
//!
//! A frame is drawn when the scene changes. Content that changed outside the
//! scene (a worker thread finished a texture an app draws) asks with
//! [`request_redraw`], from any thread, without waiting for a tick. It
//! redraws; it runs no app code. To run code on the main thread when another
//! thread is ready, await it in `runtime_shared::driver::spawn_detached`:
//! the waker wakes the event loop at once.
//!
//! # Input methods
//!
//! While a text field that takes an input method is focused (any but a
//! password, `render_wgpu::Host::ime_wanted`), the window's IME is on and
//! its candidate window follows the caret. winit's `Ime::Preedit` and
//! `Ime::Commit` go to `Host::ime_preedit` and `Host::ime_commit`. With the
//! IME on, plain typing still arrives as key presses; dead keys and CJK
//! input methods arrive as a composition.
//!
//! # Check runs
//!
//! For checking a build without the window getting in the user's way:
//!
//! ```text
//! IDEALYST_SCREENSHOT=out/shot.png IDEALYST_SCREENSHOT_DELAY_MS=2000 ./my-app
//! ```
//!
//! The app runs as usual (timers, async work, image loads, layout
//! callbacks), but its window is never shown and, on macOS, the app never
//! activates, so it takes no focus or keystrokes. After the delay
//! (3000 ms by default) the host draws the tree offscreen at the window's
//! size, writes the PNG and exits: status 0 when written, 1 when not, 2
//! for a malformed delay.

mod app;
mod async_executor;
mod check_run;
#[cfg(target_os = "macos")]
mod display_link;
mod gpu;
#[cfg(feature = "headless-robot")]
pub mod headless;
mod pacing;
mod scheduler;

pub use app::{on_main_loop_start, run, run_with, RunError};

/// Re-exports [`crate::run`] / [`crate::run_with`] under the
/// `host_winit::newcore::` path that existing callers and docs still use.
pub mod newcore {
    pub use crate::{run, run_with};
}

#[cfg(feature = "runtime-server")]
pub use app::run_runtime_server;

// The variant + user code consumes these via this crate so they
// don't need a direct dependency on `render-api`.
pub use render_api::DeviceProfile;

/// Ask the window for a new frame, from any thread. Does nothing before
/// [`run`] starts. A window behind another app's still draws at most 20
/// frames a second.
pub use render_wgpu::request_redraw;
