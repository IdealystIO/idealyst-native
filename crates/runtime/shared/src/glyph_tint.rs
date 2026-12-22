//! The backend-independent half of a glyph primitive's tint: which colour
//! an `icon` or `activity_indicator` paints in.
//!
//! One rule on every backend, the one web gets from CSS for free:
//!
//! 1. the primitive's own `color` prop (`icon(X).color(..)`,
//!    `activity_indicator().color(..)`), else
//! 2. the `color` its own style sets (a sheet, a state or variant arm,
//!    a theme token), else
//! 3. the backend's default (web's `currentColor`, the theme text colour,
//!    the toolkit's own spinner colour).
//!
//! On web the SVG paints `currentColor` and an explicit prop is written as
//! the `fill`/`stroke` attribute, so the attribute beats the class's
//! `color` and the class beats the inherited one. Native toolkits have no
//! `currentColor`: their style pass never looked at an icon's or a
//! spinner's `color`, so a sheet could tint text but not a glyph, and
//! idea-ui had to resolve the style in Rust and pass the colour as a prop.
//! A style flip that drops the sheet's colour (a hover arm ending) must
//! bring back the default, not leave the last tint behind.
//!
//! Each native backend keeps one [`GlyphTints`] keyed by whatever
//! identifies a view there, registers glyph nodes at creation, and asks
//! [`GlyphTints::update`] after every style apply what to paint.

use std::hash::Hash;

use rustc_hash::FxHashMap;

use crate::{Color, StyleRules};

#[derive(Debug, Default)]
struct Entry {
    /// The `color` prop owns the tint: style passes leave it alone.
    explicit: bool,
    /// The colour the node's own style set at the last apply, resolved.
    sheet: Option<Color>,
}

/// What a backend paints a glyph in after a style apply. See the module
/// docs for the precedence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TintChange {
    /// Paint this colour (the node's own style sets it).
    Paint(Color),
    /// Paint the backend's default: the style stopped setting a colour.
    Default,
}

/// Per-backend record of the glyph nodes (icons, spinners) and where each
/// one's tint comes from. See the module docs.
#[derive(Debug)]
pub struct GlyphTints<K> {
    nodes: FxHashMap<K, Entry>,
}

impl<K> Default for GlyphTints<K> {
    fn default() -> Self {
        Self { nodes: FxHashMap::default() }
    }
}

impl<K: Hash + Eq> GlyphTints<K> {
    pub fn new() -> Self {
        Self::default()
    }

    /// Record a glyph node at creation. `explicit` is its `color` prop:
    /// with one, style passes never repaint it.
    pub fn register(&mut self, key: K, explicit: Option<&Color>) {
        self.nodes.insert(key, Entry { explicit: explicit.is_some(), sheet: None });
    }

    /// The `color` prop changed (`update_icon_color`): from now on the
    /// prop owns the tint. The backend paints the prop's colour itself.
    pub fn set_explicit(&mut self, key: K) {
        self.nodes.entry(key).or_default().explicit = true;
    }

    /// Record the rules just applied to `key`'s view and say what to
    /// paint, or `None` when nothing changes: the node is not a glyph,
    /// its prop owns the tint, or the resolved colour is the one already
    /// painted. Resolves `rules.color` here, so a theme re-apply that
    /// swaps a token's value repaints.
    pub fn update(&mut self, key: &K, rules: &StyleRules) -> Option<TintChange> {
        let entry = self.nodes.get_mut(key)?;
        if entry.explicit {
            return None;
        }
        let next = rules.color.as_ref().map(|c| c.resolve());
        if next == entry.sheet {
            return None;
        }
        entry.sheet = next.clone();
        Some(match next {
            Some(c) => TintChange::Paint(c),
            None => TintChange::Default,
        })
    }

    /// Whether `key` is a registered glyph node.
    pub fn contains(&self, key: &K) -> bool {
        self.nodes.contains_key(key)
    }

    /// Whether `key`'s `color` prop owns its tint.
    pub fn is_explicit(&self, key: &K) -> bool {
        self.nodes.get(key).is_some_and(|e| e.explicit)
    }

    /// The colour `key`'s own style sets, as of its last apply. For
    /// backends whose default is itself a cascade (GTK's ambient text
    /// colour) and that must re-resolve it later without a style apply.
    pub fn sheet_color(&self, key: &K) -> Option<&Color> {
        self.nodes.get(key).and_then(|e| e.sheet.as_ref())
    }

    /// Drop a released view, so a later view with a reused key starts
    /// fresh.
    pub fn forget(&mut self, key: &K) {
        self.nodes.remove(key);
    }

    /// Keep only the views `keep` says are still alive.
    pub fn retain(&mut self, mut keep: impl FnMut(&K) -> bool) {
        self.nodes.retain(|k, _| keep(k));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Tokenized;

    fn rules(color: Option<&str>) -> StyleRules {
        StyleRules {
            color: color.map(|c| Tokenized::Literal(Color(c.into()))),
            ..Default::default()
        }
    }

    fn paint(c: &str) -> Option<TintChange> {
        Some(TintChange::Paint(Color(c.into())))
    }

    #[test]
    fn the_sheet_colour_tints_a_glyph_without_a_prop() {
        let mut t = GlyphTints::new();
        t.register(1, None);
        assert_eq!(t.update(&1, &rules(Some("#ff0000"))), paint("#ff0000"));
        assert_eq!(t.update(&1, &rules(Some("#ff0000"))), None, "unchanged: nothing to repaint");
        assert_eq!(t.update(&1, &rules(Some("#00ff00"))), paint("#00ff00"), "a state arm swaps it");
        assert_eq!(t.sheet_color(&1), Some(&Color("#00ff00".into())));
    }

    #[test]
    fn dropping_the_sheet_colour_restores_the_default() {
        let mut t = GlyphTints::new();
        t.register(1, None);
        assert_eq!(t.update(&1, &rules(None)), None, "never tinted: the default is already painted");
        t.update(&1, &rules(Some("#ff0000")));
        assert_eq!(t.update(&1, &rules(None)), Some(TintChange::Default));
        assert_eq!(t.update(&1, &rules(None)), None);
    }

    #[test]
    fn the_prop_beats_the_sheet() {
        let mut t = GlyphTints::new();
        t.register(1, Some(&Color("#123456".into())));
        assert_eq!(t.update(&1, &rules(Some("#ff0000"))), None, "a create-time prop owns the tint");
        t.register(2, None);
        t.update(&2, &rules(Some("#ff0000")));
        t.set_explicit(2);
        assert!(t.is_explicit(&2));
        assert_eq!(t.update(&2, &rules(Some("#00ff00"))), None, "a later prop write owns it too");
    }

    #[test]
    fn unregistered_nodes_are_left_alone() {
        let mut t: GlyphTints<u64> = GlyphTints::new();
        assert_eq!(t.update(&7, &rules(Some("#ff0000"))), None);
        t.register(7, None);
        t.forget(&7);
        assert!(!t.contains(&7));
        assert_eq!(t.update(&7, &rules(Some("#ff0000"))), None);
    }
}
