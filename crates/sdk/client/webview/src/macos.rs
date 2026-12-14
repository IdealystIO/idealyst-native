//! macOS hosting of the WebView SDK's `WKWebView` ([`crate::apple`]): on
//! the AppKit backend, and over the GPU desktop host.
//!
//! On the AppKit backend the view is a plain `NSView` the backend lays out
//! ([`build_appkit`]), as on iOS.
//!
//! The GPU backend draws every pixel itself and cannot draw a web page, so
//! the view goes through `render_api::native_view`: [`install`] registers a
//! factory for [`WebViewProps`], and when the host has set a parent (the
//! window's surface `NSView`), the engine builds the view through it as the
//! payload mounts and places it after every frame. A host that sets no
//! parent keeps the placeholder.
//!
//! The `WKWebView` sits in a clip view of its own: the engine hands the
//! node's whole frame and the part of it its scrolling ancestors leave
//! visible, so the clip view takes the visible part and the web view its
//! whole frame inside it, scrolled content cut at the scroller's edge. The
//! engine passes `None` when the node is off screen, and the clip view
//! hides.
//!
//! The view sits above everything the engine draws, so the engine also
//! says which parts of it it painted over (a sibling panel with a higher
//! `z_index`, a menu, a dialog). The clip view's layer takes a mask made of
//! the visible part with those parts cut out, so what is drawn above the
//! page shows through it, as it does on web.
//!
//! Positions arrive in the window's logical px. A host that scales a fixed
//! device size into its window says by how much (`native_scale`): frames
//! are multiplied by it, and the page is zoomed by it so it lays out at the
//! logical width the app sees.

use std::any::{Any, TypeId};
use std::cell::RefCell;
use std::rc::Rc;

use objc2::rc::{Allocated, Retained};
use objc2::runtime::AnyObject;
use objc2::{class, msg_send, msg_send_id};
use objc2_foundation::{CGPoint, CGRect, CGSize, MainThreadMarker};
use render_api::native_view::{
    native_scale, register_native_view, NativeParent, NativePlacement, NativeRect, NativeView, NativeViewCx,
};

use backend_macos::{MacosBackend, MacosNode};
use objc2_app_kit::NSView;

use crate::{apple, native_leaf, WebViewOps, WebViewProps};

pub(crate) static OPS: &dyn WebViewOps = &MacWebViewOps;

/// Register the native-view factory for `WebView` payloads. Safe to call
/// more than once: a later registration replaces the earlier one.
pub(crate) fn install() {
    register_native_view(TypeId::of::<WebViewProps>(), Rc::new(build));
}

fn build(payload: &Rc<dyn Any>, cx: &NativeViewCx) -> Rc<dyn NativeView> {
    let props = payload.clone().downcast::<WebViewProps>().expect("the factory is registered for WebViewProps");
    let mtm = MainThreadMarker::new().expect("a native view is built on the main thread");
    native_leaf::set_flush(cx.flush.clone());
    let NativeParent::AppKit { ns_view } = cx.parent else {
        panic!("webview: a macOS host set a {:?} parent", cx.parent);
    };
    // SAFETY: the host keeps its surface view alive while the window is
    // open, which outlives every node mounted in it.
    let parent: Retained<AnyObject> =
        unsafe { Retained::retain(ns_view.as_ptr().cast::<AnyObject>()) }.expect("the host's parent view");
    let web_view = apple::attach(&props, mtm, native_leaf::flush);
    let clip: Retained<AnyObject> = unsafe {
        let zero = CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(0.0, 0.0));
        let clip: Allocated<AnyObject> = msg_send_id![class!(NSView), alloc];
        let clip: Retained<AnyObject> = msg_send_id![clip, initWithFrame: zero];
        // Layer-backed with masking: a subview is not clipped to its
        // superview's bounds by default from macOS 14 on.
        let _: () = msg_send![&clip, setWantsLayer: true];
        let layer: *mut AnyObject = msg_send![&clip, layer];
        if !layer.is_null() {
            let _: () = msg_send![layer, setMasksToBounds: true];
        }
        let _: () = msg_send![&clip, setHidden: true];
        let _: () = msg_send![&clip, addSubview: &*web_view];
        let _: () = msg_send![&parent, addSubview: &*clip];
        clip
    };
    let leaf = Rc::new(Leaf { parent, clip, web_view, last: RefCell::new(None) });
    native_leaf::built(&props, leaf.clone());
    leaf
}

/// One mounted `WKWebView` and the clip view it sits in.
pub(crate) struct Leaf {
    parent: Retained<AnyObject>,
    clip: Retained<AnyObject>,
    web_view: Retained<AnyObject>,
    /// What [`NativeView::place_covered`] last applied, with the scale it
    /// used.
    last: RefCell<Option<Applied>>,
}

/// One frame's placement, as applied.
#[derive(PartialEq)]
struct Applied {
    at: Option<NativePlacement>,
    covered: Vec<NativeRect>,
    scale: (f32, f32),
}

impl NativeView for Leaf {
    fn place(&self, at: Option<NativePlacement>) {
        self.place_covered(at, &[]);
    }

    fn place_covered(&self, at: Option<NativePlacement>, covered: &[NativeRect]) {
        let applied = Applied { at, covered: covered.to_vec(), scale: native_scale() };
        if self.last.borrow().as_ref() == Some(&applied) {
            return;
        }
        let scale = applied.scale;
        *self.last.borrow_mut() = Some(applied);
        // Covered whole: nothing of the page would show.
        let at = at.filter(|at| covered.is_empty() || !at.visible.subtract(covered).is_empty());
        let Some(at) = at else {
            let _: () = unsafe { msg_send![&self.clip, setHidden: true] };
            return;
        };
        let (bounds, flipped): (CGRect, bool) =
            unsafe { (msg_send![&self.parent, bounds], msg_send![&self.parent, isFlipped]) };
        let frames = frames(at, scale, bounds.size.height, flipped);
        unsafe {
            let _: () = msg_send![&self.clip, setFrame: frames.clip];
            let _: () = msg_send![&self.web_view, setFrame: frames.web_view];
            // macOS 11+: the page lays out at the app's logical width.
            let zooms: bool = msg_send![&self.web_view, respondsToSelector: objc2::sel!(setPageZoom:)];
            if zooms {
                let _: () = msg_send![&self.web_view, setPageZoom: scale.0 as f64];
            }
            self.mask(at, covered, scale);
            let _: () = msg_send![&self.clip, setHidden: false];
        }
    }

    fn release(&self) {
        // The web view's delegate, message handler and url effect go with
        // the mount (`apple::attach`); this only takes the views down.
        unsafe {
            let _: () = msg_send![&self.web_view, removeFromSuperview];
            let _: () = msg_send![&self.clip, removeFromSuperview];
        }
    }
}

impl Leaf {
    /// Mask the clip view's layer to the visible part less `covered`, or
    /// clear the mask when nothing covers it. A layer mask shows its
    /// receiver where the mask's own content and sublayers are opaque, so
    /// the mask is a clear layer holding one opaque sublayer per piece.
    unsafe fn mask(&self, at: NativePlacement, covered: &[NativeRect], scale: (f32, f32)) {
        let layer: *mut AnyObject = msg_send![&self.clip, layer];
        if layer.is_null() {
            return;
        }
        if covered.is_empty() {
            let none: *mut AnyObject = std::ptr::null_mut();
            let _: () = msg_send![layer, setMask: none];
            return;
        }
        let bounds: CGRect = msg_send![&self.clip, bounds];
        let black: *mut AnyObject = msg_send![class!(NSColor), blackColor];
        let opaque: apple::CGColorRef = msg_send![black, CGColor];
        let mask = apple::mask_layer(bounds, &pieces(at.visible, covered, scale), opaque);
        let _: () = msg_send![layer, setMask: &*mask];
    }
}

/// The parts of `visible` left once `covered` is cut out, in the clip
/// view's own points: the clip view stands at `visible` and is not
/// flipped, so y counts up from its bottom edge.
fn pieces(visible: NativeRect, covered: &[NativeRect], scale: (f32, f32)) -> Vec<CGRect> {
    let (sx, sy) = (scale.0 as f64, scale.1 as f64);
    let height = visible.height as f64 * sy;
    visible
        .subtract(covered)
        .into_iter()
        .map(|p| {
            let (x, y) = ((p.x - visible.x) as f64 * sx, (p.y - visible.y) as f64 * sy);
            let (w, h) = (p.width as f64 * sx, p.height as f64 * sy);
            CGRect::new(CGPoint::new(x, height - y - h), CGSize::new(w, h))
        })
        .collect()
}

/// Where the clip view goes in its parent, and the web view in the clip.
#[derive(Debug, PartialEq)]
struct Frames {
    clip: CGRect,
    web_view: CGRect,
}

/// Lay out a placement in AppKit points. `at` is top-left-origin logical
/// px, scaled by `scale` points per px; a parent that is not flipped counts
/// y up from its bottom edge, `parent_height` points tall. The clip view is
/// a plain `NSView`, never flipped.
fn frames(at: NativePlacement, scale: (f32, f32), parent_height: f64, flipped: bool) -> Frames {
    let (sx, sy) = (scale.0 as f64, scale.1 as f64);
    let (v, f) = (at.visible, at.frame);
    let (vx, vy, vw, vh) = (v.x as f64 * sx, v.y as f64 * sy, v.width as f64 * sx, v.height as f64 * sy);
    let clip_y = if flipped { vy } else { parent_height - vy - vh };
    let (fw, fh) = (f.width as f64 * sx, f.height as f64 * sy);
    // The frame's offset from the visible part's top left (never positive).
    let (dx, dy) = ((f.x - v.x) as f64 * sx, (f.y - v.y) as f64 * sy);
    Frames {
        clip: CGRect::new(CGPoint::new(vx, clip_y), CGSize::new(vw, vh)),
        web_view: CGRect::new(CGPoint::new(dx, vh - dy - fh), CGSize::new(fw, fh)),
    }
}

/// Build the `WKWebView` for one `WebView` payload on the AppKit backend:
/// a plain `NSView` to it, laid out by the flex tree like any view
/// (`register_external_view`). Author callbacks are committed with the
/// backend's `newcore::schedule_flush`.
pub(crate) fn build_appkit(props: &Rc<WebViewProps>, backend: &Rc<RefCell<MacosBackend>>) -> MacosNode {
    let mtm = backend.borrow().mtm();
    let web_view = apple::attach(props, mtm, backend_macos::newcore::schedule_flush);
    // A `WKWebView` is an `NSView` subclass: the cast is the type system's,
    // not a conversion.
    let view: Retained<NSView> = unsafe { Retained::cast(web_view) };
    backend.borrow_mut().register_external_view(&view);
    MacosNode::View(view)
}

/// The `WKWebView` behind a handle's node: the GPU host's [`Leaf`] (see
/// `native_leaf::take_built`) or the AppKit backend's view.
fn web_view_of(node: &dyn Any) -> Option<&AnyObject> {
    let view: &AnyObject = if let Some(leaf) = node.downcast_ref::<Leaf>() {
        &leaf.web_view
    } else if let Some(MacosNode::View(view)) = node.downcast_ref::<MacosNode>() {
        view
    } else {
        return None;
    };
    apple::is_web_view(view).then_some(view)
}

struct MacWebViewOps;

impl WebViewOps for MacWebViewOps {
    fn post_message(&self, node: &dyn Any, msg: &str) {
        if let Some(view) = web_view_of(node) {
            apple::post_message(view, msg);
        }
    }

    fn reload(&self, node: &dyn Any) {
        if let Some(view) = web_view_of(node) {
            apple::reload(view);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use render_api::native_view::NativeRect;

    fn rect(x: f64, y: f64, w: f64, h: f64) -> CGRect {
        CGRect::new(CGPoint::new(x, y), CGSize::new(w, h))
    }

    fn placed(frame: NativeRect, visible: NativeRect) -> NativePlacement {
        NativePlacement { frame, visible }
    }

    /// A panel inset from the top, right and bottom of a page (idealyst
    /// #3098): the mask keeps the page left of it and the strips above
    /// and below it, in the clip view's bottom-up points.
    #[test]
    fn the_mask_leaves_the_page_around_a_covering_panel() {
        let visible = NativeRect::new(100.0, 50.0, 400.0, 300.0);
        let panel = NativeRect::new(148.0, 62.0, 340.0, 276.0);
        let mut got = pieces(visible, &[panel], (1.0, 1.0));
        got.sort_by(|a, b| (a.origin.y, a.origin.x).partial_cmp(&(b.origin.y, b.origin.x)).unwrap());
        assert_eq!(
            got,
            vec![
                rect(0.0, 0.0, 400.0, 12.0),
                rect(0.0, 12.0, 48.0, 276.0),
                rect(388.0, 12.0, 12.0, 276.0),
                rect(0.0, 288.0, 400.0, 12.0),
            ]
        );
        assert_eq!(pieces(visible, &[panel], (2.0, 2.0))[0].size.width, 800.0, "scaled into points");
    }

    fn ns_view(frame: CGRect) -> Retained<AnyObject> {
        unsafe {
            let v: Allocated<AnyObject> = msg_send_id![class!(NSView), alloc];
            let v: Retained<AnyObject> = msg_send_id![v, initWithFrame: frame];
            let _: () = msg_send![&v, setWantsLayer: true];
            v
        }
    }

    fn mask_frames(clip: &AnyObject) -> Option<Vec<CGRect>> {
        unsafe {
            let layer: *mut AnyObject = msg_send![clip, layer];
            let mask: *mut AnyObject = msg_send![layer, mask];
            if mask.is_null() {
                return None;
            }
            let subs: *mut AnyObject = msg_send![mask, sublayers];
            let n: usize = msg_send![subs, count];
            Some((0..n).map(|i| {
                let sub: *mut AnyObject = msg_send![subs, objectAtIndex: i];
                msg_send![sub, frame]
            }).collect())
        }
    }

    /// The AppKit half of idealyst #3098, on real (windowless) views: a
    /// covered placement masks the clip view's layer to the pieces left,
    /// an uncovered one clears the mask, and one covered whole hides.
    #[test]
    fn a_covered_page_is_masked_and_an_uncovered_one_is_not() {
        let parent = ns_view(rect(0.0, 0.0, 600.0, 400.0));
        let clip = ns_view(rect(0.0, 0.0, 0.0, 0.0));
        let web_view = ns_view(rect(0.0, 0.0, 0.0, 0.0));
        let leaf = Leaf { parent, clip: clip.clone(), web_view, last: RefCell::new(None) };
        let page = NativeRect::new(0.0, 0.0, 400.0, 300.0);
        let at = Some(placed(page, page));
        let hidden = || -> bool { unsafe { msg_send![&clip, isHidden] } };

        leaf.place_covered(at, &[NativeRect::new(48.0, 12.0, 340.0, 276.0)]);
        assert!(!hidden());
        assert_eq!(mask_frames(&clip).map(|m| m.len()), Some(4), "the page around the panel");

        leaf.place_covered(at, &[]);
        assert_eq!(mask_frames(&clip), None, "nothing over it: no mask");

        leaf.place_covered(at, &[page]);
        assert!(hidden(), "covered whole");
    }

    #[test]
    fn a_whole_view_in_a_flipped_parent_sits_where_the_engine_says() {
        let at = NativeRect::new(20.0, 30.0, 120.0, 80.0);
        let out = frames(placed(at, at), (1.0, 1.0), 600.0, true);
        assert_eq!(out.clip, rect(20.0, 30.0, 120.0, 80.0));
        assert_eq!(out.web_view, rect(0.0, 0.0, 120.0, 80.0));
    }

    #[test]
    fn an_unflipped_parent_counts_from_its_bottom() {
        let at = NativeRect::new(20.0, 30.0, 120.0, 80.0);
        let out = frames(placed(at, at), (1.0, 1.0), 600.0, false);
        assert_eq!(out.clip, rect(20.0, 600.0 - 30.0 - 80.0, 120.0, 80.0));
    }

    /// Scrolled half out the top of its scroller: the clip shows the lower
    /// half, and the page inside it is shifted up by what is cut.
    #[test]
    fn a_view_cut_by_its_scroller_shows_only_its_visible_part() {
        let frame = NativeRect::new(0.0, -40.0, 100.0, 80.0);
        let visible = NativeRect::new(0.0, 0.0, 100.0, 40.0);
        let out = frames(placed(frame, visible), (1.0, 1.0), 600.0, true);
        assert_eq!(out.clip, rect(0.0, 0.0, 100.0, 40.0));
        // In the (unflipped) clip, the web view's bottom edge is at the
        // clip's bottom and its top 40 points above the clip's top.
        assert_eq!(out.web_view, rect(0.0, 0.0, 100.0, 80.0));
    }

    #[test]
    fn a_scaled_window_scales_the_frames() {
        let at = NativeRect::new(10.0, 10.0, 100.0, 50.0);
        let out = frames(placed(at, at), (0.5, 0.5), 600.0, true);
        assert_eq!(out.clip, rect(5.0, 5.0, 50.0, 25.0));
        assert_eq!(out.web_view, rect(0.0, 0.0, 50.0, 25.0));
    }
}
