//! Native views over the GPU surface: the backend half of
//! [`render_api::native_view`].
//!
//! A payload whose type has a registered factory, mounted while the host
//! has set a parent, becomes a `NodeKind::NativeView` node holding the
//! platform view the factory built. Each frame the renderer's walks
//! record where every such node landed ([`NativeViews::sight`]) and in
//! which pass, then [`NativeViews::finish_frame`] hands each live view
//! its placement.
//!
//! A platform view always sits above the GPU surface: it cannot be
//! painted under a menu or a dialog the backend draws. So a view that a
//! later pass paints over (the keyboard, a sliding screen, an overlay, a
//! drawer) is hidden for that frame instead of covering it. Partial
//! cover hides the whole view; cutting a platform view around a menu is
//! not something every toolkit can do, and a half-hidden page reads
//! worse than one that steps aside while the menu is open.

use std::rc::Rc;

use render_api::native_view::{NativePlacement, NativeRect, NativeView};
use runtime_layout::LayoutNode;

use crate::pipeline::Instance as RectInstance;

/// Which of the renderer's passes a view was seen in. A view is covered
/// only by what a later pass paints.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Pass {
    /// The main tree walk.
    Main = 0,
    /// The top screen of a navigator mid-slide.
    NavTop = 1,
    /// Overlays and open drawers.
    Overlay = 2,
}

struct Sighting {
    layout: LayoutNode,
    placement: NativePlacement,
    pass: Pass,
}

/// The backend's native views and this frame's sightings of them.
pub(crate) struct NativeViews {
    live: Vec<(LayoutNode, Rc<dyn NativeView>)>,
    pass: Pass,
    sightings: Vec<Sighting>,
}

impl Default for NativeViews {
    fn default() -> Self {
        Self { live: Vec::new(), pass: Pass::Main, sightings: Vec::new() }
    }
}

impl NativeViews {
    /// A view was built for the node at `layout`.
    pub(crate) fn adopt(&mut self, layout: LayoutNode, view: Rc<dyn NativeView>) {
        self.live.push((layout, view));
    }

    /// The node at `layout` is gone: drop its view and detach it.
    pub(crate) fn release(&mut self, layout: LayoutNode) {
        if let Some(i) = self.live.iter().position(|(l, _)| *l == layout) {
            let (_, view) = self.live.swap_remove(i);
            view.release();
        }
    }

    /// Whether any view is live; the renderer skips the bookkeeping
    /// when none is.
    pub(crate) fn any(&self) -> bool {
        !self.live.is_empty()
    }

    /// Start a frame's walks: forget last frame's sightings.
    pub(crate) fn begin_frame(&mut self) {
        self.sightings.clear();
        self.pass = Pass::Main;
    }

    /// The walks that follow belong to `pass`.
    pub(crate) fn enter_pass(&mut self, pass: Pass) {
        self.pass = pass;
    }

    /// The walk reached the node at `layout`, drawn at `frame` inside
    /// `clip` (both `(x, y, w, h)` in logical px). A node clipped away
    /// entirely is not seen.
    pub(crate) fn sight(&mut self, layout: LayoutNode, frame: (f32, f32, f32, f32), clip: (f32, f32, f32, f32)) {
        let frame = NativeRect::new(frame.0, frame.1, frame.2, frame.3);
        let clip = NativeRect::new(clip.0, clip.1, clip.2, clip.3);
        if let Some(visible) = frame.intersect(clip) {
            self.sightings.push(Sighting { layout, placement: NativePlacement { frame, visible }, pass: self.pass });
        }
    }

    /// Where every live view stands this frame. `above[p]` holds the
    /// rects painted after pass `p`'s content: a view seen in pass `p`
    /// is hidden when one of them paints over it. Views the walks did
    /// not reach get `None`. The caller hands these to the views once
    /// it has let go of the backend.
    pub(crate) fn finish_frame(&mut self, above: [&[&[RectInstance]]; 3]) -> Vec<(Rc<dyn NativeView>, Option<NativePlacement>)> {
        self.live
            .iter()
            .map(|(layout, view)| {
                let at = self
                    .sightings
                    .iter()
                    .find(|s| s.layout == *layout)
                    .filter(|s| !above[s.pass as usize].iter().any(|rects| covers(rects, s.placement.visible)))
                    .map(|s| s.placement);
                (view.clone(), at)
            })
            .collect()
    }
}

/// Whether any of `rects` paints over `area`. A rect paints when it
/// fills, strokes, shades or draws a gradient; a fully transparent rect
/// (an empty hit box) does not.
pub(crate) fn covers(rects: &[RectInstance], area: NativeRect) -> bool {
    rects.iter().any(|r| {
        let paints = r.bg[3] > 0.0 || (r.border_width > 0.0 && r.border_color[3] > 0.0) || r.shadow_blur > 0.0 || r.gradient_kind > 0.0;
        paints && NativeRect::new(r.rect[0], r.rect[1], r.rect[2], r.rect[3]).intersect(area).is_some()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    fn fill(x: f32, y: f32, w: f32, h: f32, alpha: f32) -> RectInstance {
        RectInstance { rect: [x, y, w, h], bg: [0.0, 0.0, 0.0, alpha], ..bytemuck::Zeroable::zeroed() }
    }

    struct Seen(RefCell<Vec<Option<NativePlacement>>>, RefCell<bool>);
    impl NativeView for Seen {
        fn place(&self, at: Option<NativePlacement>) {
            self.0.borrow_mut().push(at);
        }
        fn release(&self) {
            *self.1.borrow_mut() = true;
        }
    }

    /// Two distinct layout handles.
    fn nodes() -> (LayoutNode, LayoutNode) {
        let mut tree = runtime_layout::LayoutTree::new();
        (tree.new_node(), tree.new_node())
    }

    #[test]
    fn a_transparent_rect_covers_nothing() {
        let area = NativeRect::new(0.0, 0.0, 100.0, 100.0);
        assert!(!covers(&[fill(10.0, 10.0, 20.0, 20.0, 0.0)], area));
        assert!(covers(&[fill(10.0, 10.0, 20.0, 20.0, 1.0)], area));
        assert!(!covers(&[fill(200.0, 0.0, 20.0, 20.0, 1.0)], area), "a rect elsewhere covers nothing");
    }

    #[test]
    fn a_view_is_placed_at_its_frame_cut_to_its_clip() {
        let (a, _) = nodes();
        let mut views = NativeViews::default();
        views.adopt(a, Rc::new(Seen(RefCell::new(Vec::new()), RefCell::new(false))));
        views.begin_frame();
        views.sight(a, (0.0, 50.0, 300.0, 200.0), (0.0, 0.0, 300.0, 100.0));
        let out = views.finish_frame([&[], &[], &[]]);
        let at = out[0].1.expect("on screen");
        assert_eq!(at.frame, NativeRect::new(0.0, 50.0, 300.0, 200.0));
        assert_eq!(at.visible, NativeRect::new(0.0, 50.0, 300.0, 50.0));
    }

    #[test]
    fn a_view_the_walk_did_not_reach_is_hidden() {
        let (a, _) = nodes();
        let mut views = NativeViews::default();
        views.adopt(a, Rc::new(Seen(RefCell::new(Vec::new()), RefCell::new(false))));
        views.begin_frame();
        views.sight(a, (0.0, 200.0, 100.0, 100.0), (0.0, 0.0, 300.0, 100.0));
        assert_eq!(views.finish_frame([&[], &[], &[]])[0].1, None, "scrolled out of its clip");
    }

    #[test]
    fn a_view_under_a_later_pass_is_hidden_and_one_over_it_is_not() {
        let (a, b) = nodes();
        let mut views = NativeViews::default();
        views.adopt(a, Rc::new(Seen(RefCell::new(Vec::new()), RefCell::new(false))));
        views.adopt(b, Rc::new(Seen(RefCell::new(Vec::new()), RefCell::new(false))));
        let menu = [fill(0.0, 0.0, 50.0, 50.0, 1.0)];
        views.begin_frame();
        views.sight(a, (0.0, 0.0, 100.0, 100.0), (0.0, 0.0, 400.0, 400.0));
        views.enter_pass(Pass::Overlay);
        views.sight(b, (0.0, 0.0, 100.0, 100.0), (0.0, 0.0, 400.0, 400.0));
        let out = views.finish_frame([&[&menu], &[&menu], &[]]);
        assert_eq!(out[0].1, None, "the main-pass view is under the menu");
        assert!(out[1].1.is_some(), "the overlay's own view stays");
    }

    #[test]
    fn releasing_a_node_releases_its_view() {
        let view = Rc::new(Seen(RefCell::new(Vec::new()), RefCell::new(false)));
        let (a, _) = nodes();
        let mut views = NativeViews::default();
        views.adopt(a, view.clone());
        views.release(a);
        assert!(*view.1.borrow());
        assert!(!views.any());
    }
}
