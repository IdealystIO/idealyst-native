//! Hit slop: which view a press that lands just outside its box goes to.
//!
//! A view's style can say its tap area reaches past its box
//! ([`StyleRules::hit_slop_top`] and its siblings, `min_hit_size`). The
//! fields never change layout, painting, scroll extents, accessibility
//! frames or `on_layout` reports; they only decide a press's target. Each
//! backend asks [`resolve`] when a primary press begins and, when it
//! answers, delivers the press as if the finger had landed at
//! [`SlopPress::at`] on that view's own box. This module is pure Rust: a
//! backend describes its view tree through [`HitSlopTree`] and keeps the
//! platform parts (hit testing, delivery) to itself.
//!
//! ## The rules
//!
//! A **press owner** is a node that acts on a press (a pressable, button,
//! link, toggle, text field, focusable view, a view with `on_touch`). The
//! **owner at a point** is the nearest press owner at or above whatever an
//! ordinary hit test finds there.
//!
//! - **Reach.** On each side the tap area reaches past the box by the
//!   larger of that side's `hit_slop_*` and half of what the box lacks of
//!   `min_hit_size` on that axis, at least 0 and at most
//!   [`MAX_HIT_REACH_PX`]. Only absolute lengths count; `Percent`, `Auto`,
//!   `FitContent` and `Full` are 0.
//! - **Own box first.** A view's own box beats another view's slop. If the
//!   point has an owner, slop applies only to views inside that owner, so a
//!   small button inside a pressable row beats the row.
//! - **Non-owners don't block.** Text, images and plain views over the
//!   point don't stop slop, unless they cover the view itself (see the
//!   probe point below).
//! - **Nearest wins.** Where several tap areas cover the point, the view
//!   whose box is nearest (straight-line distance) wins, so a gap between
//!   two controls splits down the middle. An equal distance goes to the
//!   box with the smaller top, then the smaller left. If the nearest can't
//!   take the press, the next nearest is tried.
//! - **Clipping.** Slop reaches past ancestors that don't clip and never
//!   outside an ancestor that does (`overflow: hidden`, any scroller's
//!   viewport). The view's own `overflow` doesn't limit its slop.
//! - **Probe point.** A slop press counts as a press at the touch point
//!   moved into the view's box, a quarter of the shorter side in from the
//!   edges ([`probe_point`]). If the owner there isn't the view (something
//!   covers it, `pointer_events: None` lets the press through, a nested
//!   control sits there), the view gets no slop press.
//! - **Layers.** Slop stays within its layer: the app's root, or one
//!   portal's content. Pressing beside a popover dismisses it however much
//!   slop its edge buttons have.
//!
//! All rects and points share one space, in logical px. [`HitRect`]
//! contains its top and left edges, not its bottom and right.

use crate::style::{Length, StyleRules};
use crate::touch::TouchPoint;

/// The most a tap area reaches past a box on one side, in logical px.
pub const MAX_HIT_REACH_PX: f32 = 64.0;

/// A box in the shared coordinate space, in logical px.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HitRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl HitRect {
    pub fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self { x, y, width, height }
    }

    /// Whether `p` is inside: the top and left edges count, the bottom and
    /// right edges don't.
    pub fn contains(&self, p: TouchPoint) -> bool {
        p.x >= self.x && p.x < self.x + self.width && p.y >= self.y && p.y < self.y + self.height
    }

    /// Straight-line distance from `p` to the nearest point of the box; 0
    /// inside or on its edge.
    pub fn distance_to(&self, p: TouchPoint) -> f32 {
        let dx = (self.x - p.x).max(p.x - (self.x + self.width)).max(0.0);
        let dy = (self.y - p.y).max(p.y - (self.y + self.height)).max(0.0);
        dx.hypot(dy)
    }
}

/// A view's slop, resolved from its style. Sides and `min_size` are px,
/// never negative; the cap applies in [`HitSlop::reach`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HitSlop {
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
    pub left: f32,
    pub min_size: f32,
}

/// An absolute length in px, or 0 for anything else (and for a negative
/// or non-finite value).
fn absolute_px(l: Option<&crate::style::Tokenized<Length>>) -> f32 {
    match l.map(|t| t.resolve()) {
        Some(Length::Px(v)) if v.is_finite() && v > 0.0 => v,
        _ => 0.0,
    }
}

impl HitSlop {
    /// The slop `rules` ask for. `None` when no field is set or every one
    /// resolves to 0, so a backend can skip the view.
    pub fn of(rules: &StyleRules) -> Option<HitSlop> {
        let slop = HitSlop {
            top: absolute_px(rules.hit_slop_top.as_ref()),
            right: absolute_px(rules.hit_slop_right.as_ref()),
            bottom: absolute_px(rules.hit_slop_bottom.as_ref()),
            left: absolute_px(rules.hit_slop_left.as_ref()),
            min_size: absolute_px(rules.min_hit_size.as_ref()),
        };
        let any = slop.top > 0.0 || slop.right > 0.0 || slop.bottom > 0.0 || slop.left > 0.0 || slop.min_size > 0.0;
        any.then_some(slop)
    }

    /// The tap area of a view whose box is `own`: the box grown on each
    /// side by the larger of that side's slop and half of what the box
    /// lacks of `min_size` on that axis, between 0 and
    /// [`MAX_HIT_REACH_PX`].
    pub fn reach(&self, own: HitRect) -> HitRect {
        let lack = |extent: f32| ((self.min_size - extent) / 2.0).max(0.0);
        let (lack_x, lack_y) = (lack(own.width), lack(own.height));
        let side = |slop: f32, lack: f32| slop.max(lack).clamp(0.0, MAX_HIT_REACH_PX);
        let (top, right) = (side(self.top, lack_y), side(self.right, lack_x));
        let (bottom, left) = (side(self.bottom, lack_y), side(self.left, lack_x));
        HitRect {
            x: own.x - left,
            y: own.y - top,
            width: own.width + left + right,
            height: own.height + top + bottom,
        }
    }
}

/// The point a slop press counts as: `p` moved into `own`, a quarter of
/// the shorter side in from each edge. A point already that far inside
/// stays where it is. The inset keeps the point inside a pill's rounded
/// ends (a corner at a quarter of the shorter side is inside a radius of
/// half of it).
pub fn probe_point(own: HitRect, p: TouchPoint) -> TouchPoint {
    let inset = own.width.min(own.height).max(0.0) / 4.0;
    let clamp = |v: f32, lo: f32, extent: f32| {
        let (lo, hi) = (lo + inset, lo + extent - inset);
        v.max(lo).min(hi.max(lo))
    };
    TouchPoint::new(clamp(p.x, own.x, own.width), clamp(p.y, own.y, own.height))
}

/// What an ordinary hit test (no slop) finds at a point.
#[derive(Clone, Debug, PartialEq)]
pub struct HitAt<N> {
    /// The nearest press owner at or above the hit node, if any.
    pub owner: Option<N>,
    /// The layer the hit node is in: the app's root or one portal's
    /// content.
    pub layer: N,
}

/// A press owner with slop.
#[derive(Clone, Debug, PartialEq)]
pub struct SlopCandidate<N> {
    pub node: N,
    /// The view's own box.
    pub own: HitRect,
    pub slop: HitSlop,
}

/// A backend's view tree, as far as [`resolve`] needs it.
pub trait HitSlopTree {
    type Node: Clone + PartialEq;
    /// The ordinary hit test, without slop. `None`: nothing there.
    fn hit_at(&self, p: TouchPoint) -> Option<HitAt<Self::Node>>;
    /// Press owners with slop. May leave out any whose reach misses `p`.
    fn candidates(&self, p: TouchPoint) -> Vec<SlopCandidate<Self::Node>>;
    /// The layer `n` is in, as [`HitAt::layer`] names it.
    fn layer_of(&self, n: &Self::Node) -> Option<Self::Node>;
    /// `a` is a proper ancestor of `n`.
    fn is_ancestor(&self, a: &Self::Node, n: &Self::Node) -> bool;
    /// A clipping ancestor of `n` (not `n`) leaves `p` outside its box.
    fn clipped_at(&self, n: &Self::Node, p: TouchPoint) -> bool;
}

/// A press that goes to a view through its slop.
#[derive(Clone, Debug, PartialEq)]
pub struct SlopPress<N> {
    pub node: N,
    /// The probe point: where the press counts as landing, on the view's
    /// own box.
    pub at: TouchPoint,
}

/// The view a press at `p` goes to through its slop, or `None` when the
/// ordinary hit test decides (also when nothing is under `p` at all).
///
/// Asks for candidates first and returns early when none's tap area
/// covers `p`; a candidate whose own box holds `p` is left out. Then the
/// ordinary hit test, and the covering candidates nearest first: the first
/// in the hit's layer, inside the point's owner if it has one, not clipped
/// at `p`, and the owner at its probe point.
pub fn resolve<T: HitSlopTree>(tree: &T, p: TouchPoint) -> Option<SlopPress<T::Node>> {
    let mut covering: Vec<(SlopCandidate<T::Node>, f32)> = Vec::new();
    for c in tree.candidates(p) {
        // On its own box a view needs no slop. The others stay in the
        // running: this one may be a row around them, scrolled out of view
        // or covered. The owner check below keeps a pressable box's press.
        if c.own.contains(p) {
            continue;
        }
        if c.slop.reach(c.own).contains(p) {
            let d = c.own.distance_to(p);
            covering.push((c, d));
        }
    }
    if covering.is_empty() {
        return None;
    }
    let hit = tree.hit_at(p)?;
    covering.sort_by(|(a, da), (b, db)| {
        da.total_cmp(db).then(a.own.y.total_cmp(&b.own.y)).then(a.own.x.total_cmp(&b.own.x))
    });
    for (c, _) in covering {
        if tree.layer_of(&c.node).as_ref() != Some(&hit.layer) {
            continue;
        }
        if let Some(owner) = &hit.owner {
            if !tree.is_ancestor(owner, &c.node) {
                continue;
            }
        }
        if tree.clipped_at(&c.node, p) {
            continue;
        }
        let at = probe_point(c.own, p);
        if tree.hit_at(at).and_then(|h| h.owner).as_ref() == Some(&c.node) {
            return Some(SlopPress { node: c.node, at });
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style::{Length, StyleRules, Tokenized};

    fn pt(x: f32, y: f32) -> TouchPoint {
        TouchPoint::new(x, y)
    }
    fn rect(x: f32, y: f32, w: f32, h: f32) -> HitRect {
        HitRect::new(x, y, w, h)
    }
    fn slop(all: f32) -> HitSlop {
        HitSlop { top: all, right: all, bottom: all, left: all, min_size: 0.0 }
    }
    fn len(l: Length) -> Option<Tokenized<Length>> {
        Some(Tokenized::Literal(l))
    }

    /// One node of the fake tree. Nodes are listed in paint order: a later
    /// node is drawn over an earlier one.
    struct Fake {
        parent: Option<usize>,
        rect: HitRect,
        owner: bool,
        clips: bool,
        slop: Option<HitSlop>,
        /// The root of a layer (the app root or a portal's content).
        layer_root: bool,
        /// `pointer_events: None`: an ordinary hit test passes through.
        passes: bool,
    }

    impl Fake {
        fn view(parent: Option<usize>, r: HitRect) -> Fake {
            Fake { parent, rect: r, owner: false, clips: false, slop: None, layer_root: false, passes: false }
        }
        fn owner(parent: Option<usize>, r: HitRect, s: Option<HitSlop>) -> Fake {
            Fake { owner: true, slop: s, ..Fake::view(parent, r) }
        }
    }

    struct Tree(Vec<Fake>);

    impl Tree {
        fn new(root: HitRect) -> Tree {
            Tree(vec![Fake { layer_root: true, ..Fake::view(None, root) }])
        }
        fn add(&mut self, f: Fake) -> usize {
            self.0.push(f);
            self.0.len() - 1
        }
        fn ancestors(&self, mut n: usize) -> Vec<usize> {
            let mut out = Vec::new();
            while let Some(p) = self.0[n].parent {
                out.push(p);
                n = p;
            }
            out
        }
        /// Whether every clipping ancestor of `n` holds `p`.
        fn visible(&self, n: usize, p: TouchPoint) -> bool {
            !self.clipped_at(&n, p)
        }
        fn layer(&self, n: usize) -> usize {
            std::iter::once(n).chain(self.ancestors(n)).find(|&i| self.0[i].layer_root).expect("a root")
        }
    }

    impl HitSlopTree for Tree {
        type Node = usize;
        fn hit_at(&self, p: TouchPoint) -> Option<HitAt<usize>> {
            let hit = (0..self.0.len())
                .rev()
                .find(|&i| !self.0[i].passes && self.0[i].rect.contains(p) && self.visible(i, p))?;
            let owner = std::iter::once(hit).chain(self.ancestors(hit)).find(|&i| self.0[i].owner);
            Some(HitAt { owner, layer: self.layer(hit) })
        }
        fn candidates(&self, _p: TouchPoint) -> Vec<SlopCandidate<usize>> {
            (0..self.0.len())
                .filter(|&i| self.0[i].owner)
                .filter_map(|i| self.0[i].slop.map(|slop| SlopCandidate { node: i, own: self.0[i].rect, slop }))
                .collect()
        }
        fn layer_of(&self, n: &usize) -> Option<usize> {
            Some(self.layer(*n))
        }
        fn is_ancestor(&self, a: &usize, n: &usize) -> bool {
            self.ancestors(*n).contains(a)
        }
        fn clipped_at(&self, n: &usize, p: TouchPoint) -> bool {
            self.ancestors(*n).into_iter().any(|a| self.0[a].clips && !self.0[a].rect.contains(p))
        }
    }

    fn page() -> Tree {
        Tree::new(rect(0.0, 0.0, 400.0, 800.0))
    }

    // --- T-1: reach -----------------------------------------------------

    #[test]
    fn reach_per_side_slop_grows_only_those_sides() {
        let s = HitSlop { top: 4.0, right: 0.0, bottom: 8.0, left: 2.0, min_size: 0.0 };
        assert_eq!(s.reach(rect(100.0, 100.0, 50.0, 50.0)), rect(98.0, 96.0, 52.0, 62.0));
    }

    #[test]
    fn reach_min_size_gives_each_side_half_the_shortfall() {
        let s = HitSlop { top: 0.0, right: 0.0, bottom: 0.0, left: 0.0, min_size: 44.0 };
        // 28 x 20: 8 px a side across, 12 px a side down.
        assert_eq!(s.reach(rect(100.0, 100.0, 28.0, 20.0)), rect(92.0, 88.0, 44.0, 44.0));
    }

    #[test]
    fn reach_a_box_past_min_size_gets_nothing_from_it() {
        let s = HitSlop { top: 0.0, right: 0.0, bottom: 0.0, left: 0.0, min_size: 44.0 };
        assert_eq!(s.reach(rect(0.0, 0.0, 60.0, 44.0)), rect(0.0, 0.0, 60.0, 44.0));
    }

    #[test]
    fn reach_takes_the_larger_of_slop_and_min_size_per_side() {
        let s = HitSlop { top: 20.0, right: 2.0, bottom: 0.0, left: 0.0, min_size: 44.0 };
        // 28 x 28: the min-size lack is 8 on every side.
        assert_eq!(s.reach(rect(100.0, 100.0, 28.0, 28.0)), rect(92.0, 80.0, 44.0, 56.0));
    }

    #[test]
    fn reach_is_capped_per_side() {
        let s = HitSlop { top: 500.0, right: 64.0, bottom: 0.0, left: 0.0, min_size: 400.0 };
        let r = s.reach(rect(200.0, 200.0, 10.0, 10.0));
        assert_eq!((r.y, r.x), (200.0 - MAX_HIT_REACH_PX, 200.0 - MAX_HIT_REACH_PX));
        assert_eq!(r.width, 10.0 + 2.0 * MAX_HIT_REACH_PX);
    }

    #[test]
    fn of_counts_only_absolute_positive_lengths() {
        let rules = StyleRules {
            hit_slop_top: len(Length::Px(6.0)),
            hit_slop_right: len(Length::Px(-3.0)),
            hit_slop_bottom: len(Length::Percent(50.0)),
            hit_slop_left: len(Length::Auto),
            min_hit_size: len(Length::Full),
            ..Default::default()
        };
        assert_eq!(HitSlop::of(&rules), Some(HitSlop { top: 6.0, right: 0.0, bottom: 0.0, left: 0.0, min_size: 0.0 }));
        let none = StyleRules {
            hit_slop_top: len(Length::FitContent),
            hit_slop_left: len(Length::Px(0.0)),
            hit_slop_bottom: len(Length::Px(f32::NAN)),
            ..Default::default()
        };
        assert_eq!(HitSlop::of(&none), None);
        assert_eq!(HitSlop::of(&StyleRules::default()), None);
    }

    #[test]
    fn rect_contains_top_left_not_bottom_right() {
        let r = rect(10.0, 10.0, 20.0, 20.0);
        assert!(r.contains(pt(10.0, 10.0)));
        assert!(!r.contains(pt(30.0, 15.0)));
        assert!(!r.contains(pt(15.0, 30.0)));
    }

    // --- T-2: own box beats slop ------------------------------------------

    #[test]
    fn a_press_on_a_candidates_own_box_is_left_to_the_ordinary_hit_test() {
        let mut t = page();
        t.add(Fake::owner(Some(0), rect(100.0, 100.0, 30.0, 30.0), Some(slop(10.0))));
        t.add(Fake::owner(Some(0), rect(135.0, 100.0, 30.0, 30.0), Some(slop(10.0))));
        // On the right button's box, inside the left one's reach.
        assert_eq!(resolve(&t, pt(136.0, 110.0)), None);
    }

    #[test]
    fn a_small_button_in_a_pressable_row_beats_the_row() {
        let mut t = page();
        let row = t.add(Fake::owner(Some(0), rect(0.0, 100.0, 400.0, 50.0), None));
        let btn = t.add(Fake::owner(Some(row), rect(340.0, 110.0, 30.0, 30.0), Some(slop(10.0))));
        // 5 px right of the button, on the row.
        let press = resolve(&t, pt(375.0, 125.0)).expect("the button takes it");
        assert_eq!(press.node, btn);
    }

    /// The row's own box holds the point, and it has slop of its own. That
    /// must not end the search: the button inside it still wins.
    #[test]
    fn regression_a_row_with_its_own_slop_does_not_turn_off_its_buttons_slop() {
        let mut t = page();
        let row = t.add(Fake::owner(Some(0), rect(0.0, 100.0, 400.0, 50.0), Some(slop(10.0))));
        let btn = t.add(Fake::owner(Some(row), rect(340.0, 110.0, 30.0, 30.0), Some(slop(10.0))));
        assert_eq!(resolve(&t, pt(375.0, 125.0)).expect("the button takes it").node, btn);
        // Away from the button the row keeps its own press.
        assert_eq!(resolve(&t, pt(200.0, 125.0)), None);
    }

    /// A button scrolled out of view still has a box, and it can hold the
    /// point. Nobody can press it there, so it must not block a neighbour.
    #[test]
    fn regression_a_scrolled_out_button_does_not_turn_off_a_visible_ones_slop() {
        let mut t = page();
        let mut scroller = Fake::view(Some(0), rect(0.0, 100.0, 400.0, 300.0));
        scroller.clips = true;
        let sc = t.add(scroller);
        t.add(Fake::owner(Some(sc), rect(100.0, 60.0, 30.0, 30.0), Some(slop(10.0))));
        let header = t.add(Fake::owner(Some(0), rect(60.0, 60.0, 30.0, 30.0), Some(slop(20.0))));
        assert_eq!(resolve(&t, pt(105.0, 75.0)).expect("the header button takes it").node, header);
    }

    #[test]
    fn slop_does_not_leave_the_owner_it_is_inside_of() {
        let mut t = page();
        let row = t.add(Fake::owner(Some(0), rect(0.0, 100.0, 200.0, 50.0), None));
        t.add(Fake::owner(Some(0), rect(220.0, 110.0, 30.0, 30.0), Some(slop(30.0))));
        // On the row, near a button that is not in it.
        assert_eq!(resolve(&t, pt(190.0, 125.0)), None);
        let _ = row;
    }

    // --- T-3: plain neighbours don't block ----------------------------------

    #[test]
    fn plain_views_over_the_point_do_not_block() {
        let mut t = page();
        let btn = t.add(Fake::owner(Some(0), rect(100.0, 100.0, 30.0, 30.0), Some(slop(10.0))));
        // A label beside the button, over the point but not over the button.
        t.add(Fake::view(Some(0), rect(130.0, 95.0, 100.0, 40.0)));
        let press = resolve(&t, pt(135.0, 115.0)).expect("slop passes under a plain view");
        assert_eq!(press.node, btn);
    }

    // --- T-4: nearest wins ---------------------------------------------------

    fn two_buttons() -> (Tree, usize, usize) {
        let mut t = page();
        let a = t.add(Fake::owner(Some(0), rect(100.0, 100.0, 30.0, 30.0), Some(slop(20.0))));
        let b = t.add(Fake::owner(Some(0), rect(140.0, 100.0, 30.0, 30.0), Some(slop(20.0))));
        (t, a, b)
    }

    #[test]
    fn nearest_box_wins_either_side_of_the_gap_middle() {
        let (t, a, b) = two_buttons();
        // The gap is 130..140; its middle is 135.
        assert_eq!(resolve(&t, pt(133.0, 115.0)).unwrap().node, a);
        assert_eq!(resolve(&t, pt(137.0, 115.0)).unwrap().node, b);
    }

    #[test]
    fn an_exact_tie_goes_to_the_smaller_top_then_the_smaller_left() {
        let (t, a, _) = two_buttons();
        assert_eq!(resolve(&t, pt(135.0, 115.0)).unwrap().node, a);
        // Same distance, different tops.
        let mut t = page();
        let low = t.add(Fake::owner(Some(0), rect(100.0, 160.0, 30.0, 30.0), Some(slop(20.0))));
        let high = t.add(Fake::owner(Some(0), rect(100.0, 100.0, 30.0, 30.0), Some(slop(20.0))));
        assert_eq!(resolve(&t, pt(115.0, 145.0)).unwrap().node, high);
        let _ = low;
    }

    #[test]
    fn an_ineligible_nearest_falls_through_to_the_next() {
        let mut t = page();
        let near = t.add(Fake::owner(Some(0), rect(100.0, 100.0, 30.0, 30.0), Some(slop(20.0))));
        let far = t.add(Fake::owner(Some(0), rect(145.0, 100.0, 30.0, 30.0), Some(slop(20.0))));
        // A cover sits on the nearest button's probe point.
        t.add(Fake::view(Some(0), rect(100.0, 100.0, 30.0, 30.0)));
        let press = resolve(&t, pt(133.0, 115.0)).expect("the farther one takes it");
        assert_eq!(press.node, far);
        let _ = near;
    }

    // --- T-5: clipping ---------------------------------------------------------

    #[test]
    fn a_clipping_ancestor_stops_slop_at_its_edge() {
        let mut t = page();
        let mut scroller = Fake::view(Some(0), rect(0.0, 0.0, 400.0, 300.0));
        scroller.clips = true;
        let sc = t.add(scroller);
        // Flush with the scroller's bottom edge.
        t.add(Fake::owner(Some(sc), rect(100.0, 270.0, 30.0, 30.0), Some(slop(20.0))));
        assert_eq!(resolve(&t, pt(115.0, 310.0)), None);
        // Inside the scroller, below the button's box: still fine above.
        assert!(resolve(&t, pt(115.0, 266.0)).is_some());
    }

    #[test]
    fn a_plain_ancestor_and_the_views_own_clip_do_not_stop_slop() {
        let mut t = page();
        let wrap = t.add(Fake::view(Some(0), rect(100.0, 100.0, 30.0, 30.0)));
        let mut b = Fake::owner(Some(wrap), rect(100.0, 100.0, 30.0, 30.0), Some(slop(20.0)));
        b.clips = true;
        let btn = t.add(b);
        let press = resolve(&t, pt(135.0, 115.0)).expect("slop reaches past both");
        assert_eq!(press.node, btn);
    }

    // --- T-6: probe point ----------------------------------------------------------

    #[test]
    fn a_cover_at_the_probe_point_blocks() {
        let mut t = page();
        t.add(Fake::owner(Some(0), rect(100.0, 100.0, 40.0, 40.0), Some(slop(20.0))));
        // A toast over the button, extending past it.
        t.add(Fake::view(Some(0), rect(90.0, 90.0, 120.0, 60.0)));
        assert_eq!(resolve(&t, pt(150.0, 120.0)), None);
    }

    #[test]
    fn pointer_events_none_lets_the_probe_through() {
        let mut t = page();
        let btn = t.add(Fake::owner(Some(0), rect(100.0, 100.0, 40.0, 40.0), Some(slop(20.0))));
        let mut cover = Fake::view(Some(0), rect(90.0, 90.0, 120.0, 60.0));
        cover.passes = true;
        t.add(cover);
        assert_eq!(resolve(&t, pt(150.0, 120.0)).unwrap().node, btn);
    }

    #[test]
    fn a_nested_control_at_the_probe_point_blocks() {
        let mut t = page();
        let outer = t.add(Fake::owner(Some(0), rect(100.0, 100.0, 40.0, 40.0), Some(slop(20.0))));
        t.add(Fake::owner(Some(outer), rect(100.0, 100.0, 40.0, 40.0), None));
        assert_eq!(resolve(&t, pt(150.0, 120.0)), None);
    }

    #[test]
    fn the_probe_point_sits_a_quarter_of_the_shorter_side_inside() {
        let own = rect(100.0, 100.0, 80.0, 40.0);
        assert_eq!(probe_point(own, pt(300.0, 300.0)), pt(170.0, 130.0));
        assert_eq!(probe_point(own, pt(0.0, 0.0)), pt(110.0, 110.0));
        // Already deep enough inside: unchanged.
        assert_eq!(probe_point(own, pt(140.0, 120.0)), pt(140.0, 120.0));
    }

    #[test]
    fn the_probe_point_of_a_pill_is_inside_its_rounded_shape() {
        // A pill: radius half the height.
        let own = rect(0.0, 0.0, 100.0, 28.0);
        let radius = 14.0;
        let inside = |q: TouchPoint| {
            let cx = q.x.clamp(radius, own.width - radius);
            (q.x - cx).hypot(q.y - radius) <= radius
        };
        for p in [pt(-30.0, -30.0), pt(140.0, -30.0), pt(-30.0, 60.0), pt(140.0, 60.0), pt(50.0, 90.0)] {
            assert!(inside(probe_point(own, p)), "{p:?}");
        }
    }

    // --- T-7: layers -------------------------------------------------------------

    #[test]
    fn slop_in_another_layer_blocks_both_ways() {
        let mut t = page();
        let under = t.add(Fake::owner(Some(0), rect(100.0, 100.0, 30.0, 30.0), Some(slop(20.0))));
        // A popover layer whose content is drawn over the page.
        let mut pop = Fake::view(None, rect(120.0, 90.0, 200.0, 100.0));
        pop.layer_root = true;
        let pop = t.add(pop);
        let inner = t.add(Fake::owner(Some(pop), rect(250.0, 100.0, 30.0, 30.0), Some(slop(30.0))));
        // On the popover near the page's button: the button is another layer.
        assert_eq!(resolve(&t, pt(135.0, 115.0)), None);
        // On the page beside the popover's button: it is another layer too.
        assert_eq!(resolve(&t, pt(300.0, 200.0)), None);
        // Within its own layer each still works.
        assert_eq!(resolve(&t, pt(240.0, 115.0)).unwrap().node, inner);
        assert_eq!(resolve(&t, pt(110.0, 90.0)).unwrap().node, under);
    }

    #[test]
    fn nothing_under_the_point_is_no_press() {
        let mut t = Tree::new(rect(0.0, 0.0, 100.0, 100.0));
        t.add(Fake::owner(Some(0), rect(80.0, 80.0, 20.0, 20.0), Some(slop(20.0))));
        assert_eq!(resolve(&t, pt(110.0, 90.0)), None);
    }
}
