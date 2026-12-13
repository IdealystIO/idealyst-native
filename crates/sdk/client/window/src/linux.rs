//! Linux: the main `GtkWindow` (`runtime_shared::host::main_window`), on the
//! GTK host. GTK4 has no maximum size, no keep-above, no represented file
//! and no edited dot: those are no-ops, and `is_supported` says so. The GPU
//! host on Linux records no window, so it gets nothing here.
//!
//! Frames: the content never runs under a GTK title bar, so the hidden
//! title bar is a slim header bar holding only the window controls (left
//! alone when the `toolbar` SDK's header bar is the title bar already), and
//! frameless is an undecorated window. A drag region hands the press to
//! `gdk::Toplevel::begin_move`.

use std::path::Path;

use gtk4::{gdk, glib};
use gtk4::prelude::*;
use runtime_shared::host::{main_window, NativeWindow};

use crate::policy::Limits;
use crate::{Backdrop, Capability, Frame, Insets, Size};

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

/// The widget name of the header bar this crate puts up for a hidden title
/// bar, so it takes down only its own.
const HEADER_NAME: &str = "window-sdk-hidden-title-bar";

pub(crate) fn set_frame(frame: Frame) -> Insets {
    let Some(w) = window() else { return Insets::default() };
    let ours = w.titlebar().is_some_and(|t| t.widget_name() == HEADER_NAME);
    match frame {
        Frame::Standard | Frame::Frameless => {
            if ours {
                w.set_titlebar(None::<&gtk4::Widget>);
            }
            w.set_decorated(frame == Frame::Standard);
        }
        Frame::HiddenTitleBar => {
            w.set_decorated(true);
            if w.titlebar().is_none() {
                let header = gtk4::HeaderBar::new();
                header.set_widget_name(HEADER_NAME);
                header.set_show_title_buttons(true);
                // An empty title: the bar shows only the window controls.
                header.set_title_widget(Some(&gtk4::Box::new(gtk4::Orientation::Horizontal, 0)));
                w.set_titlebar(Some(&header));
            }
        }
    }
    // The content never sits under a GTK title bar.
    Insets::default()
}

/// Hand the press to the compositor's window move, which runs until the
/// button goes up. GTK4 has no "time of the event being handled" to pass:
/// `CURRENT_TIME` asks for the move now, while the press is down.
pub(crate) fn begin_drag(x: f32, y: f32) -> bool {
    let Some(w) = window() else { return false };
    let Some(surface) = w.surface() else { return false };
    let Ok(toplevel) = surface.downcast::<gdk::Toplevel>() else { return false };
    let Some(pointer) = gtk4::prelude::WidgetExt::display(&w).default_seat().and_then(|seat| seat.pointer()) else { return false };
    toplevel.begin_move(&pointer, 1, f64::from(x), f64::from(y), gdk::CURRENT_TIME);
    true
}

/// No backdrop here.
pub(crate) fn set_backdrop(_backdrop: Backdrop) {}

pub(crate) fn supports(capability: Capability) -> bool {
    if window().is_none() {
        return false;
    }
    match capability {
        Capability::Title
        | Capability::SizeLimits
        | Capability::Resizable
        | Capability::MinimizeMaximize
        | Capability::Frame(_)
        | Capability::DragRegion => true,
        Capability::RepresentedFile
        | Capability::Edited
        | Capability::MaxSize
        | Capability::AlwaysOnTop
        | Capability::Backdrop(_) => false,
        // Answered by the crate from the full-screen seam.
        Capability::Fullscreen => false,
    }
}
