//! Full-screen Android shell for the wgpu render backend.
//!
//! Runs a whole idealyst app on Android phones and tablets with every
//! pixel drawn by `render-wgpu`, the Android counterpart of
//! `host-ios-gpu`. The CLI's generated Kotlin activity keeps owning the
//! `Activity`, deep links and the manifest; its JNI `attach(context,
//! root)` hands the root `ViewGroup` to [`attach`], which:
//!
//! 1. installs the main-Looper scheduler (from `backend-android-mobile`,
//!    whose `JNI_OnLoad` also routes `log` to logcat);
//! 2. fills the root with `io.idealyst.gpu.RustGpuView`, a `SurfaceView`
//!    shipped in this crate's `runtime/kotlin` and compiled into the APK
//!    by `idealyst build android`;
//! 3. creates the Vulkan surface when the view's surface first has a
//!    size, the `render_wgpu::Host` with the caller's painter (normally
//!    `NativeSkin::new(Platform::Android)`), and mounts the app with
//!    `render_wgpu::newcore::start`;
//! 4. draws from `Choreographer` frames, requested only while the scene
//!    asked for a redraw or an animation runs
//!    ([`host_phone_policy::frame_policy`]).
//!
//! Input and environment:
//! - Touches go to `Host::pointer_down/move/up/cancel`, one non-mouse
//!   [`render_api::PointerId`] per finger ([`motion_policy`],
//!   [`host_phone_policy::touch_ids_policy`]).
//! - The soft keyboard comes up while a text input has focus; the view is
//!   the IME's text editor and its edits become key events
//!   ([`ime_policy`]). The IME's inset, clipped to the view
//!   ([`insets_policy::keyboard_overlap`]), goes to
//!   `Host::set_system_keyboard_height` with the slide's duration
//!   ([`insets_policy::ImeReports`]), which drives `keyboard_inset()` and
//!   every `keyboard_avoiding_view`; the window is laid out edge to edge
//!   and neither resizes nor pans (API 30+). A hardware keyboard covers
//!   nothing.
//! - The keyboard is the focused field's: the view's `EditorInfo`
//!   (`inputType`, `imeOptions`) comes from `Host::focused_soft_keyboard`
//!   through the Android backend's table
//!   (`backend_android::editor_info_policy`), and the IME restarts when it
//!   changes ([`host_phone_policy::keyboard_traits_policy`]). Edits through
//!   the `InputConnection` are the soft keyboard's (`Host::soft_key`).
//! - While a field a screen share must not show is on screen
//!   (`Host::shows_sensitive_text`, under the manifest's
//!   `content_sensitivity`), the view is marked sensitive (Android 15+,
//!   through `backend_android::mark_view_sensitive`).
//! - A selection made by touch shows Android's floating text toolbar (a
//!   `TYPE_FLOATING` `ActionMode`) with the commands the engine offers
//!   (`Host::edit_menu`, [`menu_policy`]), placed over the selection; a
//!   picked item runs through `Host::run_edit_command`, and Back closing
//!   it reaches `Host::edit_menu_dismissed`.
//! - The window's bar and cutout insets, clipped to the view, are the
//!   safe area ([`insets_policy`]).
//! - System Back (button and gesture) goes to the app's back handlers:
//!   the stack navigators' pops, then `on_back`. The shell installs the
//!   Android backend's `SystemBack` (the one implementation on Android)
//!   before the app mounts, switches it on and off through
//!   `Host::set_system_back_hook`, and hands each Back to
//!   `render_wgpu::newcore::dispatch_system_back`; a Back nobody takes
//!   finishes the Activity as usual.
//! - The surface is destroyed when the app leaves the screen and
//!   recreated on return; the device, renderer and app survive it.

#![allow(clippy::new_without_default)]

pub mod ime_policy;
pub mod insets_policy;
pub mod menu_policy;
pub mod motion_policy;

#[cfg(target_os = "android")]
mod android;

#[cfg(target_os = "android")]
pub use android::{attach, GpuApp};

pub use render_wgpu::{NativeSkin, Painter};
