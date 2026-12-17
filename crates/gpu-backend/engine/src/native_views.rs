//! Native views over the GPU surface: the backend half of
//! [`render_api::native_view`].
//!
//! A payload whose type has a registered factory, mounted while the host
//! has set a parent, becomes a `NodeKind::NativeView` node holding the
//! platform view the factory built. Each frame the renderer's walks
//! record where every such node landed ([`NativeViews::sight`]): in which
//! pass, and how far into that pass's paint lists. Then
//! [`NativeViews::finish_frame`] hands each live view its placement and
//! what was painted over it.
//!
//! A platform view always sits above the GPU surface: it cannot be
//! painted under a panel, a menu or a dialog the backend draws. So what
//! paints after the view (a later or higher-`z_index` sibling in the
//! same walk, the keyboard, a sliding screen, an overlay, a drawer) is
//! handed to the view as covered areas, and the view cuts them out of
//! itself or hides (`NativeView::place_covered`).
//!
//! A soft shadow is not a covered area. Its quad spans the blur around
//! the box that casts it, and a cut-out shows the GPU surface, never the
//! view's own content: covering for a shadow would blank the view under
//! the whole blur (the page under a popover's shadow turned to the app's
//! background, #3521). The shadow is dropped over a native view instead;
//! the box that casts it covers its own rect.

use std::rc::Rc;

use render_api::native_view::{NativePlacement, NativeRect, NativeView};
use runtime_layout::LayoutNode;

use crate::pipeline::Instance as RectInstance;
use crate::renderer::{GraphicsRequest, ImageRequest};

/// Which of the renderer's passes a view was seen in. Every later pass
/// paints over it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Pass {
    /// The main tree walk.
    Main = 0,
    /// The top screen of a navigator mid-slide.
    NavTop = 1,
    /// Overlays and open drawers.
    Overlay = 2,
}

/// How far into a pass's paint lists the walk was: what is staged past
/// these marks paints over what was staged before them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Marks {
    pub(crate) rects: usize,
    pub(crate) images: usize,
    pub(crate) graphics: usize,
}

/// One pass's paint lists, in paint order.
#[derive(Clone, Copy, Default)]
pub(crate) struct Painted<'a> {
    pub(crate) rects: &'a [RectInstance],
    pub(crate) images: &'a [ImageRequest],
    pub(crate) graphics: &'a [GraphicsRequest],
}

impl<'a> Painted<'a> {
    /// What was staged at or past `marks`.
    fn after(self, marks: Marks) -> Painted<'a> {
        Painted {
            rects: self.rects.get(marks.rects..).unwrap_or(&[]),
            images: self.images.get(marks.images..).unwrap_or(&[]),
            graphics: self.graphics.get(marks.graphics..).unwrap_or(&[]),
        }
    }

    /// The parts of `area` these lists paint over, each cut to `area`.
    fn cover(self, area: NativeRect, out: &mut Vec<NativeRect>) {
        let clipped = |rect: NativeRect, clip: [f32; 4]| {
            if clip[2] > 0.0 || clip[3] > 0.0 {
                rect.intersect(NativeRect::new(clip[0], clip[1], clip[2], clip[3]))
            } else {
                Some(rect)
            }
        };
        let mut add = |rect: Option<NativeRect>| {
            if let Some(hit) = rect.and_then(|r| r.intersect(area)) {
                out.push(hit);
            }
        };
        for r in self.rects.iter().filter(|r| paints(r)) {
            add(clipped(NativeRect::new(r.rect[0], r.rect[1], r.rect[2], r.rect[3]), r.clip_rect));
        }
        for (rect, opacity, clip) in self
            .images
            .iter()
            .map(|i| (i.rect, i.opacity, i.clip.0))
            .chain(self.graphics.iter().map(|g| (g.rect, g.opacity, g.clip.0)))
        {
            if opacity > 0.0 {
                add(clipped(NativeRect::new(rect.0, rect.1, rect.2, rect.3), clip));
            }
        }
    }
}

struct Sighting {
    layout: LayoutNode,
    placement: NativePlacement,
    pass: Pass,
    marks: Marks,
}

/// What a live view is told for one frame: where it stands (`None`
/// when off screen) and the parts of its visible area painted over it.
pub(crate) type Placed = (Rc<dyn NativeView>, Option<NativePlacement>, Vec<NativeRect>);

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
    /// `clip` (both `(x, y, w, h)` in logical px), with the current
    /// pass's paint lists at `marks`. A node clipped away entirely is
    /// not seen.
    pub(crate) fn sight(&mut self, layout: LayoutNode, frame: (f32, f32, f32, f32), clip: (f32, f32, f32, f32), marks: Marks) {
        let frame = NativeRect::new(frame.0, frame.1, frame.2, frame.3);
        let clip = NativeRect::new(clip.0, clip.1, clip.2, clip.3);
        if let Some(visible) = frame.intersect(clip) {
            self.sightings.push(Sighting { layout, placement: NativePlacement { frame, visible }, pass: self.pass, marks });
        }
    }

    /// Where every live view stands this frame, given each pass's paint
    /// lists (`passes[p]` for [`Pass`] `p`). What a view's own pass
    /// staged after it, and everything a later pass staged, is painted
    /// over it. Views the walks did not reach get `None`. The caller
    /// hands these to the views once it has let go of the backend.
    pub(crate) fn finish_frame(&mut self, passes: [Painted<'_>; 3]) -> Vec<Placed> {
        self.live
            .iter()
            .map(|(layout, view)| {
                let Some(s) = self.sightings.iter().find(|s| s.layout == *layout) else {
                    return (view.clone(), None, Vec::new());
                };
                let mut covered = Vec::new();
                let area = s.placement.visible;
                passes[s.pass as usize].after(s.marks).cover(area, &mut covered);
                for later in &passes[s.pass as usize + 1..] {
                    later.cover(area, &mut covered);
                }
                (view.clone(), Some(s.placement), covered)
            })
            .collect()
    }
}

/// Whether a rect covers what is under it: it fills, strokes or draws a
/// gradient. A fully transparent rect (an empty hit box) does not, nor
/// does a soft shadow (see the module docs).
fn paints(r: &RectInstance) -> bool {
    if r.shadow_blur > 0.0 {
        return false;
    }
    r.bg[3] > 0.0 || (r.border_width > 0.0 && r.border_color[3] > 0.0) || r.gradient_kind > 0.0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fill(x: f32, y: f32, w: f32, h: f32, alpha: f32) -> RectInstance {
        RectInstance { rect: [x, y, w, h], bg: [0.0, 0.0, 0.0, alpha], ..bytemuck::Zeroable::zeroed() }
    }

    struct Nothing;
    impl NativeView for Nothing {
        fn place(&self, _at: Option<NativePlacement>) {}
        fn release(&self) {}
    }

    struct Released(std::cell::Cell<bool>);
    impl NativeView for Released {
        fn place(&self, _at: Option<NativePlacement>) {}
        fn release(&self) {
            self.0.set(true);
        }
    }

    /// Two distinct layout handles.
    fn nodes() -> (LayoutNode, LayoutNode) {
        let mut tree = runtime_layout::LayoutTree::new();
        (tree.new_node(), tree.new_node())
    }

    fn rects(rects: &[RectInstance]) -> Painted<'_> {
        Painted { rects, ..Default::default() }
    }

    fn whole() -> (f32, f32, f32, f32) {
        (0.0, 0.0, 400.0, 400.0)
    }

    #[test]
    fn a_transparent_rect_covers_nothing() {
        let area = NativeRect::new(0.0, 0.0, 100.0, 100.0);
        let cover = |r: RectInstance| {
            let mut out = Vec::new();
            rects(&[r]).cover(area, &mut out);
            out
        };
        assert!(cover(fill(10.0, 10.0, 20.0, 20.0, 0.0)).is_empty());
        assert_eq!(cover(fill(10.0, 10.0, 20.0, 20.0, 1.0)), vec![NativeRect::new(10.0, 10.0, 20.0, 20.0)]);
        assert!(cover(fill(200.0, 0.0, 20.0, 20.0, 1.0)).is_empty(), "a rect elsewhere covers nothing");
        let mut clipped = fill(50.0, 50.0, 100.0, 100.0, 1.0);
        clipped.clip_rect = [0.0, 0.0, 60.0, 60.0];
        assert_eq!(cover(clipped), vec![NativeRect::new(50.0, 50.0, 10.0, 10.0)], "cut to its own clip");
    }

    /// #3521: a popover's soft shadow covered the native view under it out
    /// to the blur's bounds, blanking the page there. Only the card does.
    #[test]
    fn regression_3521_a_soft_shadow_does_not_cover() {
        let area = NativeRect::new(0.0, 0.0, 400.0, 400.0);
        let shadow = RectInstance { shadow_blur: 24.0, ..fill(76.0, 84.0, 248.0, 248.0, 0.3) };
        let card = fill(100.0, 100.0, 200.0, 200.0, 1.0);
        let mut out = Vec::new();
        rects(&[shadow, card]).cover(area, &mut out);
        assert_eq!(out, vec![NativeRect::new(100.0, 100.0, 200.0, 200.0)]);
    }

    #[test]
    fn a_view_is_placed_at_its_frame_cut_to_its_clip() {
        let (a, _) = nodes();
        let mut views = NativeViews::default();
        views.adopt(a, Rc::new(Nothing));
        views.begin_frame();
        views.sight(a, (0.0, 50.0, 300.0, 200.0), (0.0, 0.0, 300.0, 100.0), Marks::default());
        let out = views.finish_frame(Default::default());
        let at = out[0].1.expect("on screen");
        assert_eq!(at.frame, NativeRect::new(0.0, 50.0, 300.0, 200.0));
        assert_eq!(at.visible, NativeRect::new(0.0, 50.0, 300.0, 50.0));
        assert!(out[0].2.is_empty());
    }

    #[test]
    fn a_view_the_walk_did_not_reach_is_hidden() {
        let (a, _) = nodes();
        let mut views = NativeViews::default();
        views.adopt(a, Rc::new(Nothing));
        views.begin_frame();
        views.sight(a, (0.0, 200.0, 100.0, 100.0), (0.0, 0.0, 300.0, 100.0), Marks::default());
        assert_eq!(views.finish_frame(Default::default())[0].1, None, "scrolled out of its clip");
    }

    /// The regression behind idealyst #3098: a panel staged after the
    /// view in the same walk (a later, higher-`z_index` sibling) covers
    /// it; what was staged before it (its own background) does not.
    #[test]
    fn what_its_own_pass_paints_after_it_covers_it() {
        let (a, _) = nodes();
        let mut views = NativeViews::default();
        views.adopt(a, Rc::new(Nothing));
        let main = [fill(0.0, 0.0, 400.0, 400.0, 1.0), fill(300.0, 12.0, 80.0, 100.0, 1.0)];
        views.begin_frame();
        views.sight(a, (0.0, 0.0, 400.0, 300.0), whole(), Marks { rects: 1, ..Default::default() });
        let out = views.finish_frame([rects(&main), Painted::default(), Painted::default()]);
        assert_eq!(out[0].2, vec![NativeRect::new(300.0, 12.0, 80.0, 100.0)]);
    }

    #[test]
    fn a_later_pass_covers_a_view_and_an_earlier_one_does_not() {
        let (a, b) = nodes();
        let mut views = NativeViews::default();
        views.adopt(a, Rc::new(Nothing));
        views.adopt(b, Rc::new(Nothing));
        let main = [fill(0.0, 0.0, 50.0, 50.0, 1.0)];
        let menu = [fill(60.0, 60.0, 10.0, 10.0, 1.0)];
        views.begin_frame();
        views.sight(a, (0.0, 0.0, 100.0, 100.0), whole(), Marks { rects: 1, ..Default::default() });
        views.enter_pass(Pass::Overlay);
        views.sight(b, (0.0, 0.0, 100.0, 100.0), whole(), Marks::default());
        let out = views.finish_frame([rects(&main), Painted::default(), rects(&menu)]);
        assert_eq!(out[0].2, vec![NativeRect::new(60.0, 60.0, 10.0, 10.0)], "the main-pass view is under the menu");
        assert_eq!(out[1].2, vec![NativeRect::new(60.0, 60.0, 10.0, 10.0)], "the overlay's view is under the menu staged after it");
        assert!(views.finish_frame([rects(&main), Painted::default(), Painted::default()])[1].2.is_empty(), "main content is under an overlay's view");
    }

    #[test]
    fn releasing_a_node_releases_its_view() {
        let view = Rc::new(Released(std::cell::Cell::new(false)));
        let (a, _) = nodes();
        let mut views = NativeViews::default();
        views.adopt(a, view.clone());
        views.release(a);
        assert!(view.0.get());
        assert!(!views.any());
    }
}
