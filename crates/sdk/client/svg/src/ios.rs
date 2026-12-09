//! iOS implementation of the SVG SDK — native vector renderer.
//!
//! Parses the markup with `usvg`, stashes the resulting tree on a
//! `UIView` subclass, and replays it into the current `CGContext`
//! from the view's `drawRect:` through the Core Graphics painter shared
//! with macOS ([`crate::cg`]). No rasterization step (a filter's blurred
//! layers aside) — the view re-draws at the device's pixel resolution
//! every time UIKit asks, so the output stays crisp through resize,
//! scroll, transform, and screen scale changes.
//!
//! # View subclass: [`IdealystSvgView`]
//!
//! - Overrides `drawRect:` to paint the parsed `usvg::Tree` with
//!   [`crate::cg::paint_fitted`].
//! - Overrides `layoutSubviews` so a bounds change triggers a redraw
//!   (`contentMode = UIViewContentModeRedraw` covers bounds changes;
//!   `layoutSubviews` also covers a parent's sublayer transform).
//! - Stores the parsed tree + intrinsic size in ivars (`SvgViewIvars`).
//!
//! # Re-parsing
//!
//! The Effect closure parses on every markup change. Parsing usvg
//! costs a few ms for typical icons; the result is cached on the view
//! until the next markup change, so `drawRect:` itself only walks
//! the tree (no parse). Markup rebuilt every frame would make the parse
//! dominate.

use crate::{SvgOps, SvgProps};
use backend_ios::{IosBackend, IosNode};
use runtime_world::effect;

use objc2::rc::{Allocated, Retained};
use objc2::runtime::AnyObject;
use objc2::{declare_class, msg_send, msg_send_id, mutability, ClassType, DeclaredClass};
use objc2_foundation::{CGFloat, CGPoint, CGRect, CGSize, MainThreadMarker};
use objc2_ui_kit::UIView;

use std::any::Any;
use std::cell::RefCell;
use std::ffi::c_void;
use std::rc::Rc;

extern "C" {
    /// The current `CGContextRef`. Inside `drawRect:` UIKit has pushed the
    /// view's context; elsewhere it is NULL.
    fn UIGraphicsGetCurrentContext() -> *mut c_void;
}

// ============================================================================
// Per-view state (lives in ivars)
// ============================================================================

pub(crate) struct SvgViewIvars {
    /// Parsed tree. `RefCell` so the Effect closure can swap it on
    /// markup change without mutating through `&self`. `Option`
    /// because the view may be allocated before the first parse
    /// lands.
    tree: RefCell<Option<usvg::Tree>>,
    /// Cached natural size from `tree.size()`. Read by the
    /// `intrinsic_size` op via the OPS table — saves a re-parse just
    /// to query dimensions.
    intrinsic: RefCell<Option<(f32, f32)>>,
}

// ============================================================================
// UIView subclass
// ============================================================================

declare_class!(
    /// Custom UIView subclass that walks a parsed SVG tree against
    /// the current CGContext in its `drawRect:`. Created by
    /// [`build_svg`]; the framework registers it as a regular
    /// `IosNode::View` so layout/touch/animation paths see it as a
    /// generic UIView.
    pub(crate) struct IdealystSvgView;

    unsafe impl ClassType for IdealystSvgView {
        type Super = UIView;
        type Mutability = mutability::MainThreadOnly;
        const NAME: &'static str = "IdealystSvgView";
    }

    impl DeclaredClass for IdealystSvgView {
        type Ivars = SvgViewIvars;
    }

    unsafe impl IdealystSvgView {
        // Override drawRect: to paint the SVG tree. UIKit invokes
        // this whenever the view's content is invalidated — initial
        // display, `setNeedsDisplay`, bounds change (because we set
        // `contentMode = UIViewContentModeRedraw` at init), etc.
        #[method(drawRect:)]
        fn draw_rect(&self, _dirty_rect: CGRect) {
            self.paint_now();
        }

        // contentMode = Redraw triggers drawRect on bounds change but
        // not directly on transform changes. Force a redraw from
        // layoutSubviews too — covers the case where the parent uses
        // sublayer transforms and our bounds technically stay the
        // same while our visual size changes.
        // The document's size (`usvg::Tree::size`, from its width/height
        // or viewBox), so the backend's intrinsic-content measure lays an
        // unsized `Svg` out at its natural size, as web (an inline-block
        // `<svg>`), Android (`install_intrinsic_size_measure`) and Windows
        // (an `image()`) do. `UIViewNoIntrinsicMetric` (-1) until
        // the first parse lands.
        #[method(intrinsicContentSize)]
        fn intrinsic_content_size(&self) -> CGSize {
            match self.intrinsic_size() {
                Some((w, h)) => CGSize::new(w as CGFloat, h as CGFloat),
                None => CGSize::new(-1.0, -1.0),
            }
        }

        #[method(layoutSubviews)]
        fn layout_subviews(&self) {
            let _: () = unsafe { msg_send![super(self), layoutSubviews] };
            let _: () = unsafe { msg_send![self, setNeedsDisplay] };
        }
    }
);

impl IdealystSvgView {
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
        // Opaque = NO so the SVG's transparent regions show the
        // parent's background. UIView's default is YES for performance,
        // which would composite over an undefined background and
        // produce garbage in the see-through areas.
        let _: () = unsafe { msg_send![&*this, setOpaque: false] };
        // backgroundColor = nil — same reason. Without this UIView
        // fills its bounds with white before drawRect: runs.
        let _: () = unsafe { msg_send![&*this, setBackgroundColor: std::ptr::null::<AnyObject>()] };
        // UIViewContentModeRedraw (= 4) — invalidates content on
        // bounds change so the SVG re-rasters at the new pixel
        // resolution instead of stretching its previous output.
        let _: () = unsafe { msg_send![&*this, setContentMode: 4i64] };
        this
    }

    /// Swap the cached tree + intrinsic size and invalidate the
    /// view's content so UIKit re-runs `drawRect:` on the next pass.
    fn install_tree(&self, tree: usvg::Tree) {
        let size = tree.size();
        *self.ivars().intrinsic.borrow_mut() = Some((size.width(), size.height()));
        *self.ivars().tree.borrow_mut() = Some(tree);
        let _: () = unsafe { msg_send![self, setNeedsDisplay] };
    }

    fn intrinsic_size(&self) -> Option<(f32, f32)> {
        *self.ivars().intrinsic.borrow()
    }

    /// Walk the cached tree into the current `CGContext`. Called
    /// from `drawRect:`. Bails silently if no tree is installed yet
    /// (the Effect closure hasn't fired) — better than an
    /// `unwrap()` half-second after view alloc.
    fn paint_now(&self) {
        let ctx = unsafe { UIGraphicsGetCurrentContext() };
        if ctx.is_null() {
            return;
        }
        let tree_borrow = self.ivars().tree.borrow();
        let Some(tree) = tree_borrow.as_ref() else {
            return;
        };
        let bounds: CGRect = unsafe { msg_send![self, bounds] };
        crate::cg::paint_fitted(ctx, tree, (bounds.size.width as f32, bounds.size.height as f32));
    }
}

// ============================================================================
// Public API: register + build + ops
// ============================================================================

pub(crate) static OPS: &dyn SvgOps = &IosSvgOps;

/// Build the native iOS SVG view for `props`. Called by the
/// `Registry<IosBackend>` mount handler in lib.rs.
pub(crate) fn build_svg(props: &Rc<SvgProps>, backend: &Rc<RefCell<IosBackend>>) -> IosNode {
    let mut b = backend.borrow_mut();
    let view = IdealystSvgView::new(b.mtm());
    // Cast to UIView so we can register it with the backend's
    // layout tree + return a generic IosNode::View. Obj-C dispatch
    // still reaches IdealystSvgView's drawRect on the same pointer.
    let view_uiview: Retained<UIView> = unsafe { Retained::cast(view) };
    b.register_external_view(&view_uiview);
    // Lay out at the document's size unless the author's style sizes it
    // (`intrinsicContentSize` above).
    b.install_intrinsic_content_measure(&view_uiview);
    drop(b);
    let backend_for_effect = Rc::downgrade(backend);
    // Re-cast back to IdealystSvgView for install_tree access. The
    // raw pointer is identical; the cast is a Rust type-system
    // dance, not a runtime conversion.
    let view_svg: Retained<IdealystSvgView> =
        unsafe { Retained::cast(view_uiview.clone()) };

    let view_for_effect = view_svg.clone();
    let props_clone = props.clone();
    effect(move || {
        let markup = (props_clone.markup)();
        match crate::cg::parse(&markup) {
            Ok(tree) => {
                let size_changed =
                    view_for_effect.intrinsic_size() != Some((tree.size().width(), tree.size().height()));
                view_for_effect.install_tree(tree);
                // A new document size needs a re-measure (Taffy caches a
                // clean node's size). Skipped when the backend is busy:
                // that is only inside a backend call, and the layout pass
                // that follows it measures the new size anyway.
                if size_changed {
                    if let Some(b) = backend_for_effect.upgrade() {
                        if let Ok(mut b) = b.try_borrow_mut() {
                            let view: &UIView = &view_for_effect;
                            b.intrinsic_content_size_changed(view);
                        }
                    }
                }
                if let Some(cb) = &props_clone.on_load {
                    cb();
                }
            }
            Err(e) => {
                if let Some(cb) = &props_clone.on_error {
                    cb(e);
                }
            }
        }
    });

    IosNode::View(view_uiview)
}

struct IosSvgOps;

impl SvgOps for IosSvgOps {
    fn intrinsic_size(&self, node: &dyn Any) -> Option<(f32, f32)> {
        let ios_node = node.downcast_ref::<IosNode>()?;
        let IosNode::View(view) = ios_node else {
            return None;
        };
        // Downcast the UIView back to our subclass by reading the
        // Obj-C runtime class. Avoids needing a thread-local
        // side-table for intrinsic size — the data lives where the
        // view lives, freed automatically when the view drops.
        let view_class = view.class();
        let target_class = IdealystSvgView::class();
        if view_class != target_class {
            return None;
        }
        let svg_view: &IdealystSvgView =
            unsafe { &*(&**view as *const UIView as *const IdealystSvgView) };
        svg_view.intrinsic_size()
    }
}

// These run on the iOS simulator, not the host (the view is UIKit):
// `cargo test -p svg --lib --target aarch64-apple-ios-sim --no-run`, then
// `xcrun simctl spawn <booted udid> <the test binary>`. The painter's pixel
// tests live in `cg.rs` and run there too, and on the macOS host.
#[cfg(test)]
mod tests {
    use super::*;

    /// REGRESSION: an `Svg` with no size of its own collapsed to 0×0 on
    /// iOS — the view reported no intrinsic size, so the backend's
    /// intrinsic-content measure (which `build_svg` installs) had nothing
    /// to lay out. The view must report its document's size once parsed.
    /// (Taffy reading `intrinsicContentSize` is the image primitive's
    /// measure, exercised by every iOS image.)
    #[test]
    fn regression_ios_unsized_svg_reports_its_document_size() {
        // SAFETY: the test harness runs off the main thread; creating and
        // querying a detached UIView (never shown) there is safe in
        // practice and is all this test does.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        let view = IdealystSvgView::new(mtm);
        let before: CGSize = unsafe { msg_send![&view, intrinsicContentSize] };
        assert_eq!((before.width, before.height), (-1.0, -1.0), "no metric before a parse");
        view.install_tree(crate::cg::parse(crate::filter::CHECK_GLOW).expect("parses"));
        let after: CGSize = unsafe { msg_send![&view, intrinsicContentSize] };
        assert_eq!((after.width, after.height), (120.0, 120.0));
    }
}
