//! iOS-specific `*Ops` impls — currently scoped to providing
//! viewport-relative rects so views can serve as overlay anchors
//! (`Popover`, `Select`, etc.).
//!
//! Each Ops impl is a zero-sized type with a `'static` instance. The
//! backend's `make_*_handle` methods reference the appropriate static
//! when constructing the handle.

use objc2::msg_send;
use objc2::rc::Retained;
use objc2_foundation::{CGPoint, CGRect, NSObject, NSString};
use objc2_ui_kit::{UITextField, UITextView, UIView};
use std::any::Any;

use runtime_shared::primitives::portal::ViewportRect;
use runtime_shared::primitives::text_area::TextAreaOps;
use runtime_shared::primitives::text_input::TextInputOps;
use runtime_shared::{ButtonOps, LayoutSubscription, PressableOps, ViewOps};

use crate::imp::IosNode;

/// Fire every `on_layout` callback registered for `view_key` with the
/// view's resolved inline-size (`w`) and block-size (`h`) — called from
/// `apply_frames` when a view's frame changes (the UIKit analog of the
/// web `ResizeObserver`). The registry is the shared
/// `backend_apple_core::layout_subs` one, which also schedules the
/// flush after the callbacks run.
pub(crate) fn fire_layout_for_view(view_key: usize, w: f32, h: f32) {
    backend_apple_core::layout_subs::fire(view_key, w, h);
}

/// Read the viewport-relative rect of an iOS node. Walks
/// `convertRect:toView:nil` to get window-coordinate bounds. Returns
/// the zero rect if the view isn't mounted in a window yet.
pub(crate) fn rect_of_node(node: &dyn Any) -> ViewportRect {
    let Some(ios_node) = node.downcast_ref::<IosNode>() else {
        return ViewportRect::default();
    };
    let view = ios_node.as_view();
    let bounds: CGRect = unsafe { msg_send![view, bounds] };

    // Convert bounds to window coordinates. `toView: nil` works on
    // iOS to get window-relative coords, but on some objc2 versions
    // passing nil for an id parameter is awkward — use the actual
    // window if available, otherwise return default.
    let window: Option<Retained<UIView>> = unsafe {
        let w: *mut UIView = msg_send![view, window];
        if w.is_null() {
            None
        } else {
            Retained::retain(w)
        }
    };
    let Some(window) = window else {
        return ViewportRect::default();
    };

    let frame_in_window: CGRect = unsafe {
        msg_send![view, convertRect: bounds, toView: &*window]
    };

    ViewportRect {
        x: frame_in_window.origin.x as f32,
        y: frame_in_window.origin.y as f32,
        width: frame_in_window.size.width as f32,
        height: frame_in_window.size.height as f32,
    }
}

// (CGRect comes from objc2_foundation and already implements `Encode`,
// so it can flow through msg_send! without a custom impl.)

// =============================================================================
// Ops impls — ZSTs, referenced via `&'static` from each handle.
// =============================================================================

pub(crate) struct IosButtonOps;
impl ButtonOps for IosButtonOps {
    fn click(&self, _node: &dyn Any) {
        // Programmatic click via handle not wired yet. Robot drives
        // clicks via the stored on_click action; user code rarely
        // calls handle.click() directly.
    }
    fn rect(&self, node: &dyn Any) -> ViewportRect {
        rect_of_node(node)
    }
}
pub(crate) static IOS_BUTTON_OPS: IosButtonOps = IosButtonOps;

pub(crate) struct IosPressableOps;
impl PressableOps for IosPressableOps {
    /// Run the pressable's action once, in either `PressActivation` mode —
    /// a single discrete press, like web's `HTMLElement.click()`.
    fn click(&self, node: &dyn Any) {
        let Some(ios_node) = node.downcast_ref::<IosNode>() else {
            return;
        };
        let view = ios_node.as_view();
        let is_touch_view: bool =
            unsafe { msg_send![view, isKindOfClass: objc2::class!(IdealystTouchView)] };
        if is_touch_view {
            // SAFETY: dynamic class just confirmed `IdealystTouchView`.
            let tv: &crate::imp::touch::IdealystTouchView =
                unsafe { &*(view as *const UIView as *const crate::imp::touch::IdealystTouchView) };
            tv.fire_activate();
        }
    }
    fn rect(&self, node: &dyn Any) -> ViewportRect {
        rect_of_node(node)
    }
}
pub(crate) static IOS_PRESSABLE_OPS: IosPressableOps = IosPressableOps;

pub(crate) struct IosViewOps;
impl ViewOps for IosViewOps {
    fn subscribe_layout(
        &self,
        node: &dyn Any,
        callback: Box<dyn Fn(f32, f32)>,
    ) -> LayoutSubscription {
        let Some(ios_node) = node.downcast_ref::<IosNode>() else {
            return LayoutSubscription::noop();
        };
        // Same key derivation as `view_to_layout` / `IosNode::view_key`.
        let key = ios_node.as_view() as *const UIView as usize;
        backend_apple_core::layout_subs::subscribe(key, callback)
    }

    fn rect(&self, node: &dyn Any) -> ViewportRect {
        rect_of_node(node)
    }
    fn frame(&self, node: &dyn Any) -> Option<ViewportRect> {
        let ios_node = node.downcast_ref::<IosNode>()?;
        let view = ios_node.as_view();
        let frame: CGRect = unsafe { msg_send![view, frame] };
        Some(ViewportRect {
            x: frame.origin.x as f32,
            y: frame.origin.y as f32,
            width: frame.size.width as f32,
            height: frame.size.height as f32,
        })
    }
    fn absolute_frame(&self, node: &dyn Any) -> Option<ViewportRect> {
        // Same conversion as `rect_of_node`, but returns None when
        // not yet in a window instead of the zero-rect sentinel.
        let ios_node = node.downcast_ref::<IosNode>()?;
        let view = ios_node.as_view();
        let bounds: CGRect = unsafe { msg_send![view, bounds] };
        let window: Option<Retained<UIView>> = unsafe {
            let w: *mut UIView = msg_send![view, window];
            if w.is_null() { None } else { Retained::retain(w) }
        };
        let window = window?;
        let frame_in_window: CGRect = unsafe {
            msg_send![view, convertRect: bounds, toView: &*window]
        };
        Some(ViewportRect {
            x: frame_in_window.origin.x as f32,
            y: frame_in_window.origin.y as f32,
            width: frame_in_window.size.width as f32,
            height: frame_in_window.size.height as f32,
        })
    }

    /// Route `AnimatedValue::bind` writes through the existing
    /// `backend_ios_mobile::set_animated_f32` free function so the
    /// framework's animation-binding helper doesn't have to know
    /// about `IosNode`. Downcasts to `IosNode` (the handle's
    /// concrete node type); silently no-ops if the cast fails
    /// (which would mean the framework handed us a node from a
    /// different backend).
    fn set_animated_f32(
        &self,
        node: &dyn Any,
        prop: runtime_shared::animation::AnimProp,
        value: f32,
    ) {
        if let Some(n) = node.downcast_ref::<IosNode>() {
            crate::imp::set_animated_f32(n, prop, value);
        }
    }

    /// Color-family analog of [`Self::set_animated_f32`].
    fn set_animated_color(
        &self,
        node: &dyn Any,
        prop: runtime_shared::animation::AnimProp,
        value: [f32; 4],
    ) {
        if let Some(n) = node.downcast_ref::<IosNode>() {
            crate::imp::set_animated_color(n, prop, value);
        }
    }
}
pub(crate) static IOS_VIEW_OPS: IosViewOps = IosViewOps;

/// `ScrollViewOps` for iOS — programmatic scrolling (`scroll_to`) via
/// `UIScrollView.setContentOffset:animated:`. Without it the framework's
/// `ScrollViewHandle::scroll_to` dispatches through the no-op default and
/// silently does nothing (e.g. drag-to-edge autoscroll never moves).
pub(crate) struct IosScrollViewOps;
impl runtime_shared::primitives::scroll_view::ScrollViewOps for IosScrollViewOps {
    fn scroll_to(&self, node: &dyn Any, x: f32, y: f32) {
        if let Some(IosNode::ScrollView(sv)) = node.downcast_ref::<IosNode>() {
            // From the start of the range, not raw `contentOffset`: see
            // `scroll_port::lead_inset`.
            let (left, top) = super::scroll_port::lead_inset(&**sv);
            let offset = CGPoint { x: x as f64 - left, y: y as f64 - top };
            // animated:false — the caller (an autoscroll loop) drives the pacing
            // per frame; UIKit's own animation would fight it.
            let _: () = unsafe { msg_send![sv, setContentOffset: offset, animated: false] };
        }
    }
}
pub(crate) static IOS_SCROLL_OPS: IosScrollViewOps = IosScrollViewOps;

/// `VirtualizerOps` for iOS. The virtualizer's node is its
/// `UICollectionView` wrapped as `IosNode::View` (see
/// `create_virtualizer_impl`) — and a UICollectionView *is* a
/// UIScrollView, so offset read/write is the same `contentOffset`
/// surface `IosScrollViewOps` uses. That's what makes a virtualizer
/// and a scroll_view report identical offsets for the same gesture.
///
/// Note the node arrives as `View`, not `ScrollView`: the enum variant
/// records how the framework mounts the node, not what UIKit class it
/// is, so matching on `ScrollView` here would silently no-op.
pub(crate) struct IosVirtualizerOps;
impl runtime_shared::primitives::virtualizer::VirtualizerOps for IosVirtualizerOps {
    /// `scrollToItemAtIndexPath:` lets UIKit resolve the item's frame
    /// from its own live layout; recomputing the offset here would
    /// drift from what is on screen once sizes are refined.
    fn scroll_to_index(&self, node: &dyn Any, index: usize) {
        let Some(IosNode::View(cv)) = node.downcast_ref::<IosNode>() else {
            return;
        };
        let index_path: *mut objc2::runtime::AnyObject = unsafe {
            msg_send![
                objc2::class!(NSIndexPath),
                indexPathForItem: index as isize,
                inSection: 0isize,
            ]
        };
        if index_path.is_null() {
            return;
        }
        // UICollectionViewScrollPositionTop = 1 << 0. UIKit ignores
        // the off-axis component for a single-direction flow layout,
        // so one constant serves both axes — the same leading-edge
        // alignment the web shim implements.
        let _: () = unsafe {
            msg_send![
                cv,
                scrollToItemAtIndexPath: index_path,
                atScrollPosition: 1usize,
                animated: false,
            ]
        };
    }

    fn scroll_offset(&self, node: &dyn Any) -> (f32, f32) {
        let Some(IosNode::View(cv)) = node.downcast_ref::<IosNode>() else {
            return (0.0, 0.0);
        };
        let offset: CGPoint = unsafe { msg_send![cv, contentOffset] };
        // An end-anchored list pads short content with `contentInset`;
        // offsets are reported without it (see the virtualizer's "End
        // anchoring").
        let (dx, dy) = super::virtualizer::end_pad_shift(cv);
        ((offset.x + dx) as f32, (offset.y + dy) as f32)
    }

    fn scroll_to(&self, node: &dyn Any, x: f32, y: f32) {
        let Some(IosNode::View(cv)) = node.downcast_ref::<IosNode>() else {
            return;
        };
        let (dx, dy) = super::virtualizer::end_pad_shift(cv);
        let offset = CGPoint { x: x as f64 - dx, y: y as f64 - dy };
        // animated:false for the same reason `IosScrollViewOps` uses
        // it — a caller driving pacing per frame would fight UIKit's
        // own animation.
        let _: () = unsafe { msg_send![cv, setContentOffset: offset, animated: false] };
    }

    fn scroll_to_end(&self, node: &dyn Any) {
        if let Some(IosNode::View(cv)) = node.downcast_ref::<IosNode>() {
            super::virtualizer::scroll_to_end(cv);
        }
    }

    fn is_at_end(&self, node: &dyn Any) -> bool {
        match node.downcast_ref::<IosNode>() {
            Some(IosNode::View(cv)) => super::virtualizer::is_at_end(cv),
            _ => true,
        }
    }
}
pub(crate) static IOS_VIRTUALIZER_OPS: IosVirtualizerOps = IosVirtualizerOps;

// `IosTextOps` provides the same animated-color dispatch as
// `IosViewOps` but on a text-bearing widget — `set_animated_color`
// routes to `set_animated_color` on the backend, which (in turn)
// dispatches to `UILabel.textColor` for label nodes.
pub(crate) struct IosTextOps;
impl runtime_shared::TextOps for IosTextOps {
    fn set_animated_color(
        &self,
        node: &dyn Any,
        prop: runtime_shared::animation::AnimProp,
        value: [f32; 4],
    ) {
        if let Some(n) = node.downcast_ref::<IosNode>() {
            crate::imp::set_animated_color(n, prop, value);
        }
    }
}
pub(crate) static IOS_TEXT_OPS: IosTextOps = IosTextOps;

/// UITextField-backed implementation of the framework's
/// `TextInputOps`. Handles the imperative surface exposed via
/// `Ref<TextInputHandle>`: `focus`, `blur`, `select_all`, and
/// `insert_text`. The handle's `node: Rc<dyn Any>` is the
/// `Retained<UITextField>` we boxed in `make_text_input_handle`.
pub(crate) struct IosTextInputOps;
impl TextInputOps for IosTextInputOps {
    fn focus(&self, node: &dyn Any) {
        if let Some(field) = node.downcast_ref::<Retained<UITextField>>() {
            // Attach-safe: a windowless field becomes first responder once
            // it gets a window (`pending_focus`).
            crate::imp::pending_focus::request_focus(field);
        }
    }
    fn blur(&self, node: &dyn Any) {
        if let Some(field) = node.downcast_ref::<Retained<UITextField>>() {
            crate::imp::pending_focus::cancel(field);
            let _: bool = unsafe { msg_send![&**field, resignFirstResponder] };
        }
    }
    fn select_all(&self, node: &dyn Any) {
        if let Some(field) = node.downcast_ref::<Retained<UITextField>>() {
            // `selectAll:` is the responder-chain action UIKit uses
            // for the system "Select All" menu. Passing nil as the
            // sender mirrors how a user-initiated selection would be
            // dispatched.
            let nil: *mut NSObject = std::ptr::null_mut();
            let _: () = unsafe { msg_send![&**field, selectAll: nil] };
        }
    }
    fn insert_text(&self, node: &dyn Any, text: &str) {
        // UITextField conforms to the `UIKeyInput` protocol;
        // `insertText:` replaces the current selection (or inserts at
        // the caret if none) with the given NSString and advances the
        // caret. This is what UIKit calls internally when the user
        // types — so going through it fires `editingChanged` too,
        // which means the controlling `Signal` updates without us
        // touching it manually.
        if let Some(field) = node.downcast_ref::<Retained<UITextField>>() {
            let ns = NSString::from_str(text);
            let _: () = unsafe { msg_send![&**field, insertText: &*ns] };
        }
    }
}
pub(crate) static IOS_TEXT_INPUT_OPS: IosTextInputOps = IosTextInputOps;

/// UITextView-backed `TextAreaOps`. Mirror of [`IosTextInputOps`];
/// the only differences are the underlying UIKit widget and the
/// `selectAll:` dispatch path (UITextView accepts the same selector
/// via its responder chain).
pub(crate) struct IosTextAreaOps;
impl TextAreaOps for IosTextAreaOps {
    fn focus(&self, node: &dyn Any) {
        if let Some(view) = node.downcast_ref::<Retained<UITextView>>() {
            // Attach-safe (`pending_focus`).
            crate::imp::pending_focus::request_focus(view);
        }
    }
    fn blur(&self, node: &dyn Any) {
        if let Some(view) = node.downcast_ref::<Retained<UITextView>>() {
            crate::imp::pending_focus::cancel(view);
            let _: bool = unsafe { msg_send![&**view, resignFirstResponder] };
        }
    }
    fn select_all(&self, node: &dyn Any) {
        if let Some(view) = node.downcast_ref::<Retained<UITextView>>() {
            let nil: *mut NSObject = std::ptr::null_mut();
            let _: () = unsafe { msg_send![&**view, selectAll: nil] };
        }
    }
    fn insert_text(&self, node: &dyn Any, text: &str) {
        if let Some(view) = node.downcast_ref::<Retained<UITextView>>() {
            let ns = NSString::from_str(text);
            let _: () = unsafe { msg_send![&**view, insertText: &*ns] };
            report_selection(view);
        }
    }
    fn value(&self, node: &dyn Any) -> String {
        let Some(view) = node.downcast_ref::<Retained<UITextView>>() else { return String::new() };
        let text: Option<Retained<NSString>> = unsafe { objc2::msg_send_id![&**view, text] };
        text.map(|t| t.to_string()).unwrap_or_default()
    }
    fn selection_utf16(&self, node: &dyn Any) -> Option<(usize, usize)> {
        let view = node.downcast_ref::<Retained<UITextView>>()?;
        let r: objc2_foundation::NSRange = unsafe { msg_send![&**view, selectedRange] };
        Some((r.location, r.location + r.length))
    }
    fn set_selection_utf16(&self, node: &dyn Any, start: usize, end: usize) {
        if let Some(view) = node.downcast_ref::<Retained<UITextView>>() {
            let r = objc2_foundation::NSRange { location: start, length: end - start };
            let _: () = unsafe { msg_send![&**view, setSelectedRange: r] };
            report_selection(view);
        }
    }
    /// `caretRectForPosition:` (UITextInput) at the selection's end, in
    /// the text view's coordinates, brought into its window — the space
    /// `rect_of_node` answers in.
    fn caret_rect(&self, node: &dyn Any) -> Option<ViewportRect> {
        let view = node.downcast_ref::<Retained<UITextView>>()?;
        let window: Option<Retained<UIView>> = unsafe { objc2::msg_send_id![&**view, window] };
        let window = window?;
        let r: objc2_foundation::NSRange = unsafe { msg_send![&**view, selectedRange] };
        let rect: CGRect = unsafe {
            let begin: Retained<NSObject> = objc2::msg_send_id![&**view, beginningOfDocument];
            let pos: Option<Retained<NSObject>> =
                objc2::msg_send_id![&**view, positionFromPosition: &*begin, offset: (r.location + r.length) as isize];
            let pos = pos.unwrap_or(begin);
            let local: CGRect = msg_send![&**view, caretRectForPosition: &*pos];
            msg_send![&**view, convertRect: local, toView: &*window]
        };
        Some(ViewportRect {
            x: rect.origin.x as f32,
            y: rect.origin.y as f32,
            width: rect.size.width as f32,
            height: rect.size.height as f32,
        })
    }
}

/// A programmatic move reaches the listener even where UIKit stays quiet
/// about it (it does not call `textViewDidChangeSelection:` for every
/// `selectedRange` write); a repeat is dropped by the vocabulary.
fn report_selection(view: &UITextView) {
    if let Some(delegate) = crate::imp::callbacks::TextKeyDelegate::of_text_view(view) {
        delegate.report_selection(view);
    }
}
pub(crate) static IOS_TEXT_AREA_OPS: IosTextAreaOps = IosTextAreaOps;
