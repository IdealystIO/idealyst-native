//! Hit slop on iOS: a press that lands just past a control's box goes to
//! the control (`StyleRules::hit_slop_*`, `min_hit_size`).
//!
//! The rules live in `runtime_shared::touch::hit_slop`; this module
//! describes the UIKit view tree to them ([`ViewTree`]) and puts them in the
//! one place UIKit decides where a touch goes: `hitTest:withEvent:`. UIKit
//! hands the touch to whatever view that returns, keeps the touch's real
//! location, and gathers gesture recognizers from the returned view up its
//! superview chain, so a tap or a scroll pan on an ancestor sees the touch
//! as it would a press on the box.
//!
//! ## One resolution per press
//!
//! Every framework `hitTest:` override (`IdealystTouchView`,
//! `IdealystScrollView`, `IdealystAnchorView`, the portal container,
//! the virtualizer's collection view) calls [`hit_test`] with its own
//! ordinary hit test. The outermost framework view on the touch's path sets
//! a thread-local flag and runs slop resolution; every framework view
//! below it, reached while the flag is set, answers with its ordinary hit
//! test. The outermost view is the layer: the app's root view or a portal
//! container, each of which the `UIWindow` asks in turn, topmost first. UIKit
//! views between framework views (a `UINavigationController`'s containers)
//! are part of the layer; their `clipsToBounds` limits slop like any
//! ancestor's. A portal container answers only inside its subviews' frames,
//! so a popover's slop ends at the popover content's frame; a modal with a
//! full-window backdrop has none to end at.
//!
//! The flag stays set for the whole outermost call, the ordinary hit test at
//! the end included, and a guard clears it on every exit.
//!
//! ## No side effects
//!
//! UIKit may call `hitTest:` several times for one touch, with the backend
//! borrowed, and with hover or nil events. Resolution reads view state and
//! returns a view; it writes nothing, and takes no backend borrow. It
//! reads the registry, which is a thread-local and not the backend. The
//! style's slop is resolved to plain numbers in `apply_style` ([`sync`]),
//! never here, because resolving a token is a reactive read.
//!
//! ## Which views count
//!
//! Rects and points are in the outermost view's bounds space
//! (`convertRect:toView:`, whose result for a transformed view is the
//! bounding rect). A candidate is a registered view inside that view that
//! takes a press ([`crate::hit_slop_policy::takes_slop`]) and accepts hits
//! itself (not hidden, interaction on, alpha at least 0.01). Anything above
//! it that stops hits (hidden ancestors, `userInteractionEnabled = NO`,
//! `pointer_events: none`, a cover) shows up at the probe point, where the
//! owner has to be the candidate.

use std::cell::RefCell;

use objc2::rc::{Retained, Weak};
use objc2::{msg_send, msg_send_id, ClassType};
use objc2_foundation::{CGFloat, CGPoint, CGRect};
use objc2_ui_kit::{UIEvent, UIView};
use runtime_shared::touch::hit_slop::{resolve, HitAt, HitRect, HitSlop, HitSlopTree, SlopCandidate};
use runtime_shared::TouchPoint;

use crate::hit_slop_policy::{
    clipped_by, event_allows_slop, nearest_owner, should_resolve, takes_slop, view_clips,
    Reentry, SlopTable, ViewFacts,
};

thread_local! {
    /// Views whose style asks for slop. A thread-local, not a field of the
    /// backend: `hitTest:` can run while the backend is borrowed.
    static TABLE: RefCell<SlopTable<Weak<UIView>>> = RefCell::new(SlopTable::new());
    static REENTRY: Reentry = const { Reentry::new() };
}

/// Record what `view`'s style asks for. Called by `apply_style` on every
/// style pass with [`HitSlop::of`]'s answer, `None` when the style asks for
/// nothing, which drops an earlier entry.
pub(crate) fn sync(view: &UIView, slop: Option<HitSlop>) {
    let key = view as *const UIView as usize;
    TABLE.with(|t| {
        // `try_borrow_mut`: never reached from inside a table read, but a
        // missed write costs one press its slop where a panic costs the app.
        if let Ok(mut t) = t.try_borrow_mut() {
            t.set(
                key,
                slop,
                |w| w.load().is_some_and(|v| std::ptr::eq(&*v, view)),
                || Weak::from(view),
            );
        }
    });
}

/// Drop the entry of the view at `key`, which is being torn down.
pub(crate) fn forget(key: usize) {
    TABLE.with(|t| {
        if let Ok(mut t) = t.try_borrow_mut() {
            t.forget(key);
        }
    });
}

fn registry_is_empty() -> bool {
    TABLE.with(|t| t.try_borrow().map_or(true, |t| t.is_empty()))
}

/// Whether `event` is a primary press (see
/// [`crate::hit_slop_policy::event_allows_slop`]).
fn event_is_press(event: Option<&UIEvent>) -> bool {
    let Some(event) = event else { return event_allows_slop(None, 0) };
    // SAFETY: `type` and `buttonMask` are plain getters on a live event.
    let kind = unsafe { event.r#type() }.0;
    // `buttonMask` is iOS 13.4+; an older system has no pointer buttons.
    let responds: bool = unsafe { msg_send![event, respondsToSelector: objc2::sel!(buttonMask)] };
    let mask = if responds { unsafe { event.buttonMask() }.0 } else { 0 };
    event_allows_slop(Some(kind), mask)
}

/// The view a `hitTest:withEvent:` override answers with, slop included.
///
/// `ordinary` is the override's own hit test without slop, at a point in
/// `view`'s space. See the module docs for the nesting.
pub(crate) fn hit_test(
    view: &UIView,
    point: CGPoint,
    event: Option<&UIEvent>,
    ordinary: &dyn Fn(CGPoint) -> Option<Retained<UIView>>,
) -> Option<Retained<UIView>> {
    // The cheap exits first: no registered slop (one thread-local read), or
    // already inside the outermost call.
    if registry_is_empty() || REENTRY.with(|r| r.is_set()) {
        return ordinary(point);
    }
    if !should_resolve(false, false, event_is_press(event)) {
        return ordinary(point);
    }
    REENTRY.with(|r| {
        let Some(_guard) = r.enter() else { return ordinary(point) };
        let live = snapshot();
        if live.is_empty() {
            return ordinary(point);
        }
        let Some(root_ref) = (unsafe { Retained::retain(view as *const UIView as *mut UIView) }).map(ViewRef) else {
            return ordinary(point);
        };
        let tree = ViewTree { root: view, root_ref, ordinary, live };
        let p = TouchPoint::new(point.x as f32, point.y as f32);
        match resolve(&tree, p) {
            Some(press) => {
                let at = CGPoint { x: press.at.x as f64, y: press.at.y as f64 };
                ordinary(at).or_else(|| ordinary(point))
            }
            None => ordinary(point),
        }
    })
}

/// The registered views that are still alive. The registry borrow ends
/// here: resolution calls into UIKit and the override again.
fn snapshot() -> Vec<Live> {
    TABLE.with(|t| match t.try_borrow_mut() {
        Ok(mut t) => t
            .live(|w| w.load())
            .into_iter()
            .map(|(_, view, slop)| Live { view, slop })
            .collect(),
        Err(_) => Vec::new(),
    })
}

struct Live {
    view: Retained<UIView>,
    slop: HitSlop,
}

/// A view as a node of the tree: compared by address.
#[derive(Clone)]
struct ViewRef(Retained<UIView>);

impl PartialEq for ViewRef {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(&*self.0, &*other.0)
    }
}

struct ViewTree<'a> {
    /// The outermost framework view: the layer, and the space of every
    /// rect and point.
    root: &'a UIView,
    root_ref: ViewRef,
    ordinary: &'a dyn Fn(CGPoint) -> Option<Retained<UIView>>,
    live: Vec<Live>,
}

fn cg(p: TouchPoint) -> CGPoint {
    CGPoint { x: p.x as f64, y: p.y as f64 }
}

fn rect_of(r: CGRect) -> HitRect {
    HitRect::new(r.origin.x as f32, r.origin.y as f32, r.size.width as f32, r.size.height as f32)
}

fn is_kind(view: &UIView, class: &objc2::runtime::AnyClass) -> bool {
    unsafe { msg_send![view, isKindOfClass: class] }
}

fn superview_of(view: &UIView) -> Option<Retained<UIView>> {
    unsafe { msg_send_id![view, superview] }
}

/// What UIKit and the framework say `view` is.
fn facts_of(view: &UIView) -> ViewFacts {
    use crate::imp::touch::IdealystTouchView;
    let control = is_kind(view, objc2::class!(UIControl));
    let touch_view = is_kind(view, IdealystTouchView::class());
    let touch_view_takes_press = touch_view && {
        // SAFETY: the dynamic class was just confirmed.
        let tv = unsafe { &*(view as *const UIView as *const IdealystTouchView) };
        tv.takes_press()
    };
    // Any recognizer is a cost; read them only on views that could have one
    // and are not already known to take a press.
    let enabled_tap_recognizer = !(control || touch_view_takes_press) && has_enabled_tap_recognizer(view);
    ViewFacts {
        control,
        slider: control && is_kind(view, objc2::class!(UISlider)),
        text_view: is_kind(view, objc2::class!(UITextView)),
        scroll_view: is_kind(view, objc2::class!(UIScrollView)),
        touch_view_takes_press,
        enabled_tap_recognizer,
    }
}

fn has_enabled_tap_recognizer(view: &UIView) -> bool {
    let recognizers: Option<Retained<objc2_foundation::NSArray<objc2::runtime::NSObject>>> =
        unsafe { msg_send_id![view, gestureRecognizers] };
    let Some(recognizers) = recognizers else { return false };
    let tap = objc2::class!(UITapGestureRecognizer);
    recognizers.iter().any(|r| {
        is_kind_obj(r, tap) && {
            let enabled: bool = unsafe { msg_send![r, isEnabled] };
            enabled
        }
    })
}

fn is_kind_obj(obj: &objc2::runtime::NSObject, class: &objc2::runtime::AnyClass) -> bool {
    unsafe { msg_send![obj, isKindOfClass: class] }
}

/// UIKit's own eligibility for a hit, read off the view alone.
fn accepts_hits(view: &UIView) -> bool {
    let hidden: bool = unsafe { msg_send![view, isHidden] };
    let interactive: bool = unsafe { msg_send![view, isUserInteractionEnabled] };
    let alpha: CGFloat = unsafe { msg_send![view, alpha] };
    backend_apple_core::z_order::uikit_accepts_hits(hidden, interactive, alpha as f64)
}

impl ViewTree<'_> {
    fn is_root(&self, view: &UIView) -> bool {
        std::ptr::eq(view, self.root)
    }

    fn inside_root(&self, view: &UIView) -> bool {
        !self.is_root(view) && unsafe { msg_send![view, isDescendantOfView: self.root] }
    }
}

impl HitSlopTree for ViewTree<'_> {
    type Node = ViewRef;

    fn hit_at(&self, p: TouchPoint) -> Option<HitAt<ViewRef>> {
        let hit = (self.ordinary)(cg(p))?;
        // Hit view up to the root: the nearest owner on the way.
        let mut chain = Vec::new();
        let mut cur = Some(hit);
        while let Some(view) = cur {
            let at_root = self.is_root(&view);
            chain.push((ViewRef(view.clone()), facts_of(&view)));
            if at_root {
                break;
            }
            cur = superview_of(&view);
        }
        Some(HitAt { owner: nearest_owner(chain), layer: self.root_ref.clone() })
    }

    fn candidates(&self, p: TouchPoint) -> Vec<SlopCandidate<ViewRef>> {
        let mut out = Vec::new();
        for live in &self.live {
            let view: &UIView = &live.view;
            if !self.inside_root(view) || !accepts_hits(view) || !takes_slop(facts_of(view)) {
                continue;
            }
            let bounds: CGRect = unsafe { msg_send![view, bounds] };
            let in_root: CGRect = unsafe { msg_send![view, convertRect: bounds, toView: self.root] };
            let own = rect_of(in_root);
            // Past the reach there is nothing to decide.
            if !live.slop.reach(own).contains(p) {
                continue;
            }
            out.push(SlopCandidate { node: ViewRef(live.view.clone()), own, slop: live.slop });
        }
        out
    }

    fn layer_of(&self, n: &ViewRef) -> Option<ViewRef> {
        self.inside_root(&n.0).then(|| self.root_ref.clone())
    }

    fn is_ancestor(&self, a: &ViewRef, n: &ViewRef) -> bool {
        let mut cur = superview_of(&n.0);
        while let Some(view) = cur {
            if std::ptr::eq(&*view, &*a.0) {
                return true;
            }
            cur = superview_of(&view);
        }
        false
    }

    fn clipped_at(&self, n: &ViewRef, p: TouchPoint) -> bool {
        // From the view's parent up to and including the layer's root.
        let mut cur = superview_of(&n.0);
        while let Some(view) = cur {
            let clips: bool = unsafe { msg_send![&*view, clipsToBounds] };
            let scroll = is_kind(&view, objc2::class!(UIScrollView));
            let anchor = is_kind(&view, crate::imp::touch::IdealystAnchorView::class());
            if view_clips(clips, scroll, anchor) {
                let local: CGPoint = unsafe { msg_send![&*view, convertPoint: cg(p), fromView: self.root] };
                let bounds: CGRect = unsafe { msg_send![&*view, bounds] };
                let inside = rect_of(bounds).contains(TouchPoint::new(local.x as f32, local.y as f32));
                if clipped_by(true, inside) {
                    return true;
                }
            }
            if self.is_root(&view) {
                break;
            }
            cur = superview_of(&view);
        }
        false
    }
}
