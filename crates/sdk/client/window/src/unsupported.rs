//! A target with no window to change: phones, the terminal, ESP.

use std::path::Path;

use crate::policy::{Limits, WindowState};
use crate::{Backdrop, Capability, Frame, Insets, SystemButtonPlacement};

pub(crate) fn set_title(_title: &str) {}
pub(crate) fn set_edited(_edited: bool) {}
pub(crate) fn set_represented_file(_path: Option<&Path>) {}
pub(crate) fn set_size_limits(_limits: Limits) {}
pub(crate) fn set_resizable(_on: bool) {}
pub(crate) fn set_always_on_top(_on: bool) {}
pub(crate) fn minimize() {}
pub(crate) fn maximize() {}
pub(crate) fn restore() {}

pub(crate) fn set_frame(_frame: Frame) -> Insets {
    Insets::default()
}

pub(crate) fn begin_drag(_x: f32, _y: f32) -> bool {
    false
}

/// No backdrop here.
pub(crate) fn set_backdrop(_backdrop: Backdrop) {}

/// No window here.
pub(crate) fn close() {}

/// Nothing to follow: the state signals keep their resting values.
pub(crate) fn watch() -> Option<WindowState> {
    None
}

pub(crate) fn set_system_button_placement(_placement: Option<SystemButtonPlacement>) -> Insets {
    Insets::default()
}

pub(crate) fn set_title_bar_color(_color: Option<runtime_shared::color::Rgba>) {}

pub(crate) fn supports(_capability: Capability) -> bool {
    false
}
