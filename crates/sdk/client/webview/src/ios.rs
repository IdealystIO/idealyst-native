//! iOS hosting of the WebView SDK's `WKWebView` ([`crate::apple`]): on the
//! UIKit backend, and over the GPU shell (`host-ios-gpu`).
//!
//! On the UIKit backend the view is a plain `UIView`:
//! `register_external_view` gives it a layout node, so the flex tree sizes
//! and places it like any view, and it is returned as `IosNode::View`.
//! Author callbacks are committed with the backend's
//! `newcore::schedule_flush`.
//!
//! On the GPU shell the engine draws every pixel and cannot draw a page, so
//! the view goes through `render_api::native_view`: [`install`] registers a
//! factory, and once the shell has set its surface view as the parent the
//! engine builds the view as the payload mounts and places it after every
//! frame ([`GpuLeaf`]). The web view sits in a clip view at the part of the
//! node its scrolling ancestors leave visible ([`crate::placement`]); what
//! the engine painted over the page is masked out of the clip view's layer
//! and left out of its hit area, so a panel or menu drawn above the page
//! shows through it and takes its own touches.

use std::any::{Any, TypeId};
use std::cell::RefCell;
use std::rc::Rc;

use backend_ios::{IosBackend, IosNode};
use objc2::rc::{Allocated, Retained};
use objc2::runtime::{AnyObject, Bool, NSObjectProtocol};
use objc2::{class, declare_class, msg_send, msg_send_id, mutability, ClassType, DeclaredClass};
use objc2_foundation::{CGPoint, CGRect, CGSize, MainThreadMarker};
use objc2_ui_kit::UIView;
use render_api::native_view::{
    native_scale, register_native_view, NativeParent, NativePlacement, NativeRect, NativeView, NativeViewCx,
};

use crate::placement::{self, Frame, Layout};
use crate::{apple, native_leaf, WebViewOps, WebViewProps};

pub(crate) static OPS: &dyn WebViewOps = &IosWebViewOps;

/// Build the `WKWebView` for one `WebView` payload, hosted as a view.
pub(crate) fn build(props: &Rc<WebViewProps>, backend: &Rc<RefCell<IosBackend>>) -> IosNode {
    let mtm = backend.borrow().mtm();
    let web_view = apple::attach(props, mtm, backend_ios::newcore::schedule_flush);
    // A `WKWebView` is a `UIView` subclass: the cast is the type system's,
    // not a conversion.
    let view: Retained<UIView> = unsafe { Retained::cast(web_view) };
    backend.borrow_mut().register_external_view(&view);
    IosNode::View(view)
}

/// Register the native-view factory for `WebView` payloads. Safe to call
/// more than once: a later registration replaces the earlier one.
pub(crate) fn install() {
    register_native_view(TypeId::of::<WebViewProps>(), Rc::new(build_gpu));
}

fn build_gpu(payload: &Rc<dyn Any>, cx: &NativeViewCx) -> Rc<dyn NativeView> {
    let props = payload.clone().downcast::<WebViewProps>().expect("the factory is registered for WebViewProps");
    let mtm = MainThreadMarker::new().expect("a native view is built on the main thread");
    native_leaf::set_flush(cx.flush.clone());
    let NativeParent::UiKit { ui_view } = cx.parent else {
        panic!("webview: an iOS host set a {:?} parent", cx.parent);
    };
    // SAFETY: the shell keeps its surface view alive while the app runs,
    // which outlives every node mounted in it.
    let parent: &UIView = unsafe { &*ui_view.as_ptr().cast::<UIView>() };
    let web_view: Retained<UIView> = unsafe { Retained::cast(apple::attach(&props, mtm, native_leaf::flush)) };
    let clip = ClipView::new(mtm);
    unsafe {
        let _: () = msg_send![&clip, setClipsToBounds: true];
        let _: () = msg_send![&clip, setHidden: true];
        let _: () = msg_send![&clip, addSubview: &*web_view];
        let _: () = msg_send![parent, addSubview: &*clip];
    }
    let leaf = Rc::new(GpuLeaf { clip, web_view, last: RefCell::new(None) });
    native_leaf::built(&props, leaf.clone());
    leaf
}

pub(crate) struct ClipIvars {
    /// What the engine painted over the page, in the view's own points.
    holes: RefCell<Vec<Frame>>,
}

declare_class!(
    /// The clip view a GPU shell's `WKWebView` sits in: clips the page to
    /// what its scrollers leave visible, and takes no touch in a hole (a
    /// panel the engine drew over the page), so the touch falls through to
    /// the surface view under it.
    pub(crate) struct ClipView;

    unsafe impl ClassType for ClipView {
        type Super = UIView;
        type Mutability = mutability::MainThreadOnly;
        const NAME: &'static str = "IdealystWebViewClip";
    }

    impl DeclaredClass for ClipView {
        type Ivars = ClipIvars;
    }

    unsafe impl NSObjectProtocol for ClipView {}

    unsafe impl ClipView {
        #[method(pointInside:withEvent:)]
        fn point_inside(&self, point: CGPoint, event: *mut AnyObject) -> Bool {
            if in_hole(&self.ivars().holes.borrow(), point) {
                return Bool::NO;
            }
            unsafe { msg_send![super(self), pointInside: point, withEvent: event] }
        }
    }
);

impl ClipView {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this: Allocated<Self> = mtm.alloc();
        let this = this.set_ivars(ClipIvars { holes: RefCell::new(Vec::new()) });
        unsafe { msg_send_id![super(this), initWithFrame: cg(Frame { x: 0.0, y: 0.0, width: 0.0, height: 0.0 })] }
    }
}

/// `point` falls in one of `holes`.
fn in_hole(holes: &[Frame], point: CGPoint) -> bool {
    holes.iter().any(|h| h.contains(point.x as f64, point.y as f64))
}

fn cg(f: Frame) -> CGRect {
    CGRect::new(CGPoint::new(f.x as _, f.y as _), CGSize::new(f.width as _, f.height as _))
}

/// One `WKWebView` the GPU shell placed over its surface, and its clip
/// view.
pub(crate) struct GpuLeaf {
    clip: Retained<ClipView>,
    web_view: Retained<UIView>,
    /// The layout [`NativeView::place_covered`] last applied (`Some(None)`:
    /// hidden).
    last: RefCell<Option<Option<Layout>>>,
}

impl NativeView for GpuLeaf {
    fn place(&self, at: Option<NativePlacement>) {
        self.place_covered(at, &[]);
    }

    fn place_covered(&self, at: Option<NativePlacement>, covered: &[NativeRect]) {
        let next = placement::layout(at, covered, native_scale());
        if self.last.borrow().as_ref() == Some(&next) {
            return;
        }
        match &next {
            None => {
                let _: () = unsafe { msg_send![&self.clip, setHidden: true] };
            }
            Some(layout) => unsafe {
                let _: () = msg_send![&self.clip, setFrame: cg(layout.clip)];
                let _: () = msg_send![&self.web_view, setFrame: cg(layout.page)];
                *self.clip.ivars().holes.borrow_mut() = layout.holes.clone();
                let layer: *mut AnyObject = msg_send![&self.clip, layer];
                match &layout.shown {
                    None => {
                        let none: *mut AnyObject = std::ptr::null_mut();
                        let _: () = msg_send![layer, setMask: none];
                    }
                    Some(shown) => {
                        let black: *mut AnyObject = msg_send![class!(UIColor), blackColor];
                        let opaque: apple::CGColorRef = msg_send![black, CGColor];
                        let bounds = cg(Frame { x: 0.0, y: 0.0, ..layout.clip });
                        let pieces: Vec<CGRect> = shown.iter().copied().map(cg).collect();
                        let mask = apple::mask_layer(bounds, &pieces, opaque);
                        let _: () = msg_send![layer, setMask: &*mask];
                    }
                }
                let _: () = msg_send![&self.clip, setHidden: false];
            },
        }
        *self.last.borrow_mut() = Some(next);
    }

    fn release(&self) {
        // The web view's delegate, message handler and url effect go with
        // the mount (`apple::attach`); this only takes the views down.
        unsafe {
            self.web_view.removeFromSuperview();
            self.clip.removeFromSuperview();
        }
    }
}

/// The `WKWebView` behind a handle's node: the UIKit backend's view, or the
/// GPU shell's [`GpuLeaf`] (see `native_leaf::take_built`).
fn web_view_of(node: &dyn Any) -> Option<&UIView> {
    let view: &UIView = if let Some(IosNode::View(view)) = node.downcast_ref::<IosNode>() {
        view
    } else if let Some(leaf) = node.downcast_ref::<GpuLeaf>() {
        &leaf.web_view
    } else {
        return None;
    };
    apple::is_web_view(view).then_some(view)
}

struct IosWebViewOps;

impl WebViewOps for IosWebViewOps {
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
