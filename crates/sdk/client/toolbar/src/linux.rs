//! The GTK4 leg: a `GtkHeaderBar` as the main window's titlebar.
//!
//! The window comes from `runtime_shared::host::main_window`, which only
//! the GTK host records (the GPU host's X11 or Wayland window has no
//! toolkit to put a header bar in, so nothing is drawn there). HeaderBar
//! is the GTK4 replacement for the deprecated `GtkToolbar` and the closest
//! match to macOS's `NSToolbar`: it replaces the default titlebar with a
//! widget row that still gets the window controls (close / minimize /
//! maximize) at the right.

use crate::ToolbarItem;
use gtk4::glib;
use gtk4::prelude::*;
use runtime_shared::host::{main_window, NativeWindow};

/// The header bar and the window it is the titlebar of.
#[derive(Clone)]
pub(crate) struct Native {
    headerbar: gtk4::HeaderBar,
    window: gtk4::Window,
}

/// Put a header bar on the main window. `None` without one.
pub(crate) fn attach(visible: bool) -> Option<Native> {
    let Some(NativeWindow::Gtk(raw)) = main_window() else {
        return None;
    };
    // SAFETY: the host records a live `GtkWindow *` and keeps it alive
    // while it is recorded; `from_glib_none` takes a reference of our own.
    let window: gtk4::Window = unsafe { glib::translate::from_glib_none(raw.as_ptr().cast::<gtk4::ffi::GtkWindow>()) };
    // Title buttons stay at the right; ours pack from the left.
    let headerbar = gtk4::HeaderBar::new();
    headerbar.set_show_title_buttons(true);
    headerbar.set_visible(visible);
    window.set_titlebar(Some(&headerbar));
    Some(Native { headerbar, window })
}

/// Replace the header bar's buttons.
pub(crate) fn apply(native: &Native, items: Vec<ToolbarItem>) {
    apply_items(&native.headerbar, items);
}

/// Show or hide the header bar.
pub(crate) fn set_visible(native: &Native, visible: bool) {
    native.headerbar.set_visible(visible);
}

/// The header bar is the titlebar, outside the content: nothing to reserve
/// in the tree.
pub(crate) fn reserved_height(_native: &Native) -> f32 {
    0.0
}

/// Give the window its default titlebar back, unless another header bar
/// has replaced this one.
pub(crate) fn detach(native: &Native) {
    if native.window.titlebar().as_ref() == Some(native.headerbar.upcast_ref::<gtk4::Widget>()) {
        native.window.set_titlebar(None::<&gtk4::Widget>);
    }
}

/// Wipe the HeaderBar's children and append fresh buttons from a
/// new items vec. Honors button labels + click callbacks + tooltips.
/// Separator / Space / FlexibleSpace items currently render as
/// fixed-width spacers — GTK HeaderBar doesn't have a true
/// separator item, but a `gtk::Box` with `width-request` matches
/// the visual intent.
fn apply_items(headerbar: &gtk4::HeaderBar, items: Vec<ToolbarItem>) {
    // Wipe existing children. HeaderBar lets us iterate via the
    // first_child / next_sibling chain (no direct children() in
    // GTK4 the way GTK3 had).
    let mut child = headerbar.first_child();
    while let Some(c) = child {
        let next = c.next_sibling();
        // `remove` accepts any descendant; safe to call on each
        // direct child regardless of which pack_start/end slot
        // it occupies.
        headerbar.remove(&c);
        child = next;
    }

    for item in items {
        match item {
            ToolbarItem::Button(btn) => {
                let label = btn.label.clone();
                let button = gtk4::Button::with_label(&label);
                if let Some(tooltip) = &btn.tooltip {
                    button.set_tooltip_text(Some(tooltip));
                }
                if let Some(cb) = btn.on_click {
                    button.connect_clicked(move |_| cb());
                }
                // Icon: GTK uses icon-name themed lookup (Freedesktop
                // icon spec). For v1 we leave icons unwired — the
                // SF Symbol names the macOS leaf uses don't translate
                // directly; mapping to standard icon-name strings
                // is a follow-up.
                let _ = btn.icon;
                headerbar.pack_start(&button);
            }
            ToolbarItem::Separator | ToolbarItem::Space => {
                let spacer = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
                spacer.set_width_request(8);
                headerbar.pack_start(&spacer);
            }
            ToolbarItem::FlexibleSpace => {
                // HeaderBar packs from start + end; a "flexible
                // space" effectively means "all subsequent items go
                // on the right". The cleanest approximation is to
                // pack a hexpanded empty box as the divider. Items
                // already packed via `pack_start` stay on the left;
                // we can't retroactively flip the next batch to
                // `pack_end` without restructuring. For v1 the
                // flexible space renders as an expanding spacer
                // packed at the start position — visually it pushes
                // following items to the right within the
                // HeaderBar's flex layout.
                let spacer = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
                spacer.set_hexpand(true);
                headerbar.pack_start(&spacer);
            }
        }
    }
}
