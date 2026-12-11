//! Backend-provided `*Ops` impls for `ViewHandle` / `TextHandle`.
//!
//! Without these, the framework's `AnimatedValue::bind(ref)` writes
//! end up dispatching through `NoopViewOps` and silently no-op. The
//! framework can't know how to talk to our concrete `MacosNode`
//! type — only the backend can. These `*Ops` impls bridge the
//! gap by downcasting `node: &dyn Any` → `&MacosNode` and calling
//! into the per-prop writers in [`crate::imp::animated`].
//!
//! Mirrors the iOS handles in `backend-ios-mobile/src/imp/handles.rs`.

use std::any::Any;
use std::rc::Rc;

use runtime_shared::primitives::portal::ViewportRect;
use runtime_shared::{LayoutSubscription, ViewOps, ViewHandle, TextHandle};
use objc2::msg_send;
use objc2_app_kit::NSView;
use objc2_foundation::CGRect;

use crate::imp::MacosNode;

/// Stable pointer key for an `NSView`, shared by `subscribe_layout`
/// (which stores `&NSView`) and the layout loop (which holds a
/// `Retained<NSView>`). Both must derive the key the same way.
pub(crate) fn view_key(view: &NSView) -> usize {
    view as *const NSView as usize
}

/// Fire every `on_layout` callback registered for `view_key` with the
/// view's resolved inline-size (`w`) and block-size (`h`). Called once
/// per view per layout pass from `compute_and_apply_layout` (the AppKit
/// analog of the web `ResizeObserver`). The registry is the shared
/// `backend_apple_core::layout_subs` one, which also schedules the
/// flush after the callbacks run.
pub(crate) fn fire_layout_for_view(view_key: usize, w: f32, h: f32) {
    backend_apple_core::layout_subs::fire(view_key, w, h);
}

// =========================================================================
// View ops
// =========================================================================

pub(crate) struct MacosViewOps;

impl ViewOps for MacosViewOps {
    fn subscribe_layout(
        &self,
        node: &dyn Any,
        callback: Box<dyn Fn(f32, f32)>,
    ) -> LayoutSubscription {
        let Some(macos_node) = node.downcast_ref::<MacosNode>() else {
            return LayoutSubscription::noop();
        };
        backend_apple_core::layout_subs::subscribe(view_key(macos_node.as_view()), callback)
    }

    fn rect(&self, node: &dyn Any) -> ViewportRect {
        // Overlay anchoring contract: this MUST be the viewport/window-relative
        // rect, NOT the parent-relative `view.frame`. A trigger nested below the
        // window root has a frame in its parent's space, so feeding that to the
        // portal placement math anchored every tooltip/popover to the window's
        // top-left. Delegate to the same window-space conversion as
        // `absolute_frame`; the zero rect is the documented "centered fallback"
        // sentinel for the not-yet-mounted case.
        absolute_rect_of_node(node).unwrap_or(ViewportRect {
            x: 0.0,
            y: 0.0,
            width: 0.0,
            height: 0.0,
        })
    }

    fn frame(&self, node: &dyn Any) -> Option<ViewportRect> {
        let macos_node = node.downcast_ref::<MacosNode>()?;
        let view = macos_node.as_view();
        let frame: CGRect = unsafe { msg_send![view, frame] };
        Some(ViewportRect {
            x: frame.origin.x as f32,
            y: frame.origin.y as f32,
            width: frame.size.width as f32,
            height: frame.size.height as f32,
        })
    }

    fn absolute_frame(&self, node: &dyn Any) -> Option<ViewportRect> {
        absolute_rect_of_node(node)
    }

    /// Route `AnimatedValue::bind` writes through the global
    /// `set_animated_f32` helper. Downcasts to `MacosNode`; silently
    /// no-ops if the cast fails (would mean a node from a different
    /// backend).
    fn set_animated_f32(
        &self,
        node: &dyn Any,
        prop: runtime_shared::animation::AnimProp,
        value: f32,
    ) {
        if let Some(n) = node.downcast_ref::<MacosNode>() {
            crate::imp::set_animated_f32(n, prop, value);
        }
    }

    fn set_animated_color(
        &self,
        node: &dyn Any,
        prop: runtime_shared::animation::AnimProp,
        value: [f32; 4],
    ) {
        if let Some(n) = node.downcast_ref::<MacosNode>() {
            crate::imp::set_animated_color(n, prop, value);
        }
    }

    fn install_keyframe_animation(
        &self,
        node: &dyn Any,
        prop: runtime_shared::animation::AnimProp,
        keyframes: &[(f32, f32)],
        duration_ms: u32,
        repeat_forever: bool,
        autoreverse: bool,
    ) -> bool {
        match node.downcast_ref::<MacosNode>() {
            Some(n) => crate::imp::animated::install_keyframe_animation(
                n,
                prop,
                keyframes,
                duration_ms,
                repeat_forever,
                autoreverse,
            ),
            None => false,
        }
    }
}

pub(crate) static MACOS_VIEW_OPS: MacosViewOps = MacosViewOps;

// =========================================================================
// Button / Pressable ops — anchor measurement
// =========================================================================
//
// Without these, `make_button_handle` / `make_pressable_handle` fall back to
// the trait's `Noop*Ops`, whose `rect()` returns the ZERO rect. An overlay
// anchored to a Button or Pressable (every idea-ui `Popover`, whose trigger is
// a `Pressable`) then measured a zero-size trigger, so the anchor tracker
// early-returned every frame and the popover froze at its unmeasured fallback
// near the top-left. `rect()` here returns the same window-relative rect as
// `MacosViewOps` so a Button/Pressable anchor measures like a `view` one.
// Mirrors iOS's `IosButtonOps` / `IosPressableOps`.

pub(crate) struct MacosButtonOps;
impl runtime_shared::ButtonOps for MacosButtonOps {
    fn click(&self, _node: &dyn Any) {
        // Programmatic click via the handle isn't wired on macOS (matches iOS):
        // the Robot drives clicks through the stored on_press action, and author
        // code rarely calls `handle.click()`. The previous behavior (NoopButtonOps)
        // was also a no-op, so this is no regression — only `rect()` gains a value.
    }
    fn rect(&self, node: &dyn Any) -> ViewportRect {
        absolute_rect_of_node(node).unwrap_or(ViewportRect { x: 0.0, y: 0.0, width: 0.0, height: 0.0 })
    }
}
pub(crate) static MACOS_BUTTON_OPS: MacosButtonOps = MacosButtonOps;

pub(crate) struct MacosPressableOps;
impl runtime_shared::PressableOps for MacosPressableOps {
    /// Fire the pressable's activation closure once — the one keyboard and
    /// AXPress run — in either `PressActivation` mode, so a programmatic
    /// click is a single discrete press like web's `HTMLElement.click()`.
    fn click(&self, node: &dyn Any) {
        let Some(MacosNode::View(view)) = node.downcast_ref::<MacosNode>() else {
            return;
        };
        if let Some(flipped) = crate::imp::as_flipped_view(view) {
            flipped.fire_activate();
        }
    }
    fn rect(&self, node: &dyn Any) -> ViewportRect {
        absolute_rect_of_node(node).unwrap_or(ViewportRect { x: 0.0, y: 0.0, width: 0.0, height: 0.0 })
    }
}
pub(crate) static MACOS_PRESSABLE_OPS: MacosPressableOps = MacosPressableOps;

/// Build a [`ButtonHandle`] backed by the node so it can be an anchor target.
pub(crate) fn make_button_handle(node: &MacosNode) -> runtime_shared::ButtonHandle {
    runtime_shared::ButtonHandle::new(Rc::new(node.clone()) as Rc<dyn Any>, &MACOS_BUTTON_OPS)
}

/// Build a [`PressableHandle`] backed by the node so it can be an anchor target.
pub(crate) fn make_pressable_handle(node: &MacosNode) -> runtime_shared::PressableHandle {
    runtime_shared::PressableHandle::new(Rc::new(node.clone()) as Rc<dyn Any>, &MACOS_PRESSABLE_OPS)
}

// =========================================================================
// ScrollView ops
// =========================================================================

/// `ScrollViewOps` for macOS — programmatic scrolling (`scroll_to`) by moving
/// the `NSScrollView`'s clip view. Without it `ScrollViewHandle::scroll_to`
/// dispatches through the no-op default and silently does nothing (so e.g.
/// drag-to-edge autoscroll never moves). Interoperable with the web/iOS
/// `scroll_to` — same content-pixel coordinate space.
pub(crate) struct MacosScrollViewOps;

impl runtime_shared::primitives::scroll_view::ScrollViewOps for MacosScrollViewOps {
    fn scroll_to(&self, node: &dyn Any, x: f32, y: f32) {
        let Some(macos_node) = node.downcast_ref::<MacosNode>() else {
            return;
        };
        let scroll = macos_node.as_view(); // the NSScrollView
        // Scroll the clip view (contentView) and reflect it so the scroller +
        // documentView placement update. The documentView is `isFlipped`
        // (top-left coords, matching Taffy/web), so (x, y) maps directly —
        // `x` for the horizontal scroller. `setFrame:` on the documentView
        // alone wouldn't move it; AppKit needs `reflectScrolledClipView:`.
        let clip: *mut objc2::runtime::AnyObject = unsafe { msg_send![scroll, contentView] };
        if clip.is_null() {
            return;
        }
        let point = objc2_foundation::CGPoint {
            x: x as f64,
            y: y as f64,
        };
        let _: () = unsafe { msg_send![clip, scrollToPoint: point] };
        let _: () = unsafe { msg_send![scroll, reflectScrolledClipView: clip] };
    }
}

pub(crate) static MACOS_SCROLL_OPS: MacosScrollViewOps = MacosScrollViewOps;

/// Build a [`ScrollViewHandle`] for `node` backed by [`MacosScrollViewOps`].
pub(crate) fn make_scroll_view_handle(
    node: &MacosNode,
) -> runtime_shared::primitives::scroll_view::ScrollViewHandle {
    runtime_shared::primitives::scroll_view::ScrollViewHandle::new(
        Rc::new(node.clone()) as Rc<dyn Any>,
        &MACOS_SCROLL_OPS,
    )
}

// =========================================================================
// Virtualizer ops
// =========================================================================

/// The virtualizer's node IS its outer `NSScrollView` (see
/// `imp::virtualizer::create`, which returns the scroll view as the
/// mountable node), so offset read/write is the same clip-view
/// manipulation `MacosScrollViewOps` performs — the two primitives
/// converge on one coordinate space rather than each inventing its own.
pub(crate) struct MacosVirtualizerOps;

impl runtime_shared::primitives::virtualizer::VirtualizerOps for MacosVirtualizerOps {
    /// Delegates to `NSCollectionView.scrollToItemsAtIndexPaths:` so
    /// AppKit resolves the item's frame from its own live layout —
    /// item sizes may have been refined by measurement since mount, so
    /// recomputing the offset here would drift from what is on screen.
    /// `NSCollectionViewScrollPositionTop` (1 << 0) mirrors the web
    /// shim's leading-edge alignment.
    fn scroll_to_index(&self, node: &dyn Any, index: usize) {
        let Some(MacosNode::View(scroll)) = node.downcast_ref::<MacosNode>() else {
            return;
        };
        let doc_view: *mut objc2_app_kit::NSView = unsafe { msg_send![&**scroll, documentView] };
        if doc_view.is_null() {
            return;
        }
        // NSIndexPath's collection-view initializer is
        // `indexPathForItem:inSection:`; single-section lists always
        // use section 0, matching the data source.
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
        let set: *mut objc2::runtime::AnyObject =
            unsafe { msg_send![objc2::class!(NSSet), setWithObject: index_path] };
        // NSCollectionViewScrollPositionTop = 1 << 0; the horizontal
        // twin (…Left = 1 << 3) is unnecessary — AppKit ignores the
        // off-axis component for a single-direction flow layout.
        let _: () = unsafe {
            msg_send![doc_view, scrollToItemsAtIndexPaths: set, scrollPosition: 1usize]
        };
        // AppKit puts the item at the clip's leading edge; the row lands
        // just past the list's start inset instead, clear of whatever the
        // inset makes room for, as on every backend.
        let clip: *mut objc2_app_kit::NSView = unsafe { msg_send![&**scroll, contentView] };
        if let (Some((start, horizontal)), false) =
            (super::virtualizer::start_inset(unsafe { &*doc_view }), clip.is_null())
        {
            if start <= 0.0 {
                return;
            }
            let b: objc2_foundation::CGRect = unsafe { msg_send![clip, bounds] };
            let to = if horizontal {
                objc2_foundation::CGPoint { x: (b.origin.x - start).max(0.0), y: b.origin.y }
            } else {
                objc2_foundation::CGPoint { x: b.origin.x, y: (b.origin.y - start).max(0.0) }
            };
            let _: () = unsafe { msg_send![clip, scrollToPoint: to] };
            let _: () = unsafe { msg_send![&**scroll, reflectScrolledClipView: clip] };
        }
    }

    fn scroll_offset(&self, node: &dyn Any) -> (f32, f32) {
        let Some(MacosNode::View(scroll)) = node.downcast_ref::<MacosNode>() else {
            return (0.0, 0.0);
        };
        let clip: *mut objc2_app_kit::NSView = unsafe { msg_send![&**scroll, contentView] };
        if clip.is_null() {
            return (0.0, 0.0);
        }
        // Clip-view `bounds.origin` is the scrolled offset — the same
        // value `ScrollObserverTarget` reports to `on_scroll`, so a
        // pull read and a push callback can never disagree.
        let bounds: objc2_foundation::CGRect = unsafe { msg_send![clip, bounds] };
        (bounds.origin.x as f32, bounds.origin.y as f32)
    }

    fn scroll_to(&self, node: &dyn Any, x: f32, y: f32) {
        let Some(MacosNode::View(scroll)) = node.downcast_ref::<MacosNode>() else {
            return;
        };
        let clip: *mut objc2_app_kit::NSView = unsafe { msg_send![&**scroll, contentView] };
        if clip.is_null() {
            return;
        }
        let point = objc2_foundation::CGPoint {
            x: x as f64,
            y: y as f64,
        };
        let _: () = unsafe { msg_send![clip, scrollToPoint: point] };
        // Without `reflectScrolledClipView:` the scrollers and the
        // document stay where they were — the clip moves but nothing
        // redraws against it.
        let _: () = unsafe { msg_send![&**scroll, reflectScrolledClipView: clip] };
    }

    fn scroll_to_end(&self, node: &dyn Any) {
        if let Some(MacosNode::View(scroll)) = node.downcast_ref::<MacosNode>() {
            super::virtualizer::scroll_to_end(scroll);
        }
    }

    fn is_at_end(&self, node: &dyn Any) -> bool {
        match node.downcast_ref::<MacosNode>() {
            Some(MacosNode::View(scroll)) => super::virtualizer::is_at_end(scroll),
            _ => true,
        }
    }
}

pub(crate) static MACOS_VIRTUALIZER_OPS: MacosVirtualizerOps = MacosVirtualizerOps;

/// Build a [`VirtualizerHandle`] for `node` backed by
/// [`MacosVirtualizerOps`].
pub(crate) fn make_virtualizer_handle(
    node: &MacosNode,
) -> runtime_shared::primitives::virtualizer::VirtualizerHandle {
    runtime_shared::primitives::virtualizer::VirtualizerHandle::new(
        Rc::new(node.clone()) as Rc<dyn Any>,
        &MACOS_VIRTUALIZER_OPS,
    )
}

// =========================================================================
// Text ops
// =========================================================================

pub(crate) struct MacosTextOps;

impl runtime_shared::TextOps for MacosTextOps {
    fn set_animated_color(
        &self,
        node: &dyn Any,
        prop: runtime_shared::animation::AnimProp,
        value: [f32; 4],
    ) {
        if let Some(n) = node.downcast_ref::<MacosNode>() {
            crate::imp::set_animated_color(n, prop, value);
        }
    }
}

pub(crate) static MACOS_TEXT_OPS: MacosTextOps = MacosTextOps;

// =========================================================================
// Constructors used by the caps `make_*_handle` methods.
// =========================================================================

pub(crate) fn make_view_handle(node: &MacosNode) -> ViewHandle {
    ViewHandle::new(Rc::new(node.clone()) as Rc<dyn Any>, &MACOS_VIEW_OPS)
}

pub(crate) fn make_text_handle(node: &MacosNode) -> TextHandle {
    TextHandle::new(Rc::new(node.clone()) as Rc<dyn Any>, &MACOS_TEXT_OPS)
}

// =========================================================================
// Helpers
// =========================================================================

/// Window/viewport-relative rect for a node, or `None` when the view isn't
/// mounted in a window yet. Shared by `ViewOps::rect` (overlay anchoring) and
/// `ViewOps::absolute_frame` so both agree on coordinate space.
/// Whether AppKit shows `node` (`IntrospectionOps::is_shown`): in a
/// window, not hidden itself or through an ancestor
/// (`isHiddenOrHasHiddenAncestor`), and not faded out — the product of
/// `alphaValue` × layer opacity up the superview chain above ~0. The layer
/// counts because the framework animates opacity on the layer, which
/// `alphaValue` doesn't reflect.
pub(crate) fn is_node_shown(node: &MacosNode) -> bool {
    let view = node.as_view();
    let window: *mut NSView = unsafe { msg_send![view, window] };
    if window.is_null() {
        return false;
    }
    let hidden: bool = unsafe { msg_send![view, isHiddenOrHasHiddenAncestor] };
    if hidden {
        return false;
    }
    let mut alpha = 1.0f64;
    let mut cur: *mut NSView = view as *const NSView as *mut NSView;
    while !cur.is_null() {
        let a: f64 = unsafe { msg_send![cur, alphaValue] };
        let layer: *mut objc2::runtime::AnyObject = unsafe { msg_send![cur, layer] };
        let l: f32 = if layer.is_null() { 1.0 } else { unsafe { msg_send![layer, opacity] } };
        alpha *= a * l as f64;
        cur = unsafe { msg_send![cur, superview] };
    }
    alpha > TRANSPARENT
}

/// How AppKit clips `node`'s descendants (`IntrospectionOps::content_clip`):
/// a scroll view (`scroll_view`, a virtualizer's outer `NSScrollView`)
/// scrolls them into its clip view; a layer with `masksToBounds` (what
/// `overflow: hidden` sets — `backend_apple_core::clip`) cuts them.
pub(crate) fn content_clip(node: &MacosNode) -> runtime_vocabulary::caps::ContentClip {
    use runtime_vocabulary::caps::ContentClip;
    let view = node.as_view();
    let scroller: bool = unsafe { msg_send![view, isKindOfClass: objc2::class!(NSScrollView)] };
    if scroller {
        return ContentClip::Scroll;
    }
    let layer: *mut objc2::runtime::AnyObject = unsafe { msg_send![view, layer] };
    let masks: bool = !layer.is_null() && unsafe { msg_send![layer, masksToBounds] };
    if masks {
        ContentClip::Hidden
    } else {
        ContentClip::Visible
    }
}

/// `IntrospectionOps::scroll_port` on macOS: an `NSScrollView` node (a
/// `scroll_view`, a virtualizer's outer scroller) — its clip view's bounds
/// origin is the offset, the document view's size less the clip view's the
/// range. A window does not scroll: no `Host` scroller.
pub(crate) fn scroll_port(
    node: &MacosNode,
    target: runtime_vocabulary::caps::ScrollTarget,
) -> Option<runtime_vocabulary::caps::ScrollPort> {
    if target != runtime_vocabulary::caps::ScrollTarget::Node {
        return None;
    }
    let view = node.as_view();
    let scroller: bool = unsafe { msg_send![view, isKindOfClass: objc2::class!(NSScrollView)] };
    if !scroller {
        return None;
    }
    let clip: *mut NSView = unsafe { msg_send![view, contentView] };
    let doc: *mut NSView = unsafe { msg_send![view, documentView] };
    if clip.is_null() || doc.is_null() {
        return None;
    }
    let bounds: CGRect = unsafe { msg_send![&*clip, bounds] };
    let content: CGRect = unsafe { msg_send![&*doc, frame] };
    Some(runtime_vocabulary::caps::ScrollPort {
        x: bounds.origin.x as f32,
        y: bounds.origin.y as f32,
        max_x: (content.size.width - bounds.size.width).max(0.0) as f32,
        max_y: (content.size.height - bounds.size.height).max(0.0) as f32,
        port: None,
    })
}

/// `IntrospectionOps::set_scroll_offset` on macOS: the clip view scrolls
/// to the point, then the scroll view is told (`reflectScrolledClipView:`)
/// — which fires its scroll notifications, so it runs as an injection
/// after the backend borrow is released.
pub(crate) fn set_scroll_offset(
    node: &MacosNode,
    target: runtime_vocabulary::caps::ScrollTarget,
    x: f32,
    y: f32,
) -> Option<runtime_vocabulary::caps::NativeInjection> {
    scroll_port(node, target)?;
    let node = node.clone();
    Some(Box::new(move || {
        let view = node.as_view();
        let clip: *mut NSView = unsafe { msg_send![view, contentView] };
        if clip.is_null() {
            return Err("the scroll view has no clip view".into());
        }
        let point = objc2_foundation::CGPoint { x: x as f64, y: y as f64 };
        unsafe {
            let _: () = msg_send![&*clip, scrollToPoint: point];
            let _: () = msg_send![view, reflectScrolledClipView: &*clip];
        }
        Ok(())
    }))
}

/// Opacity at or below which a view counts as invisible — the same bar the
/// painted backends use for hit testing (`effective_opacity() <= 0.003`).
const TRANSPARENT: f64 = 0.003;

pub(crate) fn absolute_rect_of_node(node: &dyn Any) -> Option<ViewportRect> {
    let macos_node = node.downcast_ref::<MacosNode>()?;
    let view = macos_node.as_view();
    let bounds: CGRect = unsafe { msg_send![view, bounds] };
    let window: *mut NSView = unsafe { msg_send![view, window] };
    if window.is_null() {
        return None;
    }
    // Convert into the window's `contentView`, NOT `nil`. Passing `nil`
    // yields AppKit's window *base* coordinates, which are BOTTOM-LEFT
    // (y grows up). The contentView is the `isFlipped` full-window host, so
    // its space is TOP-LEFT window coordinates (y grows down) — matching the
    // touch `window_position` path (see `view.rs`, which converts a point
    // into the same contentView) and the documented top-left
    // `ViewportRect` / `TouchPoint` convention. Without this, this rect's Y
    // is inverted relative to touch coordinates, so any window-space
    // hit-testing (drag-and-drop collision, overlay anchoring) silently
    // fails on macOS.
    let content: *mut NSView = unsafe { msg_send![window, contentView] };
    let to_view: *mut NSView = if content.is_null() {
        std::ptr::null_mut()
    } else {
        content
    };
    // `convertRect:` is frame-based and ignores CALayer transforms, so a view
    // moved by one (its own or an ancestor's) reports where its frame is, not
    // where it paints. The rect is the painted one, matching the touch
    // `window_position` the SDK hit-tests it against (without this,
    // drag-and-drop drops land offset by the transform — more the further the
    // target sits from the origin).
    let painted = match super::animated::painted_rect(view) {
        Some(r) => r,
        None => unsafe { msg_send![view, convertRect: bounds, toView: to_view] },
    };
    Some(ViewportRect {
        x: painted.origin.x as f32,
        y: painted.origin.y as f32,
        width: painted.size.width as f32,
        height: painted.size.height as f32,
    })
}

// =========================================================================
// Text input / text area ops — programmatic focus / blur / select / insert.
// =========================================================================
//
// macOS has no built-in bridge for the SDK's `TextInputHandle::focus()` etc.
// (the framework falls back to `NoopTextInputOps`, which silently does
// nothing — so a controlled editor can't put the caret in the field). These
// impls dispatch through the AppKit responder chain: `focus()` makes the
// widget the window's first responder (which is what shows the blinking
// insertion point and starts key delivery). Mirrors the iOS handles.

use objc2_foundation::NSString;
use runtime_shared::primitives::text_area::{TextAreaHandle, TextAreaOps};
use runtime_shared::primitives::text_input::{TextInputHandle, TextInputOps};

/// Make `node`'s view the window's first responder — shows the caret and
/// routes keystrokes to it. Attach-safe: a field not yet in a window becomes
/// first responder once it gets one (`pending_focus`).
fn make_first_responder(node: &dyn Any) {
    let Some(n) = node.downcast_ref::<MacosNode>() else { return };
    // For a `text_area` the node is the NSScrollView wrapper — focus must land
    // on the inner NSTextView, not the scroll view. `editable_text_target` is
    // identity for a single-line NSTextField.
    let target = crate::imp::editable_text_target(n.as_view());
    crate::imp::pending_focus::request_focus(&target);
}

/// Resign first responder (clears the caret), via the window. Also cancels a
/// focus still waiting for the field to get a window.
fn resign_first_responder(node: &dyn Any) {
    let Some(n) = node.downcast_ref::<MacosNode>() else { return };
    let target = crate::imp::editable_text_target(n.as_view());
    crate::imp::pending_focus::cancel(&target);
    let target: &NSView = &target;
    unsafe {
        let window: *mut objc2::runtime::AnyObject = msg_send![target, window];
        if !window.is_null() {
            let nil: *mut objc2::runtime::AnyObject = std::ptr::null_mut();
            let _: bool = msg_send![window, makeFirstResponder: nil];
        }
    }
}

/// Select the field's whole contents. A `text_area`'s `NSTextView` takes
/// `selectAll:` itself. An `NSTextField` does not respond to it (sending it
/// aborts): its selection belongs to the field editor, which exists only
/// while the field is editing. A field that isn't editing has no selection
/// to set; a `focus()` puts its caret at the end (`pending_focus`).
fn select_all_text(node: &dyn Any) {
    let Some(n) = node.downcast_ref::<MacosNode>() else { return };
    let target = crate::imp::editable_text_target(n.as_view());
    let nil: *mut objc2::runtime::AnyObject = std::ptr::null_mut();
    unsafe {
        let is_field: bool = msg_send![&*target, isKindOfClass: objc2::class!(NSTextField)];
        if !is_field {
            let _: () = msg_send![&*target, selectAll: nil];
            return;
        }
        let editor: *mut objc2::runtime::AnyObject = msg_send![&*target, currentEditor];
        if !editor.is_null() {
            let _: () = msg_send![editor, selectAll: nil];
        }
    }
}

/// Insert `text` at the caret (best-effort; the controlling `Signal` stays the
/// source of truth via the widget's normal change notification).
fn insert_text_into(node: &dyn Any, text: &str) {
    let Some(n) = node.downcast_ref::<MacosNode>() else { return };
    let target = crate::imp::editable_text_target(n.as_view());
    let s = NSString::from_str(text);
    unsafe {
        let _: () = msg_send![&*target, insertText: &*s];
    }
}

pub(crate) struct MacosTextInputOps;
impl TextInputOps for MacosTextInputOps {
    fn focus(&self, node: &dyn Any) {
        make_first_responder(node);
    }
    /// A programmatic blur is a dismiss, so the field's cancelable `on_blur`
    /// decides it, as the outside-click path does: a `Keep` leaves the field
    /// editing. Asked only while the field holds focus — blurring a field
    /// that isn't focused is a no-op with no `on_blur`, as on iOS (where
    /// `resignFirstResponder` consults `textFieldShouldEndEditing:` only
    /// for the editing field).
    fn blur(&self, node: &dyn Any) {
        if let Some(n) = node.downcast_ref::<MacosNode>() {
            let field = n.as_view();
            if crate::imp::view::holds_keyboard_focus(field)
                && !crate::imp::view::text_field_blur_allows(field)
            {
                return;
            }
        }
        resign_first_responder(node);
    }
    fn select_all(&self, node: &dyn Any) {
        select_all_text(node);
    }
    fn insert_text(&self, node: &dyn Any, text: &str) {
        insert_text_into(node, text);
    }
}
pub(crate) static MACOS_TEXT_INPUT_OPS: MacosTextInputOps = MacosTextInputOps;

pub(crate) struct MacosTextAreaOps;
impl TextAreaOps for MacosTextAreaOps {
    fn focus(&self, node: &dyn Any) {
        make_first_responder(node);
    }
    fn blur(&self, node: &dyn Any) {
        resign_first_responder(node);
    }
    fn select_all(&self, node: &dyn Any) {
        select_all_text(node);
    }
    fn insert_text(&self, node: &dyn Any, text: &str) {
        insert_text_into(node, text);
    }
    fn value(&self, node: &dyn Any) -> String {
        let Some(n) = node.downcast_ref::<MacosNode>() else { return String::new() };
        let tv = crate::imp::editable_text_target(n.as_view());
        let s: *mut NSString = unsafe { msg_send![&*tv, string] };
        if s.is_null() { String::new() } else { unsafe { (*s).to_string() } }
    }
    fn selection_utf16(&self, node: &dyn Any) -> Option<(usize, usize)> {
        let n = node.downcast_ref::<MacosNode>()?;
        let tv = crate::imp::editable_text_target(n.as_view());
        let r: objc2_foundation::NSRange = unsafe { msg_send![&*tv, selectedRange] };
        Some((r.location, r.location + r.length))
    }
    fn set_selection_utf16(&self, node: &dyn Any, start: usize, end: usize) {
        let Some(n) = node.downcast_ref::<MacosNode>() else { return };
        let tv = crate::imp::editable_text_target(n.as_view());
        let r = objc2_foundation::NSRange { location: start, length: end - start };
        let _: () = unsafe { msg_send![&*tv, setSelectedRange: r] };
    }
    /// `firstRectForCharacterRange:actualRange:` with an empty range is
    /// the text system's own caret geometry (the rect an input method
    /// anchors its candidate window to). It answers in SCREEN coordinates;
    /// the rect is brought back through the window into its flipped
    /// `contentView`, the space every `ViewportRect` here is in (see
    /// `absolute_rect_of_node`).
    fn caret_rect(&self, node: &dyn Any) -> Option<ViewportRect> {
        let n = node.downcast_ref::<MacosNode>()?;
        let tv = crate::imp::editable_text_target(n.as_view());
        let window: *mut objc2::runtime::AnyObject = unsafe { msg_send![&*tv, window] };
        if window.is_null() {
            return None;
        }
        let sel: objc2_foundation::NSRange = unsafe { msg_send![&*tv, selectedRange] };
        let caret = objc2_foundation::NSRange { location: sel.location + sel.length, length: 0 };
        let screen: CGRect = unsafe {
            msg_send![&*tv, firstRectForCharacterRange: caret, actualRange: std::ptr::null_mut::<objc2_foundation::NSRange>()]
        };
        let in_window: CGRect = unsafe { msg_send![window, convertRectFromScreen: screen] };
        let content: *mut NSView = unsafe { msg_send![window, contentView] };
        if content.is_null() {
            return None;
        }
        let r: CGRect = unsafe { msg_send![content, convertRect: in_window, fromView: std::ptr::null_mut::<NSView>()] };
        Some(ViewportRect {
            x: r.origin.x as f32,
            y: r.origin.y as f32,
            width: r.size.width as f32,
            height: r.size.height as f32,
        })
    }
}
pub(crate) static MACOS_TEXT_AREA_OPS: MacosTextAreaOps = MacosTextAreaOps;

/// Build a focus-capable handle for a `text_input` (`NSTextField`) node.
pub(crate) fn make_text_input_handle(node: &MacosNode) -> TextInputHandle {
    TextInputHandle::new(Rc::new(node.clone()), &MACOS_TEXT_INPUT_OPS)
}

/// Build a focus-capable handle for a `text_area` (`NSTextView`) node.
pub(crate) fn make_text_area_handle(node: &MacosNode) -> TextAreaHandle {
    TextAreaHandle::new(Rc::new(node.clone()), &MACOS_TEXT_AREA_OPS)
}

// Regression test for the tooltip/popover "anchors to window top-left" bug.
//
// `ViewOps::rect` is the anchor rect the portal placement math reads (see
// `runtime_shared::primitives::portal`). Its contract is VIEWPORT/WINDOW-relative
// coordinates. Returning the PARENT-relative `view.frame` here makes a
// trigger nested below the window root report coordinates in its parent's
// space; placement treats those as window coordinates and pins every
// overlay to (0, 0) — the window's top-left.
//
// This guards that `rect()` returns the accumulated window-relative origin
// (matching `absolute_frame`), NOT the single parent-relative `frame`.
//
// Why a live-AppKit test rather than pure geometry (cf. `private_layer_hittest`,
// which extracts pure math): the conversion here IS one AppKit call
// (`convertRect:toView:`) with no Rust-side decomposition to unit-test — the
// view-tree walk and per-level flip handling live inside AppKit. The closest
// reachable coverage is to build a real nested view hierarchy in a window and
// assert the two coordinate spaces diverge as the contract requires.
#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use objc2::rc::Retained;
    use objc2_app_kit::{NSBackingStoreType, NSWindow, NSWindowStyleMask};
    use objc2_foundation::{CGPoint, CGSize, MainThreadMarker};

    use crate::imp::FlippedView;

    // All views are `FlippedView` (top-left origin, y-down) so window-relative
    // origins are a simple sum of parent-relative origins — matching the
    // `isFlipped` content view the host installs in production.
    fn flipped(mtm: MainThreadMarker, x: f64, y: f64, w: f64, h: f64) -> Retained<NSView> {
        let v = FlippedView::new(mtm);
        let frame = CGRect { origin: CGPoint { x, y }, size: CGSize { width: w, height: h } };
        let _: () = unsafe { msg_send![&v, setFrame: frame] };
        // Expose as the super type (`NSView`) the ops downcast against.
        Retained::into_super(v)
    }

    #[test]
    fn rect_is_window_relative_not_parent_relative() {
        // AppKit raises an Objective-C exception (→ SIGABRT, "Rust cannot catch
        // foreign exceptions") if you create an `NSWindow` / drive view geometry
        // off the main thread without a running `NSApplication`. `cargo test`
        // runs every case on a spawned worker thread, so this assertion can only
        // execute when the binary is invoked such that tests land on the main
        // thread. Skip otherwise rather than abort the whole test binary — the
        // same hard boundary documented in `private_layer_hittest.rs` (which is
        // why THAT module tests pure geometry instead). When this does run on
        // the main thread it is a true fail-before/pass-after guard for the
        // tooltip/popover "anchored to window top-left" regression.
        extern "C" {
            fn pthread_main_np() -> std::os::raw::c_int;
        }
        if unsafe { pthread_main_np() } == 0 {
            eprintln!(
                "skipping rect_is_window_relative_not_parent_relative: not on the \
                 main thread (AppKit geometry needs it; see comment)"
            );
            return;
        }

        // The offscreen geometry built here is self-contained (no run loop, no
        // other thread touches these views), so the unchecked marker is sound.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };

        // Window with a FLIPPED content view (matches the host chrome).
        let content_rect = CGRect {
            origin: CGPoint { x: 0.0, y: 0.0 },
            size: CGSize { width: 800.0, height: 600.0 },
        };
        let window: Retained<NSWindow> = unsafe {
            let alloc = mtm.alloc::<NSWindow>();
            NSWindow::initWithContentRect_styleMask_backing_defer(
                alloc,
                content_rect,
                NSWindowStyleMask::Borderless,
                NSBackingStoreType::NSBackingStoreBuffered,
                false,
            )
        };
        let content = flipped(mtm, 0.0, 0.0, 800.0, 600.0);
        window.setContentView(Some(&content));

        // child at (50, 60) in the content view; grandchild at (10, 20) within
        // the child. Grandchild's window origin is therefore (60, 80).
        let child = flipped(mtm, 50.0, 60.0, 200.0, 150.0);
        unsafe { content.addSubview(&child) };
        let grandchild = flipped(mtm, 10.0, 20.0, 80.0, 40.0);
        unsafe { child.addSubview(&grandchild) };

        let node = MacosNode::View(grandchild);
        let ops = MacosViewOps;

        // Parent-relative frame is unchanged: the grandchild's own (10, 20).
        let frame = ops.frame(&node).expect("frame in a mounted window");
        assert_eq!((frame.x, frame.y), (10.0, 20.0));

        // The fix: the anchor rect is WINDOW-relative — origins accumulate.
        let rect = ops.rect(&node);
        assert_eq!(
            (rect.x, rect.y),
            (60.0, 80.0),
            "rect() must be window-relative (50+10, 60+20); the bug returned \
             the parent-relative frame, pinning overlays to the window origin"
        );
        assert_eq!((rect.width, rect.height), (80.0, 40.0));

        // And it must agree with `absolute_frame`, the other window-space path
        // (drag-and-drop hit-testing) — they share one helper now.
        let abs = ops.absolute_frame(&node).expect("absolute_frame in a window");
        assert_eq!((rect.x, rect.y), (abs.x, abs.y));

        // Distinguishing assertion: for a nested trigger the window-relative
        // `rect()` must differ from the parent-relative `frame()`.
        assert_ne!((rect.x, rect.y), (frame.x, frame.y));

        // The robot's `get_absolute_frame` and the Inspector's element
        // highlight read `IntrospectionOps::absolute_frame`, whose trait
        // default is `None` (every element frame-less, nothing to highlight).
        // It must report the same window-space rect.
        let backend = crate::imp::MacosBackend::new(mtm);
        let via_caps = runtime_vocabulary::caps::IntrospectionOps::absolute_frame(&backend, &node)
            .expect("IntrospectionOps::absolute_frame in a window");
        assert_eq!((via_caps.x, via_caps.y, via_caps.width, via_caps.height), (60.0, 80.0, 80.0, 40.0));
    }
}
