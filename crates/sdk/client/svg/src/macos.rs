//! macOS implementation of the SVG SDK — native vector renderer.
//!
//! The same renderer as iOS: `usvg` parses the markup, the tree is stored on
//! an `NSView` subclass, and the view's `drawRect:` replays it into the
//! window's `CGContext` through the shared Core Graphics painter
//! ([`crate::cg`]). Only the view differs from iOS.
//!
//! # View subclass: [`IdealystSvgNSView`]
//!
//! - `isFlipped` is `YES`: y runs down from the top-left, the coordinate
//!   system the painter draws in (UIKit's default; AppKit's is y-up).
//! - `drawRect:` fetches `NSGraphicsContext.currentContext.CGContext` and
//!   calls [`crate::cg::paint_fitted`] with the view's bounds. The context's
//!   CTM already carries the backing scale, so paths, gradients, masks and
//!   filter layers render at device pixels.
//! - `setFrameSize:` (the layout pass sets frames through it) and
//!   `viewDidChangeBackingProperties` (a move between a 1× and a 2× display)
//!   mark the view for redisplay, so it re-renders at the new size or
//!   density instead of stretching its last drawing.
//! - `intrinsicContentSize` reports the document's size, so the backend's
//!   intrinsic-content measure lays an unsized `Svg` out at its natural
//!   size, as every other leaf does.

use crate::{SvgOps, SvgProps};
use backend_macos::{MacosBackend, MacosNode};
use runtime_world::effect;

use objc2::rc::{Allocated, Retained};
use objc2::runtime::NSObject;
use objc2::{declare_class, msg_send, msg_send_id, mutability, ClassType, DeclaredClass};
use objc2_app_kit::NSView;
use objc2_foundation::{CGFloat, CGPoint, CGRect, CGSize, MainThreadMarker};

use std::any::Any;
use std::cell::RefCell;
use std::rc::Rc;

/// `NSViewLayerContentsRedrawOnSetNeedsDisplay`: when layer-backed (every
/// view under the backend's root is), redraw only when asked — the view asks
/// on resize and on a backing-scale change, so a resize never stretches the
/// previous drawing.
const LAYER_REDRAW_ON_SET_NEEDS_DISPLAY: isize = 1;

/// The opaque `CGContext` struct, so `-[NSGraphicsContext CGContext]`'s
/// return type encodes as `^{CGContext=}` — objc2 checks message-send
/// encodings in debug builds, and a `void *` return fails that check.
#[repr(C)]
struct CGContext {
    _opaque: [u8; 0],
}

// SAFETY: the encoding is the one the Objective-C runtime reports for
// `CGContextRef` (`struct CGContext *`).
unsafe impl objc2::RefEncode for CGContext {
    const ENCODING_REF: objc2::Encoding =
        objc2::Encoding::Pointer(&objc2::Encoding::Struct("CGContext", &[]));
}

pub(crate) struct SvgViewIvars {
    /// The parsed document; `None` until the first successful parse.
    tree: RefCell<Option<usvg::Tree>>,
    /// The document's size, kept so `intrinsicContentSize` and the handle's
    /// `intrinsic_size` need no re-parse.
    intrinsic: RefCell<Option<(f32, f32)>>,
}

declare_class!(
    /// `NSView` that paints a parsed SVG in `drawRect:`. Created by
    /// [`build_svg`]; the backend lays it out as a generic view.
    pub(crate) struct IdealystSvgNSView;

    unsafe impl ClassType for IdealystSvgNSView {
        type Super = NSView;
        type Mutability = mutability::MainThreadOnly;
        const NAME: &'static str = "IdealystSvgNSView";
    }

    impl DeclaredClass for IdealystSvgNSView {
        type Ivars = SvgViewIvars;
    }

    unsafe impl IdealystSvgNSView {
        #[method(isFlipped)]
        fn is_flipped(&self) -> bool {
            true
        }

        #[method(drawRect:)]
        fn draw_rect(&self, _dirty: CGRect) {
            self.paint_now();
        }

        #[method(intrinsicContentSize)]
        fn intrinsic_content_size(&self) -> CGSize {
            match self.intrinsic_size() {
                Some((w, h)) => CGSize::new(w as CGFloat, h as CGFloat),
                // NSViewNoIntrinsicMetric until the first parse lands.
                None => CGSize::new(-1.0, -1.0),
            }
        }

        #[method(setFrameSize:)]
        fn set_frame_size(&self, size: CGSize) {
            let _: () = unsafe { msg_send![super(self), setFrameSize: size] };
            let _: () = unsafe { msg_send![self, setNeedsDisplay: true] };
        }

        #[method(viewDidChangeBackingProperties)]
        fn view_did_change_backing_properties(&self) {
            let _: () = unsafe { msg_send![super(self), viewDidChangeBackingProperties] };
            let _: () = unsafe { msg_send![self, setNeedsDisplay: true] };
        }
    }
);

impl IdealystSvgNSView {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this: Allocated<Self> = mtm.alloc();
        let this = this.set_ivars(SvgViewIvars {
            tree: RefCell::new(None),
            intrinsic: RefCell::new(None),
        });
        let this: Retained<Self> = unsafe {
            msg_send_id![
                super(this),
                initWithFrame: CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(0.0, 0.0))
            ]
        };
        let _: () = unsafe {
            msg_send![&*this, setLayerContentsRedrawPolicy: LAYER_REDRAW_ON_SET_NEEDS_DISPLAY]
        };
        this
    }

    /// Store a new document and ask for a redraw.
    fn install_tree(&self, tree: usvg::Tree) {
        let size = tree.size();
        *self.ivars().intrinsic.borrow_mut() = Some((size.width(), size.height()));
        *self.ivars().tree.borrow_mut() = Some(tree);
        let _: () = unsafe { msg_send![self, setNeedsDisplay: true] };
    }

    fn intrinsic_size(&self) -> Option<(f32, f32)> {
        *self.ivars().intrinsic.borrow()
    }

    fn paint_now(&self) {
        let tree = self.ivars().tree.borrow();
        let Some(tree) = tree.as_ref() else { return };
        let gc: Option<Retained<NSObject>> =
            unsafe { msg_send_id![objc2::class!(NSGraphicsContext), currentContext] };
        let Some(gc) = gc else { return };
        let ctx: *mut CGContext = unsafe { msg_send![&gc, CGContext] };
        let ctx = ctx as crate::cg::CGContextRef;
        if ctx.is_null() {
            return;
        }
        let bounds: CGRect = unsafe { msg_send![self, bounds] };
        crate::cg::paint_fitted(ctx, tree, (bounds.size.width as f32, bounds.size.height as f32));
    }

    /// `view` as this class, if it is one.
    fn from_view(view: &NSView) -> Option<&Self> {
        if view.class() != Self::class() {
            return None;
        }
        // SAFETY: the runtime class is exactly this subclass.
        Some(unsafe { &*(view as *const NSView as *const Self) })
    }
}

pub(crate) static OPS: &dyn SvgOps = &MacosSvgOps;

/// Build the `NSView` for one `Svg` payload and bind its markup. Called by
/// the `Registry<MacosBackend>` mount handler in lib.rs.
pub(crate) fn build_svg(props: &Rc<SvgProps>, backend: &Rc<RefCell<MacosBackend>>) -> MacosNode {
    let mut b = backend.borrow_mut();
    let view = IdealystSvgNSView::new(b.mtm());
    // SAFETY: `IdealystSvgNSView` is an `NSView` subclass.
    let ns_view: Retained<NSView> = unsafe { Retained::cast(view.clone()) };
    b.register_external_view(&ns_view);
    // Lay out at the document's size unless the author's style sizes it.
    b.install_intrinsic_content_measure(&ns_view);
    drop(b);

    let backend_for_effect = Rc::downgrade(backend);
    let props = props.clone();
    effect(move || {
        let markup = (props.markup)();
        match crate::cg::parse(&markup) {
            Ok(tree) => {
                let size = (tree.size().width(), tree.size().height());
                let size_changed = view.intrinsic_size() != Some(size);
                view.install_tree(tree);
                // A new document size needs a re-measure. Skipped while the
                // backend is borrowed: that is only inside a backend call,
                // and the layout pass after it measures the new size anyway.
                if size_changed {
                    if let Some(b) = backend_for_effect.upgrade() {
                        if let Ok(mut b) = b.try_borrow_mut() {
                            let v: &NSView = &view;
                            b.intrinsic_content_size_changed(v);
                        }
                    }
                }
                if let Some(cb) = &props.on_load {
                    cb();
                }
            }
            Err(e) => {
                if let Some(cb) = &props.on_error {
                    cb(e);
                }
            }
        }
    });

    MacosNode::View(ns_view)
}

struct MacosSvgOps;

impl SvgOps for MacosSvgOps {
    fn intrinsic_size(&self, node: &dyn Any) -> Option<(f32, f32)> {
        let MacosNode::View(view) = node.downcast_ref::<MacosNode>()? else {
            return None;
        };
        IdealystSvgNSView::from_view(view)?.intrinsic_size()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A detached view reports no size until parsed, then its document's
    /// size; it is flipped (the painter draws y-down).
    #[test]
    fn view_reports_document_size_and_is_flipped() {
        // SAFETY: the view is never shown; creating and querying a detached
        // NSView off the main thread is safe in practice and is all this
        // test does.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        let view = IdealystSvgNSView::new(mtm);
        let before: CGSize = unsafe { msg_send![&view, intrinsicContentSize] };
        assert_eq!((before.width, before.height), (-1.0, -1.0));
        view.install_tree(crate::cg::parse(crate::filter::CHECK_GLOW).expect("parses"));
        let after: CGSize = unsafe { msg_send![&view, intrinsicContentSize] };
        assert_eq!((after.width, after.height), (120.0, 120.0));
        let flipped: bool = unsafe { msg_send![&view, isFlipped] };
        assert!(flipped);
        let ns: &NSView = &view;
        assert!(IdealystSvgNSView::from_view(ns).is_some());
    }

    /// The view draws itself: `cacheDisplayInRect:toBitmapImageRep:` runs
    /// its real `drawRect:` (through AppKit's `NSGraphicsContext`) at a
    /// given size, so this checks the view end to end — flip, fit and paint.
    #[test]
    fn view_draws_through_appkit() {
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        let view = IdealystSvgNSView::new(mtm);
        // Red top half, nothing below; a 2:1 document in a 100×100 view
        // fits to 100×50, centred: rows 25..75, red in rows 25..50.
        view.install_tree(
            crate::cg::parse(
                r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="100">
                    <rect width="200" height="50" fill="#ff0000"/></svg>"##,
            )
            .expect("parses"),
        );
        let _: () = unsafe { msg_send![&view, setFrameSize: CGSize::new(100.0, 100.0)] };
        let bounds: CGRect = unsafe { msg_send![&view, bounds] };
        let rep: Option<Retained<NSObject>> =
            unsafe { msg_send_id![&view, bitmapImageRepForCachingDisplayInRect: bounds] };
        let rep = rep.expect("bitmap rep");
        let _: () = unsafe { msg_send![&view, cacheDisplayInRect: bounds, toBitmapImageRep: &*rep] };
        // `colorAtX:y:` is top-down (y = 0 is the top row).
        let alpha_at = |x: isize, y: isize| -> f64 {
            let c: Option<Retained<NSObject>> = unsafe { msg_send_id![&rep, colorAtX: x, y: y] };
            let c = c.expect("colour");
            unsafe { msg_send![&c, alphaComponent] }
        };
        let red_at = |x: isize, y: isize| -> f64 {
            let c: Option<Retained<NSObject>> = unsafe { msg_send_id![&rep, colorAtX: x, y: y] };
            let c = c.expect("colour");
            unsafe { msg_send![&c, redComponent] }
        };
        let w: isize = unsafe { msg_send![&rep, pixelsWide] };
        // Sample by fraction, so the rep's backing scale doesn't matter.
        let at = |fx: f64, fy: f64| ((fx * w as f64) as isize, (fy * w as f64) as isize);
        let (x, y) = at(0.5, 0.375);
        assert!(alpha_at(x, y) > 0.9 && red_at(x, y) > 0.9, "red band in the upper middle");
        let (x, y) = at(0.5, 0.1);
        assert!(alpha_at(x, y) < 0.1, "letterbox band above is empty");
        let (x, y) = at(0.5, 0.6);
        assert!(alpha_at(x, y) < 0.1, "lower half of the document is empty");
    }
}
