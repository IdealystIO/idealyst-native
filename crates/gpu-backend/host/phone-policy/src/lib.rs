//! Platform-free decisions shared by the full-screen phone shells of the
//! wgpu render backend (`host-ios-gpu`, `host-android-gpu`).
//!
//! Each shell owns its platform glue (the view, the surface, the vsync
//! callback, the keyboard connection) and asks these modules what to do,
//! so the two platforms pace frames, size the surface, map fingers, turn
//! keyboard edits into key events, measure the keyboard, keep the
//! keyboard's look (layout, return key) and the edit menu in step with the
//! engine the same way.

pub mod device_request_policy;
pub mod edit_menu_policy;
pub mod frame_policy;
pub mod ime_raise_policy;
pub mod key_input_policy;
pub mod keyboard_policy;
pub mod keyboard_traits_policy;
pub mod touch_ids_policy;
pub mod viewport_policy;
