//! A format-3 design drawn live in an app, on any backend
//! (`docs/design-live.md`).
//!
//! [`v3`] is the interpreter: a declarative definition drawn from the
//! framework's primitives, still (design-host's previews and the static
//! export) or live, patched by node id when a new revision arrives.
//! [`theme`] installs a resolved theme and [`sheet`] turns a definition's
//! sheets into style rules.

use std::cell::RefCell;
use std::collections::HashSet;

pub mod sheet;
pub mod theme;
pub mod v3;

std::thread_local! {
    static INTERNED: RefCell<HashSet<&'static str>> = RefCell::new(HashSet::new());
}

/// `id` as a `&'static str` for a `test_id`. Each distinct id is kept once
/// for the thread's life: a model's ids are stable and few (a screen), so
/// what is kept grows only with ids never seen before (Nicho's call,
/// 2026-12-14, over widening the Robot's `test_id` to owned strings).
pub(crate) fn intern(id: &str) -> &'static str {
    INTERNED.with(|set| {
        let mut set = set.borrow_mut();
        if let Some(found) = set.get(id) {
            return *found;
        }
        let kept: &'static str = Box::leak(id.to_string().into_boxed_str());
        set.insert(kept);
        kept
    })
}
