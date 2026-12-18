//! Which host a system Back reaching `RustSystemBack.nativeDispatch`
//! belongs to.
//!
//! The Kotlin class has one native method, so every Android host that
//! routes Back through it shares the one JNI export
//! (`jni_exports.rs`). This backend and the GPU shell
//! (`host-android-gpu`) mount into different worlds and flush through
//! different drivers, so each hands its own dispatcher to
//! [`claim`] when it installs `RustSystemBack`
//! (`imp::system_back::SystemBack::install`), and the export calls
//! [`dispatch`]. With no host claiming the route the Back is not consumed,
//! and Kotlin performs the platform default.
//!
//! A relaunched Activity installs its host before the old one is torn
//! down, so [`release`] clears the route only for the claim that made it:
//! the old host's teardown must not cut the new host off.
//!
//! Un-gated so the tests run on the host.

use std::cell::Cell;

/// A host's Back dispatcher: offer the Back to the app's handlers and
/// return whether one consumed it.
pub(crate) type Dispatch = fn() -> bool;

thread_local! {
    static ROUTE: Cell<Option<(u64, Dispatch)>> = const { Cell::new(None) };
    static NEXT_CLAIM: Cell<u64> = const { Cell::new(1) };
}

/// Route Back to `dispatch` from now on. Returns the claim id to hand
/// [`release`].
pub(crate) fn claim(dispatch: Dispatch) -> u64 {
    let id = NEXT_CLAIM.with(|n| {
        let id = n.get();
        n.set(id + 1);
        id
    });
    ROUTE.with(|r| r.set(Some((id, dispatch))));
    id
}

/// Stop routing Back for `claim`. A newer claim keeps the route.
pub(crate) fn release(claim: u64) {
    ROUTE.with(|r| {
        if matches!(r.get(), Some((id, _)) if id == claim) {
            r.set(None);
        }
    });
}

/// Offer a system Back to the host that claimed the route. `false` (the
/// platform default) when none has.
pub(crate) fn dispatch() -> bool {
    match ROUTE.with(Cell::get) {
        Some((_, dispatch)) => dispatch(),
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn consumes() -> bool {
        true
    }

    fn declines() -> bool {
        false
    }

    #[test]
    fn back_reaches_the_host_that_claimed_the_route() {
        assert!(!dispatch(), "no host: the platform default");
        let a = claim(consumes);
        assert!(dispatch());
        release(a);
        assert!(!dispatch(), "released: the platform default");
    }

    /// A relaunched Activity's host claims before the old host's teardown
    /// releases; the old release must leave the new route in place.
    #[test]
    fn regression_old_host_teardown_keeps_the_relaunched_hosts_back() {
        let old = claim(declines);
        let new = claim(consumes);
        release(old);
        assert!(dispatch(), "the newer host still receives Back");
        release(new);
        assert!(!dispatch());
    }
}
