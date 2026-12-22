//! The backend-independent half of `display: none`
//! ([`DisplayKind::None`](crate::DisplayKind)): which native views a
//! backend has hidden for it.
//!
//! Layout is shared (`runtime-layout` maps the style to Taffy's
//! `Display::None`, which zeroes the node and its subtree and takes it out
//! of its parent's flow). What layout can't do is take the view out of
//! hit-testing and the accessibility tree: a zero-size view is still in
//! VoiceOver's, TalkBack's and AccessKit's trees. So each native backend
//! also flips its toolkit's own "hidden" flag (UIKit and AppKit
//! `setHidden:`, Android `INVISIBLE`, GTK `set_visible(false)`), which in
//! every toolkit stops drawing, input and accessibility for the subtree.
//!
//! The same flag is set by other code: a portal container is hidden while
//! its screen is behind another (`set_portal_hidden`). A style re-apply on
//! that node must not show it again. So a backend un-hides only views IT
//! hid for `display: none`, which this tracker records. One tracker per
//! backend, keyed by whatever identifies a view there.

use std::hash::Hash;

use rustc_hash::FxHashSet;

use crate::StyleRules;

/// The views a backend hid for `display: none`. See the module docs.
#[derive(Debug)]
pub struct DisplayNoneTracker<K> {
    hidden: FxHashSet<K>,
}

impl<K> Default for DisplayNoneTracker<K> {
    fn default() -> Self {
        Self { hidden: FxHashSet::default() }
    }
}

impl<K: Hash + Eq> DisplayNoneTracker<K> {
    pub fn new() -> Self {
        Self::default()
    }

    /// Record the rules just applied to `key`'s view. Returns the hidden
    /// state the backend must set on the view, or `None` when nothing
    /// changes: `Some(true)` the first time the rules say `display: none`,
    /// `Some(false)` the first time they stop saying it on a view this
    /// tracker hid. A view hidden by something else is never un-hidden.
    pub fn update(&mut self, key: K, rules: &StyleRules) -> Option<bool> {
        if rules.is_display_none() {
            self.hidden.insert(key).then_some(true)
        } else {
            self.hidden.remove(&key).then_some(false)
        }
    }

    /// Whether `key`'s view is hidden for `display: none` now. Backends
    /// that draw and hit-test themselves (the GPU engine, the terminal)
    /// read this instead of a toolkit flag.
    pub fn is_hidden(&self, key: &K) -> bool {
        self.hidden.contains(key)
    }

    /// Drop a released view, so a later view with a reused key starts
    /// visible.
    pub fn forget(&mut self, key: &K) {
        self.hidden.remove(key);
    }

    /// Keep only the views `keep` says are still alive: for backends that
    /// sweep their per-view caches against the live set after a pass.
    pub fn retain(&mut self, mut keep: impl FnMut(&K) -> bool) {
        self.hidden.retain(|k| keep(k));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DisplayKind;

    fn rules(display: Option<DisplayKind>) -> StyleRules {
        StyleRules { display, ..Default::default() }
    }

    #[test]
    fn hides_once_and_shows_only_what_it_hid() {
        let mut t = DisplayNoneTracker::new();
        assert_eq!(t.update(1, &rules(None)), None, "a visible node stays untouched");
        assert_eq!(t.update(1, &rules(Some(DisplayKind::None))), Some(true));
        assert_eq!(t.update(1, &rules(Some(DisplayKind::None))), None, "already hidden");
        assert!(t.is_hidden(&1));
        assert_eq!(t.update(1, &rules(Some(DisplayKind::Flex))), Some(false));
        assert_eq!(t.update(1, &rules(None)), None, "already shown");
        assert!(!t.is_hidden(&1));
    }

    /// A portal container hidden by `set_portal_hidden` gets a style
    /// re-apply with no `display: none`: the tracker never hid it, so it
    /// must not show it.
    #[test]
    fn never_shows_a_view_something_else_hid() {
        let mut t = DisplayNoneTracker::new();
        assert_eq!(t.update(7, &rules(Some(DisplayKind::Grid))), None);
    }

    #[test]
    fn forget_resets_a_reused_key() {
        let mut t = DisplayNoneTracker::new();
        t.update(3, &rules(Some(DisplayKind::None)));
        t.forget(&3);
        assert_eq!(t.update(3, &rules(None)), None);
    }
}
