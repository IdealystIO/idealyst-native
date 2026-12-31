//! Raw touch event delivery for the iOS backend.
//!
//! [`IdealystTouchView`] is a `UIView` subclass that overrides the
//! four touch entry points (`touchesBegan:`/`Moved:`/`Ended:`/
//! `Cancelled:`) and routes the events to a framework-installed
//! [`TouchHandler`].
//!
//! The framework's View primitive creates instances of this class
//! (via `create_view`) instead of plain `UIView`, so a later
//! [`InputOps::install_touch_handler`](runtime_vocabulary::caps::InputOps::install_touch_handler)
//! drops the handler into the view's ivars without recreating the
//! node. Views with no installed handler dispatch touches straight
//! to `super` — overhead is one method call per touch event.
//!
//! See `docs/native-touch-backends-plan.md` for the design.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use runtime_shared::{TouchEvent, TouchHandler, TouchId, TouchPhase, TouchPoint, TouchResponse};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{declare_class, msg_send, msg_send_id, mutability, ClassType, DeclaredClass};
use objc2_foundation::{CGFloat, CGPoint, CGRect, MainThreadMarker, NSArray, NSObject, NSSet, NSString};
use objc2_ui_kit::{UIEvent, UIScrollView, UITouch, UIView};

pub(crate) struct TouchViewIvars {
    /// Installed by `InputOps::install_touch_handler`. Wrapped in
    /// `RefCell<Option<_>>` so the framework can swap or remove the
    /// handler later (currently install-only).
    handler: RefCell<Option<TouchHandler>>,
    /// Touch ids whose `Began` we consumed. Subsequent
    /// `Moved`/`Ended`/`Cancelled` for these ids invoke the handler
    /// with the corresponding phase. UIKit's natural routing already
    /// delivers them to us (we won at `Began` by not calling super);
    /// the set lets us be explicit about per-touch consumption.
    active_touches: RefCell<HashSet<u64>>,
    /// Touch ids whose `Began` this view's handler answered with
    /// `TouchResponse::observe` without consuming: it hears their later
    /// phases before the owner above it, and takes one over by consuming
    /// a `Moved` or `Ended`. See [`TOUCH_PRESSES`].
    observing: RefCell<HashSet<u64>>,
    /// Explicit `StyleRules::pointer_events`, mapped by `apply_style`.
    /// `None` = unset (default hit-testing). `Some(None)` makes this
    /// view's subtree hit-transparent — the always-mounted AppShell
    /// scrim / overlay click-through pattern — with `Some(Auto)`
    /// descendants opting back in. Enforced by the `hitTest:withEvent:`
    /// override; the verdict is shared with macOS via
    /// `backend_apple_core::pointer_events_policy` (Rule #7). We use a
    /// hit-test override rather than `userInteractionEnabled = NO`
    /// because the UIKit flag disables the WHOLE subtree with no way
    /// for a descendant `Auto` to re-enable.
    pointer_events: Cell<Option<runtime_shared::PointerEvents>>,
    /// `view(keeps_keyboard = true)`: read by the keyboard-dismiss
    /// recognizer (`callbacks::KeyboardDismissTarget`).
    keeps_keyboard: Cell<bool>,
    /// A `pressable`'s action, set by `create_pressable` /
    /// `create_pressable_on_down`: what VoiceOver activation
    /// (`accessibilityActivate`) and the handle's `PressableOps::click` run.
    /// `None` on every other view.
    activate: RefCell<Option<Rc<dyn Fn()>>>,
    /// The accessible name when the author gave none and nothing in the view
    /// has one: a `link`'s route or URL. `None` on every other view.
    fallback_name: RefCell<Option<String>>,
    /// `view(focusable = …)` and its key, text and own-focus handlers
    /// (`imp::focus_view`). Defaults on every view that never sets them.
    focus_keys: crate::imp::focus_view::FocusKeys,
}

declare_class!(
    pub(crate) struct IdealystTouchView;

    unsafe impl ClassType for IdealystTouchView {
        type Super = UIView;
        type Mutability = mutability::MainThreadOnly;
        const NAME: &'static str = "IdealystTouchView";
    }

    impl DeclaredClass for IdealystTouchView {
        type Ivars = TouchViewIvars;
    }

    unsafe impl IdealystTouchView {
        #[method(touchesBegan:withEvent:)]
        fn touches_began(&self, touches: &NSSet<UITouch>, event: Option<&UIEvent>) {
            // A focusable view takes focus on a touch that begins on it or
            // bubbles up to it unconsumed.
            crate::imp::ffi_guard::guard_ffi("IdealystTouchView::touchFocus", || {
                crate::imp::focus_view::touch_focuses(self)
            });
            let any_consumed = self.dispatch_touches(touches, TouchPhase::Began);
            if !any_consumed {
                // Unconsumed → call super so UIKit's responder
                // chain bubbles the touch to the next responder
                // (typically the superview). Subsequent events
                // for the same touches will be routed by UIKit
                // to whichever ancestor consumed `Began`.
                let _: () = unsafe { msg_send![super(self), touchesBegan: touches, withEvent: event] };
            }
        }

        #[method(touchesMoved:withEvent:)]
        fn touches_moved(&self, touches: &NSSet<UITouch>, event: Option<&UIEvent>) {
            let any_consumed = self.dispatch_touches(touches, TouchPhase::Moved);
            if !any_consumed {
                let _: () = unsafe { msg_send![super(self), touchesMoved: touches, withEvent: event] };
            }
        }

        #[method(touchesEnded:withEvent:)]
        fn touches_ended(&self, touches: &NSSet<UITouch>, event: Option<&UIEvent>) {
            let any_consumed = self.dispatch_touches(touches, TouchPhase::Ended);
            if !any_consumed {
                let _: () = unsafe { msg_send![super(self), touchesEnded: touches, withEvent: event] };
            }
        }

        // `pointer-events: none` — this subtree is hit-transparent
        // (return nil so UIKit resolves siblings underneath), EXCEPT
        // descendants that explicitly re-enable with `Auto`. Verdict
        // shared with macOS (Rule #7); see
        // `backend_apple_core::pointer_events_policy`. Without this, an
        // always-mounted full-window scrim styled inert via
        // `PointerEvents::None` (idea-ui-nav's AppShell) captures every
        // touch. The subview walk follows sibling `z_index` paint order
        // (`z_ordered_hit_test`). Single tail expression (no early
        // `return`): `declare_class!` wraps `#[method_id]` bodies.
        #[method_id(hitTest:withEvent:)]
        fn hit_test(&self, point: CGPoint, event: Option<&UIEvent>) -> Option<Retained<UIView>> {
            crate::imp::hit_slop::hit_test(self, point, event, &|p| self.ordinary_hit_test(p, event))
        }

        // VoiceOver double-tap on a pressable: run its action once and
        // answer YES, so UIKit does not ALSO synthesize a tap at the
        // activation point (which a press-down pressable's recognizer would
        // take as a second press). Views without an action keep UIKit's
        // answer. Single tail expression: `declare_class!` wraps the body.
        #[method(accessibilityActivate)]
        fn accessibility_activate(&self) -> bool {
            crate::imp::ffi_guard::guard_ffi("IdealystTouchView::accessibilityActivate", || {
                self.fire_activate()
            }) || unsafe { msg_send![super(self), accessibilityActivate] }
        }

        // An accessibility element hides its subviews, so one the author
        // didn't label takes its name from them (`a11y::content_name`).
        // Computed when UIKit asks, so a changed text renames it.
        #[method_id(accessibilityLabel)]
        fn accessibility_label(&self) -> Option<Retained<NSString>> {
            let own: Option<Retained<NSString>> = unsafe { msg_send_id![super(self), accessibilityLabel] };
            crate::imp::ffi_guard::guard_ffi("IdealystTouchView::accessibilityLabel", || self.name_or(own))
        }

        #[method(touchesCancelled:withEvent:)]
        fn touches_cancelled(&self, touches: &NSSet<UITouch>, event: Option<&UIEvent>) {
            // Always dispatch to the handler (it may need to reset
            // recognizer state) but also always call super so UIKit
            // can clean up its own routing tables. Calling super on
            // a Cancelled doesn't bubble a new gesture — it just
            // releases UIKit's bookkeeping.
            let _ = self.dispatch_touches(touches, TouchPhase::Cancelled);
            let _: () = unsafe { msg_send![super(self), touchesCancelled: touches, withEvent: event] };
        }

        // --- A focusable view (`imp::focus_view`) ---------------------------

        #[method(canBecomeFirstResponder)]
        fn can_become_first_responder(&self) -> bool {
            self.ivars().focus_keys.is_focusable()
        }

        #[method(becomeFirstResponder)]
        fn become_first_responder(&self) -> bool {
            let ok: bool = unsafe { msg_send![super(self), becomeFirstResponder] };
            if ok && self.ivars().focus_keys.is_focusable() {
                crate::imp::focus_view::report_own_focus(self, true);
            }
            ok
        }

        #[method(resignFirstResponder)]
        fn resign_first_responder(&self) -> bool {
            let held: bool = unsafe { msg_send![self, isFirstResponder] };
            let ok: bool = unsafe { msg_send![super(self), resignFirstResponder] };
            if held && ok {
                crate::imp::focus_view::report_own_focus(self, false);
                // Focus left for nowhere with an overlay open: keep a
                // responder for its Escape (`keyboard::claim_key_focus`).
                crate::imp::keyboard::claim_key_focus_soon();
            }
            ok
        }

        // Attach notification for `ViewHandle::focus` before attach.
        #[method(didMoveToWindow)]
        fn did_move_to_window(&self) {
            let _: () = unsafe { msg_send![super(self), didMoveToWindow] };
            crate::imp::pending_focus::view_moved_to_window(self);
        }

        #[method(pressesBegan:withEvent:)]
        fn presses_began(&self, presses: *mut NSObject, event: *mut NSObject) {
            let forward = crate::imp::ffi_guard::guard_ffi("IdealystTouchView::pressesBegan", || unsafe {
                crate::imp::focus_view::presses_began(self, presses)
            });
            if let Some(set) = forward {
                let _: () = unsafe { msg_send![super(self), pressesBegan: &*set, withEvent: event] };
            }
        }

        #[method(pressesEnded:withEvent:)]
        fn presses_ended(&self, presses: *mut NSObject, event: *mut NSObject) {
            let forward = crate::imp::ffi_guard::guard_ffi("IdealystTouchView::pressesEnded", || unsafe {
                crate::imp::focus_view::presses_ended(self, presses)
            });
            if let Some(set) = forward {
                let _: () = unsafe { msg_send![super(self), pressesEnded: &*set, withEvent: event] };
            }
        }

        #[method(pressesCancelled:withEvent:)]
        fn presses_cancelled(&self, presses: *mut NSObject, event: *mut NSObject) {
            let forward = crate::imp::ffi_guard::guard_ffi("IdealystTouchView::pressesCancelled", || unsafe {
                crate::imp::focus_view::presses_ended(self, presses)
            });
            if let Some(set) = forward {
                let _: () = unsafe { msg_send![super(self), pressesCancelled: &*set, withEvent: event] };
            }
        }

        // `UIKeyInput`, answered only while the view takes text: UIKit
        // asks the instance whether it conforms before it raises a keyboard
        // for its first responder.
        #[method(conformsToProtocol:)]
        fn conforms_to_protocol(&self, protocol: *mut AnyObject) -> bool {
            (crate::imp::focus_view::is_key_input_protocol(protocol) && self.ivars().focus_keys.takes_text())
                || unsafe { msg_send![super(self), conformsToProtocol: protocol] }
        }

        #[method(insertText:)]
        fn insert_text(&self, text: *mut NSString) {
            crate::imp::ffi_guard::guard_ffi("IdealystTouchView::insertText", || {
                let text = if text.is_null() { String::new() } else { unsafe { (*text).to_string() } };
                crate::imp::focus_view::insert_text(self, text)
            });
        }

        #[method(deleteBackward)]
        fn delete_backward(&self) {
            crate::imp::ffi_guard::guard_ffi("IdealystTouchView::deleteBackward", || {
                crate::imp::focus_view::delete_backward(self)
            });
        }

        // The view keeps no text, so the delete key is always live.
        #[method(hasText)]
        fn has_text(&self) -> bool {
            self.ivars().focus_keys.takes_text()
        }

        // `UITextInputTraits` for a text-taking view: it keeps no text, so
        // there is nothing to autocorrect, capitalize or smarten.
        #[method(autocorrectionType)]
        fn autocorrection_type(&self) -> isize {
            1 // UITextAutocorrectionTypeNo
        }

        #[method(autocapitalizationType)]
        fn autocapitalization_type(&self) -> isize {
            0 // UITextAutocapitalizationTypeNone
        }

        #[method(spellCheckingType)]
        fn spell_checking_type(&self) -> isize {
            1 // UITextSpellCheckingTypeNo
        }

        #[method(smartQuotesType)]
        fn smart_quotes_type(&self) -> isize {
            1 // UITextSmartQuotesTypeNo
        }

        #[method(smartDashesType)]
        fn smart_dashes_type(&self) -> isize {
            1 // UITextSmartDashesTypeNo
        }

        #[method(smartInsertDeleteType)]
        fn smart_insert_delete_type(&self) -> isize {
            1 // UITextSmartInsertDeleteTypeNo
        }

        #[method(canPerformAction:withSender:)]
        fn can_perform_action(&self, action: objc2::runtime::Sel, sender: *mut NSObject) -> bool {
            if action == objc2::sel!(paste:) && self.ivars().focus_keys.takes_text() {
                crate::imp::focus_view::offers_paste(self)
            } else {
                unsafe { msg_send![super(self), canPerformAction: action, withSender: sender] }
            }
        }

        #[method(paste:)]
        fn paste(&self, _sender: *mut NSObject) {
            crate::imp::ffi_guard::guard_ffi("IdealystTouchView::paste", || crate::imp::focus_view::paste(self));
        }
    }
);

impl IdealystTouchView {
    /// The hit test without slop. A child standing out of this view's box
    /// (a tab hung off a card's edge, an absolute box placed by its
    /// containing block) takes touches where it paints, as on web.
    fn ordinary_hit_test(&self, point: CGPoint, event: Option<&UIEvent>) -> Option<Retained<UIView>> {
        let result: Option<Retained<UIView>> = match z_ordered_hit_test(self, point, event) {
            Some(resolved) => resolved,
            None => unsafe { msg_send_id![super(self), hitTest: point, withEvent: event] },
        };
        let result = result.or_else(|| overflow_hit_test(self, point, event));
        if matches!(self.ivars().pointer_events.get(), Some(runtime_shared::PointerEvents::None)) {
            result.and_then(|result| resolve_in_none_root(self, result))
        } else {
            result
        }
    }

    /// Whether this view acts on a press: an `on_touch` handler, an
    /// activate action (pressable) or focusability.
    pub(crate) fn takes_press(&self) -> bool {
        self.has_handler() || self.ivars().activate.borrow().is_some() || self.ivars().focus_keys.is_focusable()
    }

    pub(crate) fn set_keeps_keyboard(&self) {
        self.ivars().keeps_keyboard.set(true);
    }

    pub(crate) fn keeps_keyboard(&self) -> bool {
        self.ivars().keeps_keyboard.get()
    }

    /// `view` as an `IdealystTouchView`, when it is one.
    pub(crate) fn of_view(view: &UIView) -> Option<&IdealystTouchView> {
        let is_touch: bool = unsafe { msg_send![view, isKindOfClass: IdealystTouchView::class()] };
        // SAFETY: dynamic class confirmed `IdealystTouchView`.
        is_touch.then(|| unsafe { &*(view as *const UIView as *const IdealystTouchView) })
    }

    /// A `view` node's `IdealystTouchView`, the one a focusable view's
    /// state lives on.
    pub(crate) fn of_node(node: &crate::imp::IosNode) -> Option<&IdealystTouchView> {
        let crate::imp::IosNode::View(view) = node else { return None };
        let is_touch: bool = unsafe { msg_send![&**view, isKindOfClass: IdealystTouchView::class()] };
        // SAFETY: dynamic class confirmed `IdealystTouchView`.
        is_touch.then(|| unsafe { &*(Retained::as_ptr(view) as *const IdealystTouchView) })
    }
}

impl crate::imp::focus_view::FocusHost for IdealystTouchView {
    fn focus_keys(&self) -> &crate::imp::focus_view::FocusKeys {
        &self.ivars().focus_keys
    }

    fn as_view(&self) -> &UIView {
        self
    }
}

/// `layer.zPosition` of each view — where the static `z_index`
/// (`StyleRules::stacking_z`) and animated `AnimProp::ZIndex` both land.
fn layer_zs(views: &[Retained<UIView>]) -> Vec<f64> {
    views
        .iter()
        .map(|v| {
            let layer: *mut AnyObject = unsafe { msg_send![&**v, layer] };
            if layer.is_null() {
                0.0
            } else {
                let z: CGFloat = unsafe { msg_send![layer, zPosition] };
                z as f64
            }
        })
        .collect()
}

fn is_anchor(view: &UIView) -> bool {
    // `::class()`, not `class!`: it registers the class on first use, and a
    // tree with no anchor yet would otherwise abort here.
    unsafe { msg_send![view, isKindOfClass: IdealystAnchorView::class()] }
}

/// The views that compete for a hit directly under `view`, in tree order:
/// its subviews, with every reactive anchor (`IdealystAnchorView`, the
/// `display: contents` node) replaced by ITS candidates. On web an
/// anchor's children are flex items of the anchor's parent and stack
/// against the anchor's siblings by `z-index`; the anchor's
/// `CATransformLayer` paints them that way, and this list hit-tests them
/// that way. An anchor UIKit's default would skip (hidden, interaction
/// off, alpha below the threshold) contributes nothing.
fn hit_candidates(view: &UIView) -> Vec<Retained<UIView>> {
    fn collect(view: &UIView, out: &mut Vec<Retained<UIView>>) {
        let subviews = view.subviews();
        for sub in subviews.iter() {
            let sub: &UIView = sub;
            if is_anchor(sub) {
                let hidden: bool = unsafe { msg_send![sub, isHidden] };
                let interactive: bool = unsafe { msg_send![sub, isUserInteractionEnabled] };
                let alpha: CGFloat = unsafe { msg_send![sub, alpha] };
                if backend_apple_core::z_order::uikit_accepts_hits(hidden, interactive, alpha as f64)
                {
                    collect(sub, out);
                }
            } else if let Some(sub) =
                unsafe { Retained::retain(sub as *const UIView as *mut UIView) }
            {
                out.push(sub);
            }
        }
    }
    let mut out = Vec::new();
    collect(view, &mut out);
    out
}

/// Hit-test `view`'s candidates ([`hit_candidates`]) topmost-PAINTED
/// first, returning the first hit — `nil` when none claims the point. The
/// tail of UIKit's default `hitTest:withEvent:` with its index walk
/// replaced by `backend_apple_core::z_order` (reverse paint order:
/// `zPosition`, ties in tree order — identical to UIKit's walk when every
/// z is 0 and no anchor sits in between).
pub(crate) fn walk_subviews_topmost_first(
    view: &UIView,
    point: CGPoint,
    event: Option<&UIEvent>,
) -> Option<Retained<UIView>> {
    let subs = hit_candidates(view);
    let zs = layer_zs(&subs);
    backend_apple_core::z_order::first_hit(&zs, |i| {
        let sub: &UIView = &subs[i];
        let p: CGPoint = unsafe { msg_send![view, convertPoint: point, toView: sub] };
        unsafe { msg_send_id![sub, hitTest: p, withEvent: event] }
    })
}

/// UIKit's default `hitTest:withEvent:` for `view`, but walking its
/// candidates ([`hit_candidates`]) in sibling `z_index` paint order.
/// UIKit's own walk goes by `subviews` index and ignores `zPosition`, so
/// a sibling raised with `z_index` would paint on top yet lose the touch
/// to the later sibling it covers (`StyleRules::z_index`: "hit-testing
/// follows paint").
///
/// `None` when no candidate has a nonzero `zPosition`: UIKit's walk (an
/// anchor walking its own children) is then already paint order, and the
/// caller keeps calling `super`. Otherwise `Some(hit)`, reproducing the
/// default's checks on `view` itself (hidden / user interaction / alpha
/// via `backend_apple_core::z_order::uikit_accepts_hits`, then the
/// class's own `pointInside:withEvent:`) and answering with `view` when
/// no candidate claims the point.
pub(crate) fn z_ordered_hit_test(
    view: &UIView,
    point: CGPoint,
    event: Option<&UIEvent>,
) -> Option<Option<Retained<UIView>>> {
    let subs = hit_candidates(view);
    let zs = layer_zs(&subs);
    if !backend_apple_core::z_order::needs_z_walk(&zs) {
        return None;
    }
    let hidden: bool = unsafe { msg_send![view, isHidden] };
    let interactive: bool = unsafe { msg_send![view, isUserInteractionEnabled] };
    let alpha: CGFloat = unsafe { msg_send![view, alpha] };
    if !backend_apple_core::z_order::uikit_accepts_hits(hidden, interactive, alpha as f64) {
        return Some(None);
    }
    let inside: bool = unsafe { msg_send![view, pointInside: point, withEvent: event] };
    if !inside {
        return Some(None);
    }
    let hit = backend_apple_core::z_order::first_hit(&zs, |i| {
        let sub: &UIView = &subs[i];
        let p: CGPoint = unsafe { msg_send![view, convertPoint: point, toView: sub] };
        unsafe { msg_send_id![sub, hitTest: p, withEvent: event] }
    });
    Some(hit.or_else(|| unsafe { Retained::retain(view as *const UIView as *mut UIView) }))
}

/// The hit for `point` (in `view`'s own space) among `view`'s children that
/// stand out of its bounds, when the walk above found none.
///
/// UIKit hit-tests a subview only where its superview contains the point, so
/// a child laid out past its parent's edge drew but took no touches. CSS
/// hit-tests an overflowing descendant wherever it paints unless an ancestor
/// clips it; this follows that. Never answers with `view` itself (the point
/// is outside it). `None` when `view` takes no touches, clips
/// (`clipsToBounds`, `overflow: hidden`), contains the point, or keeps every
/// candidate inside its bounds, which is the common case and costs one frame
/// check per child (a `UIView`'s `frame` is the box its transform paints).
///
/// A descendant reached only through a child that is itself inside the
/// bounds (overflow two levels down, out of both) is not found: that needs
/// subtree extents. Children standing out directly, at any depth of the
/// walk, are.
pub(crate) fn overflow_hit_test(
    view: &UIView,
    point: CGPoint,
    event: Option<&UIEvent>,
) -> Option<Retained<UIView>> {
    let hidden: bool = unsafe { msg_send![view, isHidden] };
    let interactive: bool = unsafe { msg_send![view, isUserInteractionEnabled] };
    let alpha: CGFloat = unsafe { msg_send![view, alpha] };
    if !backend_apple_core::z_order::uikit_accepts_hits(hidden, interactive, alpha as f64) {
        return None;
    }
    let clips: bool = unsafe { msg_send![view, clipsToBounds] };
    if clips {
        return None;
    }
    // Inside and nothing hit: a descendant's `pointer_events` said no.
    let inside: bool = unsafe { msg_send![view, pointInside: point, withEvent: event] };
    if inside {
        return None;
    }
    let bounds: CGRect = unsafe { msg_send![view, bounds] };
    let overflows = hit_candidates(view).iter().any(|sub| {
        let f: CGRect = unsafe { msg_send![&**sub, frame] };
        !rect_within(f, bounds)
    });
    if !overflows {
        return None;
    }
    walk_subviews_topmost_first(view, point, event)
}

/// Whether `inner` lies within `outer` (both in the same space).
fn rect_within(inner: CGRect, outer: CGRect) -> bool {
    inner.origin.x >= outer.origin.x
        && inner.origin.y >= outer.origin.y
        && inner.origin.x + inner.size.width <= outer.origin.x + outer.size.width
        && inner.origin.y + inner.size.height <= outer.origin.y + outer.size.height
}

declare_class!(
    /// A reactive anchor (`Host::create_anchor`) — this backend's
    /// `display: contents`. Layout: a `LayoutTree::new_contents_node`, its
    /// frame the real ancestor's box at the origin. Paint: its layer is a
    /// `CATransformLayer`, which does not flatten its sublayers, so its
    /// children are depth-sorted by `zPosition` together with the
    /// anchor's own siblings, ties in tree order — exactly how web stacks
    /// a `display: contents` node's children among its parent's (a plain
    /// layer would sort them only among themselves, so a `z_index` on an
    /// anchor's child could never rise above the anchor's later sibling).
    /// The anchor itself never takes a style, so the transform layer's
    /// inert background/border properties are never set. Hit-testing:
    /// never answers with itself and ignores its own bounds (under a
    /// scroll view its children extend past them); the framework parents
    /// fold its children into their own z-ordered walk (`hit_candidates`).
    pub(crate) struct IdealystAnchorView;

    unsafe impl ClassType for IdealystAnchorView {
        type Super = UIView;
        type Mutability = mutability::MainThreadOnly;
        const NAME: &'static str = "IdealystAnchorView";
    }

    impl DeclaredClass for IdealystAnchorView {
        type Ivars = ();
    }

    unsafe impl IdealystAnchorView {
        #[method(layerClass)]
        fn layer_class() -> &'static objc2::runtime::AnyClass {
            objc2::class!(CATransformLayer)
        }

        #[method_id(hitTest:withEvent:)]
        fn hit_test(&self, point: CGPoint, event: Option<&UIEvent>) -> Option<Retained<UIView>> {
            crate::imp::hit_slop::hit_test(self, point, event, &|p| walk_subviews_topmost_first(self, p, event))
        }
    }
);

impl IdealystAnchorView {
    pub(crate) fn new(mtm: MainThreadMarker) -> Retained<UIView> {
        let this = mtm.alloc::<Self>();
        let this = this.set_ivars(());
        let this: Retained<Self> = unsafe { msg_send_id![super(this), init] };
        Retained::into_super(this)
    }
}

declare_class!(
    /// The framework's `scroll_view` (and the virtual grid's scroller):
    /// a plain `UIScrollView` whose `hitTest:withEvent:` follows sibling
    /// `z_index` paint order. Scroll content is parented directly under
    /// the scroll view, so a sticky header (raised by `STICKY_Z`) or an
    /// author-raised row is a sibling of the rows it covers; without this
    /// override UIKit's index walk would hand a touch on the overlap to
    /// the row scrolling underneath.
    pub(crate) struct IdealystScrollView;

    unsafe impl ClassType for IdealystScrollView {
        type Super = UIScrollView;
        type Mutability = mutability::MainThreadOnly;
        const NAME: &'static str = "IdealystScrollView";
    }

    impl DeclaredClass for IdealystScrollView {
        type Ivars = ();
    }

    unsafe impl IdealystScrollView {
        #[method_id(hitTest:withEvent:)]
        fn hit_test(&self, point: CGPoint, event: Option<&UIEvent>) -> Option<Retained<UIView>> {
            crate::imp::hit_slop::hit_test(self, point, event, &|p| match z_ordered_hit_test(self, p, event) {
                Some(resolved) => resolved,
                None => unsafe { msg_send_id![super(self), hitTest: p, withEvent: event] },
            })
        }
    }
);

impl IdealystScrollView {
    pub(crate) fn new(mtm: MainThreadMarker) -> Retained<UIScrollView> {
        let this = mtm.alloc::<Self>();
        let this = this.set_ivars(());
        let this: Retained<Self> = unsafe { msg_send_id![super(this), init] };
        Retained::into_super(this)
    }
}

/// The `pointer-events: none` verdict for a hit UIKit's default
/// `hitTest:` resolved inside `root`'s subtree, `root` being a view whose
/// own style says `none`. Returns the hit if a descendant on the path
/// re-enables with explicit `Auto`, else `nil` so UIKit carries on with
/// the views underneath.
///
/// Shared by every view class that can carry a `none`:
/// [`IdealystTouchView`] and the portal container
/// (`OverlayPassthroughView`, the node `create_portal` returns and so the
/// node an overlay's `click_through` style lands on). Walks hit → … →
/// (excluding) `root`, collecting each framework host's explicit
/// `pointer_events` for the nearest-explicit-wins rule in
/// `backend_apple_core::pointer_events_policy` (shared with macOS,
/// Rule #7).
pub(crate) fn resolve_in_none_root(
    root: &UIView,
    result: Retained<UIView>,
) -> Option<Retained<UIView>> {
    if std::ptr::eq(&*result as *const UIView, root as *const UIView) {
        return None;
    }
    let mut chain: Vec<Option<runtime_shared::PointerEvents>> = Vec::new();
    let mut cur: Option<Retained<UIView>> = Some(result.clone());
    while let Some(v) = cur {
        if std::ptr::eq(&*v as *const UIView, root as *const UIView) {
            break;
        }
        let is_host: bool =
            unsafe { msg_send![&*v, isKindOfClass: objc2::class!(IdealystTouchView)] };
        chain.push(if is_host {
            let tv = unsafe { &*(&*v as *const UIView as *const IdealystTouchView) };
            tv.ivars().pointer_events.get()
        } else {
            None
        });
        cur = unsafe { msg_send_id![&*v, superview] };
    }
    if backend_apple_core::pointer_events_policy::none_hit_stands(false, &chain) {
        Some(result)
    } else {
        None
    }
}

impl IdealystTouchView {
    pub(crate) fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = mtm.alloc::<Self>();
        let this = this.set_ivars(TouchViewIvars {
            handler: RefCell::new(None),
            active_touches: RefCell::new(HashSet::new()),
            observing: RefCell::new(HashSet::new()),
            pointer_events: Cell::new(None),
            keeps_keyboard: Cell::new(false),
            activate: RefCell::new(None),
            fallback_name: RefCell::new(None),
            focus_keys: Default::default(),
        });
        let this: Retained<Self> = unsafe { msg_send_id![super(this), init] };
        // multipleTouchEnabled = YES so every finger reaches us, not
        // just the primary. Single-finger callers don't care; we
        // filter for the cases that do.
        let _: () = unsafe { msg_send![&*this, setMultipleTouchEnabled: true] };
        // userInteractionEnabled defaults to YES on `UIView` but we
        // set explicitly in case a future subclass changes the
        // default.
        let _: () = unsafe { msg_send![&*this, setUserInteractionEnabled: true] };
        this
    }

    /// Replace any previously-installed handler. Called by the
    /// `InputOps::install_touch_handler` impl on `IosBackend`.
    pub(crate) fn set_handler(&self, handler: TouchHandler) {
        *self.ivars().handler.borrow_mut() = Some(handler);
    }

    /// The name to use when neither the author nor the content gives one.
    pub(crate) fn set_fallback_name(&self, name: String) {
        *self.ivars().fallback_name.borrow_mut() = Some(name);
    }

    /// The label `own` the author set, or the name this view answers with
    /// instead while it is an accessibility element.
    fn name_or(&self, own: Option<Retained<NSString>>) -> Option<Retained<NSString>> {
        let is_element: bool = unsafe { msg_send![self, isAccessibilityElement] };
        if !is_element || own.as_ref().is_some_and(|label| label.length() > 0) {
            return own;
        }
        crate::imp::a11y::content_name(self)
            .or_else(|| self.ivars().fallback_name.borrow().clone())
            .map(|name| NSString::from_str(&name))
    }

    /// Store a pressable's action for [`fire_activate`](Self::fire_activate).
    pub(crate) fn set_activate(&self, activate: Rc<dyn Fn()>) {
        *self.ivars().activate.borrow_mut() = Some(activate);
    }

    /// Run the pressable action once (VoiceOver activation, handle
    /// `click`). `false` when this view carries none. The `Rc` is cloned
    /// out first so an action that re-enters this view can't double-borrow.
    pub(crate) fn fire_activate(&self) -> bool {
        let cb = self.ivars().activate.borrow().clone();
        match cb {
            Some(cb) => {
                cb();
                true
            }
            None => false,
        }
    }

    /// Map `StyleRules::pointer_events` onto this host. Called by
    /// `apply_style` on every restyle, so a dropped value goes back to none.
    /// Consulted by the `hitTest:withEvent:` override above.
    pub(crate) fn set_pointer_events(&self, v: Option<runtime_shared::PointerEvents>) {
        self.ivars().pointer_events.set(v);
    }

    /// Whether an `on_touch` handler is currently installed. Every framework
    /// `View` is minted as an `IdealystTouchView`, so the class alone can't
    /// distinguish interactive controls from plain layout containers — only a
    /// set handler does. The private-layer passthrough hit-test
    /// (`callbacks::private_layer_blocks_touch`) uses this to treat
    /// handler-bearing views as touch-blocking while letting taps fall through
    /// handler-less transparent containers.
    pub(crate) fn has_handler(&self) -> bool {
        self.ivars().handler.borrow().is_some()
    }

    /// Dispatch each `UITouch` in the set to the installed handler,
    /// honoring the bubble decision per-touch. Returns whether ANY
    /// touch in the set was consumed — the touch override uses this
    /// to decide whether to call `super`.
    ///
    /// UIKit doesn't support per-touch bubbling within a single
    /// method call: the choice to call super applies to the whole
    /// set. v1 semantics: if any touch in the set is consumed, the
    /// whole set is consumed (no super). This matches typical
    /// responder implementations and rarely produces user-visible
    /// effects since concurrent touches landing on one view in the
    /// same frame is uncommon.
    fn dispatch_touches(&self, touches: &NSSet<UITouch>, phase: TouchPhase) -> bool {
        // ObjC-dispatched via touchesBegan/Moved/Ended/Cancelled, whose
        // `declare_class!` IMPs are plain `extern "C"`. Guard the body so
        // a panic in author `on_touch` code aborts loudly instead of
        // unwinding across the boundary into UIKit (UB).
        crate::imp::ffi_guard::guard_ffi("IdealystTouchView::dispatch_touches", || {
            self.dispatch_touches_inner(touches, phase)
        })
    }

    fn dispatch_touches_inner(&self, touches: &NSSet<UITouch>, phase: TouchPhase) -> bool {
        // Snapshot the handler ref so we don't hold the borrow
        // across the closure invocation (the closure may call back
        // into the framework which could re-enter ivars).
        let handler = match self.ivars().handler.borrow().as_ref() {
            Some(h) => h.clone(),
            None => return false,
        };

        // NSSet→NSArray for stable indexed iteration. allObjects
        // is the standard objc bridge; cheap on small sets.
        let all: Retained<NSArray<UITouch>> = unsafe { msg_send_id![touches, allObjects] };

        let mut any_consumed = false;
        let count = all.len();
        for i in 0..count {
            // SAFETY: `i < count`; the array is freshly produced by
            // `allObjects` and not mutated mid-loop.
            let touch = unsafe { all.objectAtIndex(i) };
            let touch_id_u64 = touch_id_for(&touch);

            // Move/End/Cancel are only delivered to handlers that
            // consumed the corresponding Began. Without this gate, a
            // touch we never accepted would still reach us during
            // its lifecycle through UIKit's natural routing once an
            // ancestor consumed Began but we happened to receive
            // forwarded events.
            if matches!(phase, TouchPhase::Moved | TouchPhase::Ended | TouchPhase::Cancelled) {
                if !self.ivars().active_touches.borrow().contains(&touch_id_u64)
                    && !self.ivars().observing.borrow().contains(&touch_id_u64)
                {
                    continue;
                }
            }
            let was_observing = self.ivars().observing.borrow().contains(&touch_id_u64);

            let event = self.make_touch_event(&touch, phase);
            // On Began, publish a node-bound claim closure so a recognizer that
            // commits OFF the touch stream (a long-press drag, whose timer fires
            // while the finger is held still) can still cancel ancestor
            // `UIScrollView`s at the moment it commits — before the scroll pan
            // sees the first move and steals the gesture. Without this the drag
            // only claims on the next `Moved`, by which point the pan has already
            // recognized and cancelled our touch. Cleared right after dispatch so
            // it's scoped to this synchronous handler call (mirrors
            // `set_pointer_modifiers`). Idempotent with the synchronous claim.
            if matches!(phase, TouchPhase::Began) {
                let view = self.retain();
                runtime_shared::set_active_touch_claim(Some(Rc::new(move || {
                    claim_touch_internal(&view);
                })));
            }
            let response = (handler)(&event);
            if matches!(phase, TouchPhase::Began) {
                runtime_shared::set_active_touch_claim(None);
            }

            // An observer that consumes a `Moved` or `Ended` takes the
            // touch over (a `Cancelled` can never take over).
            let took_over =
                was_observing && response.consumed && matches!(phase, TouchPhase::Moved | TouchPhase::Ended);
            if took_over {
                self.take_over_touch(&touch, phase);
            }
            if response.consumed {
                any_consumed = true;
                if matches!(phase, TouchPhase::Began) {
                    self.ivars().active_touches.borrow_mut().insert(touch_id_u64);
                    self.join_touch(&touch, true);
                }
            } else if matches!(phase, TouchPhase::Began) && response.observes() {
                // Watch without owning: `touchesBegan:` still climbs to an
                // ancestor that may own the touch.
                self.ivars().observing.borrow_mut().insert(touch_id_u64);
                self.join_touch(&touch, false);
            }

            // Terminal phases drop the active flag regardless of
            // consume — we won't see this touch again.
            if matches!(phase, TouchPhase::Ended | TouchPhase::Cancelled) {
                self.ivars().active_touches.borrow_mut().remove(&touch_id_u64);
                self.ivars().observing.borrow_mut().remove(&touch_id_u64);
                if !took_over {
                    self.leave_touch(touch_id_u64);
                }
            }

            if response.claim {
                claim_touch_internal(self);
            }
        }
        any_consumed
    }

    /// Record this view in `touch`'s press as its owner or an observer.
    fn join_touch(&self, touch: &Retained<UITouch>, owner: bool) {
        let me = self.retain();
        TOUCH_PRESSES.with(|p| {
            let mut p = p.borrow_mut();
            let rec = p.entry(touch_id_for(touch)).or_insert_with(|| TouchPress {
                _touch: touch.clone(),
                owner: None,
                observers: Vec::new(),
            });
            if owner {
                rec.owner = Some(me);
            } else {
                rec.observers.push(me);
            }
        });
    }

    /// Drop this view from touch `id`'s press once its part has ended; the
    /// owner ending, or the last observer with no owner, ends the record.
    fn leave_touch(&self, id: u64) {
        TOUCH_PRESSES.with(|p| {
            let mut p = p.borrow_mut();
            let Some(rec) = p.get_mut(&id) else { return };
            if rec.owner.as_deref().is_some_and(|o| std::ptr::eq(o, self)) {
                p.remove(&id);
            } else {
                rec.observers.retain(|v| !std::ptr::eq(&**v, self));
                if rec.owner.is_none() && rec.observers.is_empty() {
                    p.remove(&id);
                }
            }
        });
    }

    /// An observer consumed `phase` for `touch`: it becomes the touch's
    /// owner, and the old owner and the other observers hear `Cancelled`
    /// in place of this event. The deeper observers already passed the
    /// event up through `super`, so only this record can reach them.
    fn take_over_touch(&self, touch: &Retained<UITouch>, phase: TouchPhase) {
        let id = touch_id_for(touch);
        let rec = TOUCH_PRESSES.with(|p| p.borrow_mut().remove(&id));
        self.ivars().observing.borrow_mut().remove(&id);
        if let Some(rec) = &rec {
            for v in rec.owner.iter().chain(rec.observers.iter()) {
                if !std::ptr::eq(&**v, self) {
                    v.cancel_touch(touch);
                }
            }
        }
        if phase == TouchPhase::Moved {
            self.ivars().active_touches.borrow_mut().insert(id);
            TOUCH_PRESSES.with(|p| {
                p.borrow_mut().insert(
                    id,
                    TouchPress { _touch: touch.clone(), owner: Some(self.retain()), observers: Vec::new() },
                )
            });
        }
    }

    /// Deliver `Cancelled` for `touch` to this view's handler and forget the
    /// touch: another view took it over.
    fn cancel_touch(&self, touch: &UITouch) {
        let id = touch_id_for(touch);
        self.ivars().active_touches.borrow_mut().remove(&id);
        self.ivars().observing.borrow_mut().remove(&id);
        let handler = self.ivars().handler.borrow().clone();
        if let Some(handler) = handler {
            let _: TouchResponse = (handler)(&self.make_touch_event(touch, TouchPhase::Cancelled));
        }
    }

    fn make_touch_event(&self, touch: &UITouch, phase: TouchPhase) -> TouchEvent {
        // `locationInView: self` → view-local coords.
        // `locationInView: nil` → window-relative coords (UIKit
        // convention: nil means the window).
        let local: CGPoint = unsafe { msg_send![touch, locationInView: self] };
        let window: CGPoint = unsafe {
            msg_send![touch, locationInView: std::ptr::null::<UIView>()]
        };
        // `UITouch.timestamp` is NSTimeInterval (seconds, double).
        let timestamp: f64 = unsafe { msg_send![touch, timestamp] };
        // Force normalization. `maximumPossibleForce` is 0 on
        // devices that don't report pressure; we surface `None` in
        // that case so handlers can branch on Option<f32>.
        let force_raw: CGFloat = unsafe { msg_send![touch, force] };
        let max_force: CGFloat = unsafe { msg_send![touch, maximumPossibleForce] };
        let force = if max_force > 0.0 {
            Some((force_raw / max_force) as f32)
        } else {
            None
        };
        TouchEvent {
            id: TouchId(touch_id_for(touch)),
            phase,
            position: TouchPoint::new(local.x as f32, local.y as f32),
            window_position: TouchPoint::new(window.x as f32, window.y as f32),
            timestamp_ns: (timestamp * 1_000_000_000.0) as u64,
            force,
        }
    }
}

/// Who takes part in one touch: the view that owns it (consumed its
/// `Began`) and the observers below it (`TouchResponse::observe`, see
/// `runtime_shared::touch`), keyed by [`touch_id_for`].
///
/// UIKit already routes a touch deepest-first: its later phases go to the
/// hit view and climb the responder chain through `super`, so an observer
/// (always below the owner) hears each phase before the owner and passes it
/// on by not consuming it. This record is what the climb cannot give: when
/// an observer consumes a `Moved` or `Ended` it takes the touch over, and
/// the owner and the other observers must hear `Cancelled` instead.
///
/// The record holds its `UITouch` so the touch's address (its id) cannot be
/// reused by a new touch while the record lives.
struct TouchPress {
    _touch: Retained<UITouch>,
    owner: Option<Retained<IdealystTouchView>>,
    observers: Vec<Retained<IdealystTouchView>>,
}

thread_local! {
    static TOUCH_PRESSES: RefCell<HashMap<u64, TouchPress>> = RefCell::new(HashMap::new());
}

/// Stable id for a `UITouch` through one gesture lifecycle. Apple
/// guarantees the same `UITouch` instance is reused for the same
/// finger from Began through Ended/Cancelled; the object's
/// pointer-as-integer is therefore a valid `TouchId`.
fn touch_id_for(touch: &UITouch) -> u64 {
    touch as *const UITouch as usize as u64
}

/// Implementation of `InputOps::claim_touch` for iOS.
///
/// Walks up the responder chain from `view` looking for any
/// `UIScrollView` (or subclass — `UICollectionView`, `UITableView`,
/// etc.) and toggles its pan recognizer's enabled state. This is
/// the canonical "cancel in-flight pan" pattern on iOS: flipping
/// `enabled` to NO and back forces UIKit to transition the
/// recognizer to Cancelled and re-arm for the next gesture, which
/// stops any scroll currently in progress.
///
/// Walks the whole chain (not just the nearest scroll view) so
/// nested scroll containers all get the cancel.
pub(crate) fn claim_touch_internal(view: &UIView) {
    let scroll_class = objc2::class!(UIScrollView);
    let mut current: Option<Retained<UIView>> = unsafe { msg_send_id![view, superview] };
    while let Some(ancestor) = current {
        let is_scroll: bool = unsafe { msg_send![&ancestor, isKindOfClass: scroll_class] };
        if is_scroll {
            let pan: Option<Retained<AnyObject>> = unsafe {
                msg_send_id![&ancestor, panGestureRecognizer]
            };
            if let Some(pan) = pan {
                let _: () = unsafe { msg_send![&pan, setEnabled: false] };
                let _: () = unsafe { msg_send![&pan, setEnabled: true] };
            }
        }
        current = unsafe { msg_send_id![&ancestor, superview] };
    }
}
