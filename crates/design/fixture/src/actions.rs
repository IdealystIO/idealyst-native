//! Functions the format-3 definitions call by path (`app::actions::archive`).

use runtime_core::declarative_fn;

/// Move a row to the archive.
#[declarative_fn]
pub fn archive(_id: String, _quiet: bool) {}
