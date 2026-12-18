//! Web: the window is the browser's. The page can set its tab's title
//! (`document.title`); nothing else here reaches a browser window.

use std::path::Path;

use crate::policy::{Limits, WindowState};
use crate::{Backdrop, Capability, Frame, Insets, SystemButtonPlacement};

web_glue::import! {
    // 1 when there is a document to title.
    fn js_has_document() -> u32 = "() => typeof document !== 'undefined' ? 1 : 0";
    fn js_set_title(p: usize, l: usize) =
        "(p, l) => { document.title = G.str(p, l); }";
}

pub(crate) fn set_title(title: &str) {
    // SAFETY: the pointer and length name `title`'s bytes, live for the
    // call; the import only reads them.
    unsafe {
        if js_has_document() == 1 {
            js_set_title(title.as_ptr() as usize, title.len());
        }
    }
}

pub(crate) fn set_edited(_edited: bool) {}
pub(crate) fn set_represented_file(_path: Option<&Path>) {}
pub(crate) fn set_size_limits(_limits: Limits) {}
pub(crate) fn set_resizable(_on: bool) {}
pub(crate) fn set_always_on_top(_on: bool) {}
pub(crate) fn minimize() {}
pub(crate) fn maximize() {}
pub(crate) fn restore() {}

/// The browser owns the tab's frame.
pub(crate) fn set_frame(_frame: Frame) -> Insets {
    Insets::default()
}

pub(crate) fn begin_drag(_x: f32, _y: f32) -> bool {
    false
}

/// No backdrop here.
pub(crate) fn set_backdrop(_backdrop: Backdrop) {}

/// The browser owns the window.
pub(crate) fn close() {}

/// Nothing to follow: the state signals keep their resting values.
pub(crate) fn watch() -> Option<WindowState> {
    None
}

pub(crate) fn set_system_button_placement(_placement: Option<SystemButtonPlacement>) -> Insets {
    Insets::default()
}

pub(crate) fn set_title_bar_color(_color: Option<runtime_shared::color::Rgba>) {}

pub(crate) fn supports(capability: Capability) -> bool {
    capability == Capability::Title && unsafe { js_has_document() == 1 }
}
