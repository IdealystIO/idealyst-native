//! Functions the format-3 definitions call by path (`app::actions::archive`).

use runtime_core::declarative_fn;

/// Move a row to the archive.
#[declarative_fn]
pub fn archive(_id: String, _quiet: bool) {}

/// One number argument of each Rust type a definition passes: a literal is
/// written in it (`take_u32(3)`), and a prop must already have it.
#[declarative_fn]
pub fn take_u32(_n: u32) {}

#[declarative_fn]
pub fn take_i32(_n: i32) {}

#[declarative_fn]
pub fn take_f32(_n: f32, _all: Vec<f32>) {}
