//! Full-screen iOS shell for the wgpu render backend.
//!
//! Runs a whole idealyst app on iPhone and iPad with every pixel drawn
//! by `render-wgpu`, the phone counterpart of `host-winit`. The CLI's
//! generated Swift host keeps owning `UIApplication`, the scene, deep
//! links, the splash and signing; it hands its root `UIView` to
//! [`run_in_view`], which:
//!
//! 1. installs the Apple run-loop scheduler and logger;
//! 2. fills the root view with a `CAMetalLayer`-backed view (edge to
//!    edge, under the status bar and home indicator);
//! 3. creates the wgpu Metal surface, the `render_wgpu::Host` with the
//!    caller's painter (normally `NativeSkin::new(Platform::Ios)`), and
//!    mounts the app with `render_wgpu::newcore::start`;
//! 4. draws from a `CADisplayLink`, only when the scene asked for a
//!    redraw or an animation is running (see [`frame_policy`]).
//!
//! Input and environment:
//! - Touches go to `Host::pointer_down/move/up/cancel`, one stable
//!   non-mouse [`render_api::PointerId`] per finger ([`touch_ids_policy`]).
//!   Drag-to-scroll, momentum and press states are the engine's.
//! - The software keyboard comes up while a text input has focus; the
//!   view adopts `UIKeyInput` and turns its edits into key events
//!   ([`key_input_policy`]). How much of the view the keyboard covers
//!   (`UIKeyboardWillChangeFrameNotification`, [`keyboard_policy`]) goes
//!   to `Host::set_system_keyboard_height` with the keyboard's own
//!   timing, which drives `keyboard_inset()` and every
//!   `keyboard_avoiding_view`; a hardware keyboard covers nothing.
//! - The keyboard is the focused field's: the view answers UIKit's
//!   `UITextInputTraits` (`keyboardType`, `textContentType`,
//!   `returnKeyType`, `isSecureTextEntry`…) from
//!   `Host::focused_soft_keyboard` through the iOS backend's table
//!   (`backend_apple_core::keyboard_traits`), and reloads its input views
//!   when they change ([`keyboard_traits_policy`]). Text typed while no
//!   hardware key is held is the on-screen keyboard's (`Host::soft_key`,
//!   [`key_input_policy::HeldPresses`]).
//! - `safeAreaInsets` feed `runtime_shared::set_safe_area_insets`, which
//!   the wgpu backend's safe-area padding reads.
//! - Rotation and resizes reconfigure the surface and push the new
//!   logical viewport ([`viewport_policy`]); the frame is drawn inside the
//!   layout pass so a rotation never shows a stretched frame.
//! - Backgrounding pauses the display link: iOS terminates apps that
//!   submit Metal work in the background.

#![allow(clippy::new_without_default)]

pub use host_phone_policy::{
    frame_policy, key_input_policy, keyboard_policy, keyboard_traits_policy, touch_ids_policy, viewport_policy,
};

#[cfg(target_os = "ios")]
mod ios;

#[cfg(target_os = "ios")]
pub use ios::{run_in_view, GpuApp};

pub use render_wgpu::{NativeSkin, Painter};
