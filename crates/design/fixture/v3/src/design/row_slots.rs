//! Hand-written functions [`super::row`] calls. design-mcp writes this file once, as stubs, and never again: it's yours.

use runtime_core::declarative_fn;
use super::picker::{PickerOptionsItem, PickerOptionsItemKind};
#[allow(unused_imports)]
use super::row::*;

/// Called by [`super::row::Row`].
#[declarative_fn]
pub fn log_pick(_arg0: PickerOptionsItem, _arg1: PickerOptionsItemKind) {
    todo!("log_pick")
}

/// Go to the app route with this id (`"back"` goes back).
pub fn navigate(_arg0: &str) {
    todo!("navigate")
}

/// Called by [`super::row::Row`].
#[declarative_fn]
pub fn save(_arg0: String) {
    todo!("save")
}
