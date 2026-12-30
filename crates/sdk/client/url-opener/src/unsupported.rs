//! No system URL handler on this target.

pub(crate) const SUPPORTED: bool = false;

/// A URL without a scheme has no page to resolve against here, and would
/// reach the system as a file path ([`crate::open`]).
pub(crate) const RESOLVES_RELATIVE: bool = false;

pub(crate) fn open(_url: &str) {}
