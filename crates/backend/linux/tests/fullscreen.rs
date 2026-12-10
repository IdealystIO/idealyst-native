//! `set_fullscreen` on GTK: the backend's setter fullscreens and
//! unfullscreens the host window.
//!
//! ## The bug this pins
//!
//! The GTK backend installed no full-screen setter, so `set_fullscreen`
//! did nothing on Linux while macOS and web obeyed it.
//!
//! ONE GTK `#[test]` in this binary (GTK is single-threaded; cargo runs each
//! `#[test]` on its own thread). The window is never shown: Xvfb has no
//! window manager to grant the state, and GTK records the request on an
//! unmapped window (`fullscreened`), which is what this reads.

#![cfg(target_os = "linux")]

use backend_linux::{gtk4, LinuxBackend};
use gtk4::prelude::*;
use runtime_vocabulary::caps::AppEnvOps;

#[test]
fn regression_gtk_set_fullscreen_reaches_the_host_window() {
    if gtk4::init().is_err() {
        eprintln!("SKIP: no display / GTK init failed");
        return;
    }
    let window = gtk4::Window::new();
    let backend = LinuxBackend::new(window.clone());
    let set = backend.fullscreen_setter().expect("GTK has a full-screen setter");
    assert!(!window.is_fullscreen());
    set(true);
    assert!(window.is_fullscreen(), "entered");
    set(true);
    assert!(window.is_fullscreen(), "idempotent");
    set(false);
    assert!(!window.is_fullscreen(), "left");
}
