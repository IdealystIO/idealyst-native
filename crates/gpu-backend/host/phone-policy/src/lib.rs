//! Platform-free decisions shared by the full-screen phone shells of the
//! wgpu render backend (`host-ios-gpu`, `host-android-gpu`).
//!
//! Each shell owns its platform glue (the view, the surface, the vsync
//! callback, the keyboard connection) and asks these modules what to do,
//! so the two platforms pace frames, size the surface, map fingers and
//! turn keyboard edits into key events the same way.

pub mod frame_policy;
pub mod key_input_policy;
pub mod touch_ids_policy;
pub mod viewport_policy;
