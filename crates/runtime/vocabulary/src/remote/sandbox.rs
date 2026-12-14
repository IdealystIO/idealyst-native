//! The tree side of a sandboxed bundle: what its decoded trees may build.
//!
//! `remote_host::remote::Sandbox` is the whole policy a sandboxed bundle
//! runs under; the loader enforces its engine side (fuel, memory, stack,
//! host functions, contexts) and hands this part to the decoder through the
//! bundle's [`Link::sandbox`](super::host::Link::sandbox). It is decided
//! where a tree is decoded:
//!
//! - an app component outside [`TreeSandbox::components`] doesn't build: the
//!   tree shows the denial in its place, as for a component the app doesn't
//!   have, and the bundle keeps running;
//! - a tree of more than [`TreeSandbox::max_tree_nodes`] nodes doesn't build,
//!   the same way;
//! - more than [`TreeSandbox::max_callbacks`] live callbacks across the
//!   bundle's trees stops the bundle ([`Link::quota`](super::host::Link::quota));
//! - the [`PrimPolicy`] is provided around every tree it decodes, for the
//!   mount handlers ([`crate::sandbox`]).

use std::cell::Cell;
use std::rc::Rc;

pub use crate::sandbox::PrimPolicy;

pub use crate::component_set::ComponentSet;

/// What one sandboxed bundle's trees may build, and the live count its
/// callback quota is checked against. One per bundle, shared by every tree
/// decoded from it.
pub struct TreeSandbox {
    /// The app components its trees may build.
    pub components: ComponentSet,
    /// What its trees may do with `link`, `image` and overlays.
    pub prims: Rc<PrimPolicy>,
    /// The most callbacks (handlers, getters, builders) the app may hold
    /// for it at once, across all its trees.
    pub max_callbacks: usize,
    /// The most nodes one decoded tree may have.
    pub max_tree_nodes: usize,
    live_callbacks: Cell<usize>,
}

impl TreeSandbox {
    pub fn new(components: ComponentSet, prims: PrimPolicy, max_callbacks: usize, max_tree_nodes: usize) -> TreeSandbox {
        TreeSandbox { components, prims: Rc::new(prims), max_callbacks, max_tree_nodes, live_callbacks: Cell::new(0) }
    }

    /// The callbacks the app holds for this bundle right now.
    pub fn live_callbacks(&self) -> usize {
        self.live_callbacks.get()
    }

    /// One more held; `false` once that is over the quota.
    pub(crate) fn hold_callback(&self) -> bool {
        let n = self.live_callbacks.get() + 1;
        self.live_callbacks.set(n);
        n <= self.max_callbacks
    }

    pub(crate) fn release_callback(&self) {
        self.live_callbacks.set(self.live_callbacks.get().saturating_sub(1));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_callback_count_is_checked_against_the_quota() {
        let sb = TreeSandbox::new(ComponentSet::none(), PrimPolicy::default(), 2, 10);
        assert!(sb.hold_callback() && sb.hold_callback());
        assert!(!sb.hold_callback(), "the third is over");
        sb.release_callback();
        sb.release_callback();
        assert_eq!(sb.live_callbacks(), 1);
    }
}
