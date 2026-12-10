//! Targets without window chrome to put a toolbar in: nothing is drawn.

use crate::ToolbarItem;

/// Never made: [`attach`] always answers `None`.
pub(crate) enum Native {}

impl Clone for Native {
    fn clone(&self) -> Self {
        match *self {}
    }
}

pub(crate) fn attach(_visible: bool) -> Option<Native> {
    None
}

pub(crate) fn apply(native: &Native, _items: Vec<ToolbarItem>) {
    match *native {}
}

pub(crate) fn set_visible(native: &Native, _visible: bool) {
    match *native {}
}

pub(crate) fn reserved_height(native: &Native) -> f32 {
    match *native {}
}

pub(crate) fn detach(native: &Native) {
    match *native {}
}
