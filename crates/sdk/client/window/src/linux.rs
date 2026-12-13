//! Linux: the main `GtkWindow` (`runtime_shared::host::main_window`), on the
//! GTK host. GTK4 has no maximum size, no keep-above, no represented file
//! and no edited dot: those are no-ops, and `is_supported` says so. The GPU
//! host on Linux records no window, so it gets nothing here.

use std::path::Path;

use gtk4::glib;
use gtk4::prelude::*;
use runtime_shared::host::{main_window, NativeWindow};

use crate::policy::Limits;
use crate::{Capability, Size};

fn window() -> Option<gtk4::Window> {
    let Some(NativeWindow::Gtk(raw)) = main_window() else { return None };
    // SAFETY: the host records a live `GtkWindow *` and keeps it alive while
    // it is recorded; `from_glib_none` takes a reference of our own.
    Some(unsafe { glib::translate::from_glib_none(raw.as_ptr().cast::<gtk4::ffi::GtkWindow>()) })
}

pub(crate) fn set_title(title: &str) {
    if let Some(w) = window() {
        w.set_title(Some(title));
    }
}

pub(crate) fn set_edited(_edited: bool) {}

pub(crate) fn set_represented_file(_path: Option<&Path>) {}

/// The minimum only: GTK4 has no maximum size. `set_size_request` on the
/// window is the smallest its content may be, and GTK grows a smaller
/// window to it.
pub(crate) fn set_size_limits(limits: Limits) {
    let Some(w) = window() else { return };
    let (width, height) = limits.min.map_or((-1, -1), |Size { width, height }| {
        (width.round() as i32, height.round() as i32)
    });
    w.set_size_request(width, height);
}

pub(crate) fn set_resizable(on: bool) {
    if let Some(w) = window() {
        w.set_resizable(on);
    }
}

pub(crate) fn set_always_on_top(_on: bool) {}

pub(crate) fn minimize() {
    if let Some(w) = window() {
        w.minimize();
    }
}

pub(crate) fn maximize() {
    if let Some(w) = window() {
        w.maximize();
    }
}

/// GTK4 has no un-minimise: presenting the window brings it back.
pub(crate) fn restore() {
    let Some(w) = window() else { return };
    if w.is_maximized() {
        w.unmaximize();
    } else {
        w.present();
    }
}

pub(crate) fn supports(capability: Capability) -> bool {
    if window().is_none() {
        return false;
    }
    match capability {
        Capability::Title | Capability::SizeLimits | Capability::Resizable | Capability::MinimizeMaximize => true,
        Capability::RepresentedFile | Capability::Edited | Capability::MaxSize | Capability::AlwaysOnTop => false,
        // Answered by the crate from the full-screen seam.
        Capability::Fullscreen => false,
    }
}
