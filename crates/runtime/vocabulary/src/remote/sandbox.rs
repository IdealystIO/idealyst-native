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

/// A set of names by path: `module_path::Name` for components,
/// `module_path::Type` for contexts. Built from crate names (every path in
/// the crate) or path prefixes. What a sandbox's component and context
/// allowlists are, and (later) a design palette.
///
/// The default is [`none`](Self::none): a set nobody filled in allows
/// nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComponentSet {
    /// `None`: every name.
    prefixes: Option<Vec<String>>,
}

impl Default for ComponentSet {
    fn default() -> ComponentSet {
        ComponentSet::none()
    }
}

impl ComponentSet {
    /// No names.
    pub fn none() -> ComponentSet {
        ComponentSet { prefixes: Some(Vec::new()) }
    }

    /// Every name: what an unsandboxed bundle reaches.
    pub fn all() -> ComponentSet {
        ComponentSet { prefixes: None }
    }

    /// Every name in these crates, by crate name as Rust spells it in a
    /// path (`idea_ui`, not `idea-ui`).
    pub fn crates<S: Into<String>>(crates: impl IntoIterator<Item = S>) -> ComponentSet {
        ComponentSet { prefixes: Some(crates.into_iter().map(Into::into).collect()) }
    }

    /// These names, and everything under them: `idea_ui::components::card`
    /// takes that module, `idea_ui::components::card::Card` that component.
    pub fn paths<S: Into<String>>(paths: impl IntoIterator<Item = S>) -> ComponentSet {
        ComponentSet::crates(paths)
    }

    /// This set with `other`'s names too.
    pub fn and(self, other: ComponentSet) -> ComponentSet {
        match (self.prefixes, other.prefixes) {
            (Some(mut a), Some(b)) => {
                a.extend(b);
                ComponentSet { prefixes: Some(a) }
            }
            _ => ComponentSet::all(),
        }
    }

    /// Whether `path` is in the set: equal to one of its prefixes, or under
    /// one at a `::` boundary (`idea_ui` takes `idea_ui::Card`, never
    /// `idea_ui_layout::Shell`).
    pub fn contains(&self, path: &str) -> bool {
        let Some(prefixes) = &self.prefixes else { return true };
        prefixes.iter().any(|p| path == p || path.strip_prefix(p.as_str()).is_some_and(|rest| rest.starts_with("::")))
    }

    /// Whether the set takes every name.
    pub fn is_all(&self) -> bool {
        self.prefixes.is_none()
    }
}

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
    fn a_crate_takes_its_own_paths_only() {
        let set = ComponentSet::crates(["idea_ui"]);
        assert!(set.contains("idea_ui::components::card::Card"));
        assert!(set.contains("idea_ui"));
        assert!(!set.contains("idea_ui_layout::Shell"), "a crate whose name starts the same");
        assert!(!set.contains("app::Checkout"));
        assert!(!ComponentSet::none().contains("idea_ui::Card"));
        assert!(ComponentSet::all().contains("anything::At::All"));
        assert!(!ComponentSet::default().contains("idea_ui::Card"), "the default allows nothing");
    }

    #[test]
    fn paths_take_a_module_or_one_component() {
        let set = ComponentSet::paths(["idea_ui::components::card::Card", "idea_ui::components::badge"]);
        assert!(set.contains("idea_ui::components::card::Card"));
        assert!(!set.contains("idea_ui::components::card::CardHeader"));
        assert!(set.contains("idea_ui::components::badge::Badge"));
        assert!(!set.contains("idea_ui::components::modal::Modal"));
        let both = ComponentSet::crates(["a"]).and(ComponentSet::crates(["b"]));
        assert!(both.contains("a::X") && both.contains("b::Y") && !both.contains("c::Z"));
        assert!(ComponentSet::none().and(ComponentSet::all()).is_all());
    }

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
