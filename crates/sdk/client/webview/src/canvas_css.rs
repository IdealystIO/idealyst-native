//! The CSS that lays a web view's `<iframe>` over a GPU canvas
//! (`web_canvas.rs`): pure strings from a [`Layout`], built for the host's
//! tests.
//!
//! The iframe sits in a clip `<div>` of its own, `position: fixed` at the
//! part of the node its scrolling ancestors leave visible; the iframe
//! stands at the node's whole frame inside it (`overflow: hidden` cuts the
//! rest). What the engine painted over the page becomes a `clip-path`
//! made of the pieces left showing, so the canvas's drawing shows through
//! there and the canvas gets the pointer events, as with a DOM iframe
//! under a panel.

use crate::placement::{Frame, Layout};

/// The clip `<div>`'s and the iframe's `style` attributes for one frame.
#[derive(Debug, PartialEq)]
pub(crate) struct Styles {
    pub clip: String,
    pub page: String,
}

/// The style of a clip `<div>` that shows nothing.
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
pub(crate) const HIDDEN: &str = "position: fixed; overflow: hidden; display: none";

/// Lay `layout` (in CSS px from the canvas's top left) out over a canvas
/// whose top left is at `origin` in the viewport (its client rect).
pub(crate) fn styles(layout: &Layout, origin: (f64, f64)) -> Styles {
    let c = layout.clip;
    let clip_path = match &layout.shown {
        None => String::new(),
        Some(pieces) => format!("; clip-path: {}", path(pieces)),
    };
    Styles {
        clip: format!(
            "position: fixed; overflow: hidden; left: {}px; top: {}px; width: {}px; height: {}px{clip_path}",
            px(origin.0 + c.x),
            px(origin.1 + c.y),
            px(c.width),
            px(c.height),
        ),
        page: format!(
            "position: absolute; border: 0; left: {}px; top: {}px; width: {}px; height: {}px",
            px(layout.page.x),
            px(layout.page.y),
            px(layout.page.width),
            px(layout.page.height),
        ),
    }
}

/// A CSS `path()` covering `pieces` (disjoint rectangles in the clip's
/// own px), one closed sub-path each.
fn path(pieces: &[Frame]) -> String {
    let d: Vec<String> = pieces
        .iter()
        .map(|p| format!("M{} {}H{}V{}H{}Z", px(p.x), px(p.y), px(p.x + p.width), px(p.y + p.height), px(p.x)))
        .collect();
    format!("path('{}')", d.join(" "))
}

/// A px value without float noise (`12`, `12.5`).
fn px(v: f64) -> String {
    let r = (v * 1000.0).round() / 1000.0;
    if r == r.trunc() {
        format!("{}", r as i64)
    } else {
        format!("{r}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::placement::layout;
    use render_api::native_view::{NativePlacement, NativeRect};

    fn placed(frame: NativeRect, visible: NativeRect) -> Option<NativePlacement> {
        Some(NativePlacement { frame, visible })
    }

    #[test]
    fn a_whole_view_sits_over_the_canvas_at_its_frame() {
        let at = NativeRect::new(20.0, 30.0, 120.0, 80.0);
        let out = styles(&layout(placed(at, at), &[], (1.0, 1.0)).unwrap(), (100.0, 50.5));
        assert_eq!(out.clip, "position: fixed; overflow: hidden; left: 120px; top: 80.5px; width: 120px; height: 80px");
        assert_eq!(out.page, "position: absolute; border: 0; left: 0px; top: 0px; width: 120px; height: 80px");
    }

    /// The canvas shown at half its logical size: everything halves.
    #[test]
    fn a_canvas_shown_smaller_scales_the_view() {
        let at = NativeRect::new(20.0, 30.0, 120.0, 80.0);
        let out = styles(&layout(placed(at, at), &[], (0.5, 0.5)).unwrap(), (0.0, 0.0));
        assert_eq!(out.clip, "position: fixed; overflow: hidden; left: 10px; top: 15px; width: 60px; height: 40px");
    }

    /// Scrolled half out of its scroller: the clip shows the lower half,
    /// the iframe inside it is shifted up by what is cut.
    #[test]
    fn a_view_cut_by_its_scroller_shifts_the_page_inside_the_clip() {
        let frame = NativeRect::new(0.0, -40.0, 100.0, 80.0);
        let visible = NativeRect::new(0.0, 0.0, 100.0, 40.0);
        let out = styles(&layout(placed(frame, visible), &[], (1.0, 1.0)).unwrap(), (0.0, 0.0));
        assert!(out.clip.contains("height: 40px"), "{}", out.clip);
        assert_eq!(out.page, "position: absolute; border: 0; left: 0px; top: -40px; width: 100px; height: 80px");
    }

    /// A panel the engine painted over the page's right side (#3098 on the
    /// web canvas): the clip path keeps the rest, in the clip's own px.
    #[test]
    fn a_covering_panel_is_cut_out_with_a_clip_path() {
        let page = NativeRect::new(0.0, 0.0, 400.0, 300.0);
        let panel = NativeRect::new(300.0, 0.0, 100.0, 300.0);
        let out = styles(&layout(placed(page, page), &[panel], (1.0, 1.0)).unwrap(), (10.0, 10.0));
        assert!(out.clip.ends_with("; clip-path: path('M0 0H300V300H0Z')"), "{}", out.clip);
    }
}
