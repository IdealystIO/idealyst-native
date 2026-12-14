//! Where a web view goes over a GPU surface whose parent counts y down
//! from its top (UIKit, Android): the phone GPU shells' half of
//! `render_api::native_view`. (macOS's parent may count y up, so
//! `macos.rs` lays its frames out itself.)
//!
//! The view sits in a clip view of its own. The clip view stands at the
//! part of the node its scrolling ancestors leave visible; the web view
//! stands at the node's whole frame inside it, so scrolled content is cut
//! at the scroller's edge. What the engine painted over the page (a panel,
//! a menu) becomes holes in the clip view: it neither draws nor takes
//! touches there, so what is drawn above the page shows through and gets
//! the touches, as on web.
//!
//! Pure arithmetic, built for the host's tests.

use render_api::native_view::{NativePlacement, NativeRect};

/// A rectangle in the parent's units (UIKit points, Android pixels),
/// origin at the top left.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Frame {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Frame {
    fn new(x: f64, y: f64, width: f64, height: f64) -> Self {
        Self { x, y, width, height }
    }

    /// `(x, y)` lies inside the rectangle (left and top edges in, right and
    /// bottom edges out). (Android's clip tests its holes in Kotlin.)
    #[cfg_attr(any(target_os = "android", target_os = "windows", target_arch = "wasm32"), allow(dead_code))]
    pub fn contains(&self, x: f64, y: f64) -> bool {
        x >= self.x && x < self.x + self.width && y >= self.y && y < self.y + self.height
    }
}

/// One frame's placement, in the parent's units.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Layout {
    /// The clip view, in its parent.
    pub clip: Frame,
    /// The web view, in the clip view (its offset is never positive).
    pub page: Frame,
    /// The parts of the clip view painted over, in the clip view.
    pub holes: Vec<Frame>,
    /// The parts of the clip view left showing once the holes are cut,
    /// in the clip view, as disjoint rectangles (a layer mask's pieces);
    /// `None` when nothing covers it.
    pub shown: Option<Vec<Frame>>,
}

/// Lay out `at` with `covered` cut out of it, `scale` parent units per
/// logical px. `None` when the view should hide: off screen, or covered
/// whole.
pub(crate) fn layout(at: Option<NativePlacement>, covered: &[NativeRect], scale: (f32, f32)) -> Option<Layout> {
    let at = at?;
    if !covered.is_empty() && at.visible.subtract(covered).is_empty() {
        return None;
    }
    let (sx, sy) = (scale.0 as f64, scale.1 as f64);
    let (v, f) = (at.visible, at.frame);
    let to_clip = |r: NativeRect| {
        Frame::new((r.x - v.x) as f64 * sx, (r.y - v.y) as f64 * sy, r.width as f64 * sx, r.height as f64 * sy)
    };
    Some(Layout {
        clip: Frame::new(v.x as f64 * sx, v.y as f64 * sy, v.width as f64 * sx, v.height as f64 * sy),
        page: to_clip(f),
        holes: covered.iter().filter_map(|c| c.intersect(v)).map(to_clip).collect(),
        shown: (!covered.is_empty()).then(|| v.subtract(covered).into_iter().map(to_clip).collect()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn placed(frame: NativeRect, visible: NativeRect) -> Option<NativePlacement> {
        Some(NativePlacement { frame, visible })
    }

    #[test]
    fn a_whole_view_sits_where_the_engine_says() {
        let at = NativeRect::new(20.0, 30.0, 120.0, 80.0);
        let out = layout(placed(at, at), &[], (1.0, 1.0)).unwrap();
        assert_eq!(out.clip, Frame::new(20.0, 30.0, 120.0, 80.0));
        assert_eq!(out.page, Frame::new(0.0, 0.0, 120.0, 80.0));
        assert!(out.holes.is_empty());
        assert_eq!(out.shown, None, "nothing over it: no mask");
    }

    /// Scrolled half out the top of its scroller: the clip shows the lower
    /// half, and the page inside it is shifted up by what is cut.
    #[test]
    fn a_view_cut_by_its_scroller_shows_only_its_visible_part() {
        let frame = NativeRect::new(0.0, -40.0, 100.0, 80.0);
        let visible = NativeRect::new(0.0, 0.0, 100.0, 40.0);
        let out = layout(placed(frame, visible), &[], (1.0, 1.0)).unwrap();
        assert_eq!(out.clip, Frame::new(0.0, 0.0, 100.0, 40.0));
        assert_eq!(out.page, Frame::new(0.0, -40.0, 100.0, 80.0));
    }

    /// Android places in pixels: a 2.75 density multiplies everything.
    #[test]
    fn a_density_scales_into_pixels() {
        let at = NativeRect::new(10.0, 20.0, 100.0, 40.0);
        let out = layout(placed(at, at), &[NativeRect::new(10.0, 20.0, 10.0, 10.0)], (2.75, 2.75)).unwrap();
        assert_eq!(out.clip, Frame::new(27.5, 55.0, 275.0, 110.0));
        assert_eq!(out.holes, vec![Frame::new(0.0, 0.0, 27.5, 27.5)]);
    }

    /// idealyst #3098 on the phone shells: a panel drawn over part of the
    /// page becomes a hole in the clip view's own coordinates, so the page
    /// neither draws nor takes touches there.
    #[test]
    fn a_covering_panel_is_a_hole_and_a_whole_cover_hides() {
        let page = NativeRect::new(100.0, 50.0, 400.0, 300.0);
        let panel = NativeRect::new(148.0, 62.0, 340.0, 276.0);
        let out = layout(placed(page, page), &[panel], (1.0, 1.0)).unwrap();
        assert_eq!(out.holes, vec![Frame::new(48.0, 12.0, 340.0, 276.0)]);
        assert!(out.holes[0].contains(48.0, 12.0));
        assert!(!out.holes[0].contains(10.0, 10.0), "the page left of the panel takes touches");
        let shown = out.shown.unwrap();
        let area: f64 = shown.iter().map(|p| p.width * p.height).sum();
        assert_eq!(area, 400.0 * 300.0 - 340.0 * 276.0, "the mask keeps the page around the panel");
        assert!(shown.contains(&Frame::new(0.0, 12.0, 48.0, 276.0)), "the strip left of it: {shown:?}");
        assert_eq!(layout(placed(page, page), &[page], (1.0, 1.0)), None, "covered whole");
        assert_eq!(layout(None, &[], (1.0, 1.0)), None, "off screen");
    }
}
