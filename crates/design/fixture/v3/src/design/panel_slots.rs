//! Hand-written functions [`super::panel`] calls. design-mcp writes this file once, as stubs, and never again: it's yours.

use runtime_core::declarative_fn;
#[allow(unused_imports)]
use super::panel::*;

/// Called by [`super::panel::Panel`].
#[declarative_fn]
pub fn export_csv(_arg0: String, _arg1: i32) {
    todo!("export_csv")
}

/// Go to the app route with this id (`"back"` goes back).
pub fn navigate(_arg0: &str) {
    todo!("navigate")
}
