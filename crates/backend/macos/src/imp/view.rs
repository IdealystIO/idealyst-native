//! [`FlippedView`] — `NSView` subclass that overrides `isFlipped`
//! to return `true`, giving us a top-left coordinate origin, AND
//! translates AppKit mouse events into the framework's `on_touch`
//! [`TouchHandler`] — the macOS analogue of iOS's `IdealystTouchView`.
//!
//! AppKit defaults to bottom-left origin (Y-up); Taffy emits frames
//! in top-left (Y-down). Resolving the mismatch at the view level
//! (one method override) instead of per-frame-write keeps the rest
//! of the backend identical to iOS / web / Android, all of which
//! already think in top-left.
//!
//! Every `create_view` / `create_pressable` / `create_link` returns
//! a `FlippedView`. AppKit-supplied leaves (NSTextField, NSButton,
//! NSSlider, NSSwitch, NSImageView) keep their default orientation
//! since their internal layout is opaque to us — the Taffy layout
//! pass sets their `frame` directly, computed in a flipped parent's
//! coordinate space.
//!
//! ## Mouse → `on_touch`
//!
//! `mouseDown:`/`mouseDragged:`/`mouseUp:` map to `TouchPhase::Began`/
//! `Moved`/`Ended` for the single mouse pointer. A handler is installed by
//! `InputOps::install_touch_handler`; views without one let the event bubble up
//! the responder chain (so a click on a child without a handler still reaches a
//! parent that has one — exactly like iOS's `touchesBegan` super-call). macOS
//! points equal dp (no density scaling, unlike Android), and `isFlipped`
//! already makes `convertPoint:fromView:nil` return top-left coords matching
//! Taffy frames / the canvas Scene.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{declare_class, msg_send, msg_send_id, mutability, ClassType, DeclaredClass};
use objc2_app_kit::{
    NSColor, NSCursor, NSEvent, NSSecureTextField, NSSecureTextFieldCell, NSText, NSTextAlignment, NSTextInputClient,
    NSTextField, NSTextFieldCell,
    NSTextView, NSTrackingArea, NSTrackingAreaOptions, NSView,
};
use objc2_foundation::{CGFloat, CGPoint, CGRect, CGSize, MainThreadMarker, NSString};
use std::cell::Cell as StdCell;
use std::cell::RefCell as StdRefCell;

use runtime_shared::primitives::text_input::{BlurHandler, BlurOutcome};
use runtime_shared::{
    set_pointer_button, set_pointer_modifiers, DroppedFile, FileDropEvent, FileDropHandler, FileDropPhase, HoverHandler,
    PointerButton, PointerModifiers, StateBits, TouchEvent, TouchHandler, TouchId, TouchPhase, TouchPoint,
    WheelEvent, WheelHandler, WheelKind,
};

/// `NSDragOperationNone` — reject the drag (cursor shows the no-drop badge).
const NS_DRAG_OPERATION_NONE: usize = 0;
/// `NSDragOperationCopy` — accept the drag as a copy (the file-drop intent).
const NS_DRAG_OPERATION_COPY: usize = 1;
/// The modern file-URL pasteboard UTI (`NSPasteboardTypeFileURL`). We register
/// for it and read `NSURL`s back on drop.
const NS_PASTEBOARD_TYPE_FILE_URL: &str = "public.file-url";

/// Stable id for the single mouse pointer (macOS has no multitouch here).
const MOUSE_TOUCH_ID: u64 = 1;

/// Who takes part in the current primary mouse press: the view that owns it
/// (consumed or claimed its `Began`) and the observers below it
/// (`TouchResponse::observe`, see `runtime_shared::touch`).
///
/// AppKit already routes the press deepest-first: the drag and the release
/// go to the hit view and climb the responder chain through `super`, so an
/// observer (always below the owner) hears each event before the owner and
/// passes it on by returning unhandled. This record is what the walk cannot
/// give: when an observer consumes a drag or the release it takes the press
/// over, and the owner above it and the other observers must hear
/// `Cancelled` instead — the deeper observers already passed the event up,
/// so they are out of the chain's reach.
///
/// `down` holds the press's `mouseDown:` event: AppKit hands the same
/// `NSEvent` up the chain, so a `Began` carrying another event is a new
/// press and the old record (a release that never arrived) is dropped.
/// Holding the event keeps its address from being reused by the next one.
struct MousePress {
    down: Retained<NSEvent>,
    owner: Option<Retained<FlippedView>>,
    observers: Vec<Retained<FlippedView>>,
}

thread_local! {
    static MOUSE_PRESS: StdRefCell<Option<MousePress>> = const { StdRefCell::new(None) };
}

/// `NSEvent.buttonNumber` → [`PointerButton`]. AppKit numbers the left
/// button 0, right 1, middle 2, then extra buttons upward — so this is
/// only reached for `otherMouseDown:` in practice, but maps every value
/// so the classification is total. Pure, host-testable.
pub(crate) fn button_from_number(n: isize) -> PointerButton {
    match n {
        0 => PointerButton::Primary,
        1 => PointerButton::Secondary,
        2 => PointerButton::Middle,
        other => PointerButton::Other(other.clamp(0, u16::MAX as isize) as u16),
    }
}

/// Which AppKit gesture event `dispatch_wheel` is translating into the
/// framework's unified [`WheelEvent`] desktop channel.
#[derive(Clone, Copy)]
enum WheelSrc {
    /// `magnifyWithEvent:` — trackpad pinch → [`WheelKind::Zoom`].
    Zoom,
    /// `rotateWithEvent:` — trackpad two-finger rotation → [`WheelKind::Rotate`].
    Rotate,
    /// `scrollWheel:` — trackpad scroll / mouse wheel → [`WheelKind::Scroll`].
    Scroll,
}

pub struct FlippedViewIvars {
    /// Installed by `InputOps::install_touch_handler`; `None` for the many
    /// views (containers, layout wrappers, native-control hosts) that carry
    /// no `on_touch`. `RefCell<Option<_>>` so it can be set after creation.
    handler: RefCell<Option<TouchHandler>>,
    /// Installed by `InputOps::install_wheel_handler`; `None` for views with no
    /// `on_wheel`. Drives the desktop zoom/scroll channel: `magnify:` →
    /// `WheelKind::Zoom`, `scrollWheel:` → `WheelKind::Scroll`.
    wheel_handler: RefCell<Option<WheelHandler>>,
    /// True between a `mouseDown` we accepted (handler consumed/claimed) and
    /// the matching `mouseUp`, so drag/up events only dispatch for a gesture we
    /// actually started — mirrors iOS's `active_touches` gate.
    active: Cell<bool>,
    /// True between a primary `mouseDown` this view's handler answered with
    /// `TouchResponse::observe` (and did not consume) and the press's end: the
    /// view hears the drag and the release before the owner above it, and
    /// takes the press over by consuming one of them. See [`MOUSE_PRESS`].
    observing: Cell<bool>,
    /// The hover cursor for this view, mapped from `StyleRules::cursor`.
    /// `None` = no custom cursor (the OS default arrow). Installed as a
    /// cursor rect over the view's bounds in `resetCursorRects`; AppKit
    /// rebuilds those rects when we invalidate or the geometry changes.
    cursor: RefCell<Option<Retained<NSCursor>>>,
    /// Interaction-state setter installed by `StyleOps::attach_states` for
    /// nodes whose stylesheet declares `hovered`/`pressed` overlays. `None`
    /// for the many non-interactive views. We call it with
    /// `(StateBits::HOVERED, on)` from the tracking area's enter/exit and
    /// `(StateBits::PRESSED, on)` from mouseDown/Up; the framework
    /// re-resolves + re-applies the node's style.
    state_setter: RefCell<Option<Rc<dyn Fn(StateBits, bool)>>>,
    /// Installed by `InputOps::install_hover_handler` for views with an
    /// `on_hover`. Fired `true` on `mouseEntered:`, `false` on
    /// `mouseExited:` — the macOS counterpart of web's
    /// `pointerenter`/`pointerleave`. `None` for views with no `on_hover`.
    hover_handler: RefCell<Option<HoverHandler>>,
    /// Installed by `InputOps::install_focus_handler` for a view / pressable
    /// with an `on_focus`. Fired by [`report_focus_within`] when keyboard
    /// focus lands on this view or a descendant (`true`) or leaves it
    /// (`false`) — the macOS counterpart of web's `focusin`/`focusout`.
    focus_within_handler: RefCell<Option<runtime_shared::FocusWithinHandler>>,
    /// The live hover-tracking area, retained so `updateTrackingAreas` can
    /// remove the stale one before installing a fresh one. `None` until a
    /// `state_setter` OR `hover_handler` is attached (only views that need
    /// hover — for styling or for `on_hover` — track it).
    tracking_area: RefCell<Option<Retained<NSTrackingArea>>>,
    /// Installed by `InputOps::install_file_drop_handler` for views with an
    /// `on_file_drop`. Fired across an OS file drag's lifecycle
    /// (`draggingEntered:` → `Entered`, `draggingExited:` → `Exited`,
    /// `performDragOperation:` → `Dropped`) — the macOS counterpart of web's
    /// `dragenter`/`dragleave`/`drop`. `None` for views with no `on_file_drop`.
    file_drop_handler: RefCell<Option<FileDropHandler>>,
    /// Keyboard-activation closure for an interactive host (`pressable` / `link`).
    /// `Some` marks this view as a key-view-loop participant: it accepts first
    /// responder, joins the Tab ring under Full Keyboard Access (exactly like an
    /// `NSButton`), draws a focus ring while focused, and fires this closure on
    /// Space/Return. `None` for the many non-interactive layout `view`s, which
    /// stay Tab-transparent (a bare container must not be a tab stop). Mirrors
    /// the `on_touch` click so keyboard and mouse converge on the same handler.
    activate: RefCell<Option<Rc<dyn Fn()>>>,
    /// `set_disabled` on an interactive host. While `true` the view leaves
    /// the key-view loop — it neither accepts first responder nor reports
    /// `canBecomeKeyView` — exactly like a disabled `NSButton`. Without it a
    /// disabled pressable (Button, Switch, Select trigger) stayed a Tab stop
    /// whose Space/Return did nothing (the framework's press block held, the
    /// focusability did not).
    disabled: Cell<bool>,
    /// Explicit `StyleRules::pointer_events`, mapped by `apply_style`.
    /// `None` = unset (default hit-testing). `Some(None)` makes this view's
    /// subtree hit-transparent — the always-mounted AppShell scrim / overlay
    /// click-through pattern — with `Some(Auto)` descendants opting back in
    /// (verdict shared with iOS via
    /// `backend_apple_core::pointer_events_policy`). AppKit has no native
    /// equivalent (`NSView` has no `userInteractionEnabled`), so the
    /// `hitTest:` override consults this directly.
    pointer_events: Cell<Option<runtime_shared::PointerEvents>>,
    /// `InputOps::mark_preserves_focus` flag. When set on this view (or any
    /// ancestor — `mouse_down` walks the superview chain via
    /// [`subtree_preserves_focus`]), a press inside the subtree skips the
    /// blur-on-outside-click first-responder resign, so e.g. clicking an
    /// option row in a combobox's anchored menu doesn't blur the input the
    /// menu belongs to. The macOS half of web's canceled-`pointerdown`
    /// focus preservation.
    preserves_focus: Cell<bool>,
    /// A reactive anchor (`Host::create_anchor`): `display: contents` in
    /// layout (`LayoutTree::new_contents_node`) and, here, in hit-testing.
    /// The view's own frame is the ancestor's box, which is not where its
    /// children necessarily are, so `hitTest:` ignores it: try each
    /// subview, never answer with this view. `pointer_events: None` is the
    /// wrong tool — it makes the whole SUBTREE transparent unless a
    /// descendant opts back in, and an anchor's children never do. Its
    /// parent folds its children into the parent's own z-ordered walk
    /// (`hit_candidates`), and its layer is a `CATransformLayer`
    /// (`makeBackingLayer`), so `z_index` on its children stacks against
    /// its siblings exactly as web stacks a `display: contents` node's.
    layout_transparent: Cell<bool>,
    /// The view's role reads as one element, so with no label it is named by
    /// what it holds. Written by `a11y::apply`.
    named_by_content: Cell<bool>,
    /// The accessible name when the author gave none and nothing in the view
    /// has one: a `link`'s route or URL. `None` on every other view.
    fallback_name: RefCell<Option<String>>,
    /// `view(focusable = …)` and its key, text and own-focus handlers
    /// (`imp::focus_view`). Defaults on every view that never sets them.
    focus_keys: super::focus_view::FocusKeys,
}

declare_class!(
    pub struct FlippedView;

    unsafe impl ClassType for FlippedView {
        type Super = NSView;
        type Mutability = mutability::MainThreadOnly;
        const NAME: &'static str = "IdealystFlippedView";
    }

    impl DeclaredClass for FlippedView {
        type Ivars = FlippedViewIvars;
    }

    unsafe impl FlippedView {
        #[method(isFlipped)]
        fn is_flipped(&self) -> bool {
            true
        }

        // A reactive anchor is `display: contents` for paint as well: its
        // backing layer is a `CATransformLayer`, which does not flatten its
        // sublayers, so its children are depth-sorted by `zPosition`
        // together with the anchor's own siblings, ties in tree order —
        // how web stacks a `display: contents` node's children among its
        // parent's. A plain layer would sort them only among themselves, so
        // a `z_index` on an anchor's child could never rise above the
        // anchor's later sibling. AppKit asks for the layer when the view
        // first becomes layer-backed, which is after `create_anchor` set
        // the flag (it is set straight after `new`, before any insert).
        // The anchor never takes a style, so the transform layer's inert
        // background/border properties are never set.
        #[method_id(makeBackingLayer)]
        fn make_backing_layer(&self) -> Retained<objc2::runtime::NSObject> {
            if self.ivars().layout_transparent.get() {
                unsafe { msg_send_id![objc2::class!(CATransformLayer), layer] }
            } else {
                unsafe { msg_send_id![super(self), makeBackingLayer] }
            }
        }

        // Register the FIRST click even when the window isn't key, so a tap on
        // the canvas/toolbar acts immediately (matches mobile tap behavior).
        #[method(acceptsFirstMouse:)]
        fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> bool {
            true
        }

        // Make a view moved by a layer transform (translate, scale, rotation;
        // static, animated or presence) clickable where it paints. AppKit
        // hit-tests by frame and ignores the CALayer transform, so a kanban
        // card laid out purely by translate would draw in place but keep its
        // click target at its untransformed frame origin — web/iOS hit-test
        // the transform, so without this the platforms diverge (CLAUDE.md §7).
        // The incoming point goes back through this view's transform, then
        // the default frame-based hitTest resolves it. Composes through
        // nesting: each transformed ancestor undoes its own. The point is
        // unchanged for the common untransformed view. The whole matrix, not
        // its translate: the pivot puts a (w, h) translate in the matrix of a
        // view turned 180° in place.
        #[method_id(hitTest:)]
        fn hit_test(&self, point: CGPoint) -> Option<Retained<NSView>> {
            if self.ivars().layout_transparent.get() {
                // `point` is in the SUPERVIEW's space (AppKit's `hitTest:`
                // contract); a subview's `hitTest:` expects OUR space. No
                // superview yet (mid-attach) → already local. Topmost-
                // painted subview first; no frame check on self (see
                // `layout_transparent`).
                let this: &NSView = self;
                let superview: *mut NSView = unsafe { msg_send![this, superview] };
                let local: CGPoint = if superview.is_null() {
                    point
                } else {
                    unsafe { msg_send![this, convertPoint: point, fromView: superview] }
                };
                walk_subviews_topmost_first(this, local)
            } else {
                // `None`: collapsed to nothing by `scale: 0`, hit by nothing.
                let adjusted = crate::imp::animated::unpainted_point(self, point);
                // AppKit's default walk, reordered by sibling `z_index`
                // when any subview is raised (`z_ordered_hit_test`).
                let result: Option<Retained<NSView>> =
                    adjusted.and_then(|p| match z_ordered_hit_test(self, p) {
                        Some(resolved) => resolved,
                        None => unsafe { msg_send_id![super(self), hitTest: p] },
                    });
                // A child standing out of this view's box (a tab hung off a
                // card's edge, an absolute box placed by its containing
                // block) takes clicks where it paints, as on web.
                let result = result.or_else(|| adjusted.and_then(|p| overflow_hit_test(self, p)));
                // `pointer-events: none` — this subtree is hit-transparent
                // (return nil so AppKit resolves whatever renders behind it),
                // EXCEPT descendants that explicitly re-enable with `Auto`.
                // The verdict is shared with iOS (Rule #7); see
                // `backend_apple_core::pointer_events_policy` for the CSS
                // semantics being modeled. Without this, an always-mounted
                // full-window scrim styled inert via `PointerEvents::None`
                // (idea-ui-nav's AppShell) captured EVERY mouse click on
                // macOS — content links dead while robot (handler-level)
                // clicks kept working.
                // Single tail expression (no early `return`): `declare_class!`
                // wraps `#[method_id]` bodies, so the branching lives in a
                // closure.
                if matches!(
                    self.ivars().pointer_events.get(),
                    Some(runtime_shared::PointerEvents::None)
                ) {
                    result.and_then(|result| {
                        let self_view: &NSView = self;
                        if std::ptr::eq(&*result as *const NSView, self_view as *const NSView) {
                            return None;
                        }
                        // Walk hit → … → (excluding) self, collecting each
                        // framework host's explicit pointer_events for the
                        // shared nearest-explicit-wins verdict.
                        let mut chain: Vec<Option<runtime_shared::PointerEvents>> = Vec::new();
                        let mut cur: Option<Retained<NSView>> = Some(result.clone());
                        while let Some(v) = cur {
                            if std::ptr::eq(&*v as *const NSView, self_view as *const NSView) {
                                break;
                            }
                            let is_host: bool = unsafe {
                                msg_send![&*v, isKindOfClass: objc2::class!(IdealystFlippedView)]
                            };
                            chain.push(if is_host {
                                let fv =
                                    unsafe { &*(&*v as *const NSView as *const FlippedView) };
                                fv.ivars().pointer_events.get()
                            } else {
                                None
                            });
                            cur = unsafe { msg_send_id![&*v, superview] };
                        }
                        if backend_apple_core::pointer_events_policy::none_hit_stands(false, &chain)
                        {
                            Some(result)
                        } else {
                            None
                        }
                    })
                } else {
                    result
                }
            }
        }

        #[method(mouseDown:)]
        fn mouse_down(&self, event: &NSEvent) {
            // macOS Ctrl-click is the system "secondary click". It can be
            // delivered as a left `mouseDown:` carrying the Control modifier while
            // the matching release arrives as `rightMouseUp:` (which we don't
            // observe) — so a touch begun here would never get its `Ended`, leaving
            // a dragged element stuck to the cursor. Deliver it exactly like
            // `rightMouseDown:` below: a Secondary `Began` only (never enters the
            // accepted/drag state), then super if unconsumed so AppKit can still
            // show a context menu. Web folds Chrome/Firefox's `button 0 + ctrlKey`
            // into Secondary the same way (`primitives/touch.rs`).
            const FLAG_CONTROL: usize = 1 << 18;
            let flags: usize = unsafe { msg_send![event, modifierFlags] };
            if flags & FLAG_CONTROL != 0 {
                if !self.dispatch_mouse(event, TouchPhase::Began, PointerButton::Secondary) {
                    let _: () = unsafe { msg_send![super(self), mouseDown: event] };
                }
                return;
            }
            // Blur any active text-field editing when the user presses a
            // non-text view. AppKit only ends field editing when focus moves
            // to another key view — clicking empty background leaves the field
            // first responder with its focus ring stuck on. If the window's
            // current first responder is a field editor (an NSText subclass),
            // hand first responder back to the window so the field resigns and
            // its `controlTextDidEndEditing:` fires → StateBits::FOCUSED clears.
            // The macOS analogue of web's blur-on-outside-click.
            // A focusable view (or one inside it, whose unhandled press
            // reaches it up the responder chain) takes focus on a press,
            // which also ends any field editing. Otherwise:
            if !super::focus_view::press_focuses(self) { unsafe {
                let window: *mut AnyObject = msg_send![self, window];
                if !window.is_null() {
                    let fr: *mut AnyObject = msg_send![window, firstResponder];
                    if !fr.is_null()
                        && msg_send![fr, isKindOfClass: objc2::class!(NSText)]
                        // A press inside a focus-preserving subtree (a
                        // combobox's anchored option menu, an input's
                        // chevron/clear adornment) must leave the field
                        // editor alone — resigning here would close-on-blur
                        // the surface before its own click lands. The macOS
                        // half of web's canceled-`pointerdown` focus
                        // preservation (`InputOps::mark_preserves_focus`).
                        && !subtree_preserves_focus(self)
                    {
                        // `fr` is the shared field editor; its delegate is the
                        // NSTextField being edited. Consult that field's
                        // cancelable-blur handler — a `Keep` veto leaves focus
                        // (and the ring) intact, matching iOS/web.
                        let field: *mut AnyObject = msg_send![fr, delegate];
                        let allows = field.is_null()
                            || text_field_blur_allows(&*(field as *const NSView));
                        if allows {
                            // `makeFirstResponder:` returns BOOL — must be typed
                            // as such or objc2 aborts on the return-type mismatch.
                            let _: bool = msg_send![window, makeFirstResponder: window];
                        }
                    }
                }
            } }
            // Pressed-state feedback (no-op for views without a state setter).
            // Independent of touch dispatch so a styled button dims on press
            // whether or not it also carries an `on_touch` handler.
            self.flip_state(StateBits::PRESSED, true);
            if !self.dispatch_mouse(event, TouchPhase::Began, PointerButton::Primary) {
                let _: () = unsafe { msg_send![super(self), mouseDown: event] };
            }
        }

        // Right button → a Secondary `Began`. AppKit never routes the right
        // button through `mouseDown:`, so without this override an `on_touch`
        // handler on macOS could not see a secondary press at all — a
        // right-click on an overlay's Dismiss backdrop would do nothing, where
        // web dismisses. Began-only per the `PointerButton`
        // contract; super (context menu / next responder) when unconsumed.
        #[method(rightMouseDown:)]
        fn right_mouse_down(&self, event: &NSEvent) {
            if !self.dispatch_mouse(event, TouchPhase::Began, PointerButton::Secondary) {
                let _: () = unsafe { msg_send![super(self), rightMouseDown: event] };
            }
        }

        // Middle / extra buttons → `Middle` / `Other(n)` `Began`, same shape.
        #[method(otherMouseDown:)]
        fn other_mouse_down(&self, event: &NSEvent) {
            let n: isize = unsafe { msg_send![event, buttonNumber] };
            if !self.dispatch_mouse(event, TouchPhase::Began, button_from_number(n)) {
                let _: () = unsafe { msg_send![super(self), otherMouseDown: event] };
            }
        }

        #[method(mouseDragged:)]
        fn mouse_dragged(&self, event: &NSEvent) {
            if !self.dispatch_mouse(event, TouchPhase::Moved, PointerButton::Primary) {
                let _: () = unsafe { msg_send![super(self), mouseDragged: event] };
            }
        }

        // Unpressed motion inside the tracking area (opted in per-view via
        // `NSTrackingMouseMoved` above) → `TouchPhase::Hovered`, the presence
        // channel (live cursor broadcast). Never part of a gesture.
        #[method(mouseMoved:)]
        fn mouse_moved(&self, event: &NSEvent) {
            if !self.dispatch_mouse(event, TouchPhase::Hovered, PointerButton::Primary) {
                let _: () = unsafe { msg_send![super(self), mouseMoved: event] };
            }
        }

        #[method(mouseUp:)]
        fn mouse_up(&self, event: &NSEvent) {
            self.flip_state(StateBits::PRESSED, false);
            if !self.dispatch_mouse(event, TouchPhase::Ended, PointerButton::Primary) {
                let _: () = unsafe { msg_send![super(self), mouseUp: event] };
            }
        }

        // Trackpad pinch → zoom. AppKit delivers `magnify:` with an
        // incremental `magnification` fraction (e.g. +0.02 per frame as the
        // fingers spread). We translate it to a normalized `WheelEvent` of
        // `WheelKind::Zoom`. Bubble to super when unhandled so a parent
        // magnifiable view still works.
        #[method(magnifyWithEvent:)]
        fn magnify_with_event(&self, event: &NSEvent) {
            if !self.dispatch_wheel(event, WheelSrc::Zoom) {
                let _: () = unsafe { msg_send![super(self), magnifyWithEvent: event] };
            }
        }

        // Trackpad two-finger rotation → `WheelKind::Rotate` — the desktop
        // counterpart of the `rotate` touch recognizer (which can't fire here:
        // macOS maps a single mouse pointer, never two fingers). AppKit's
        // `rotateWithEvent:` carries `NSEvent.rotation`, the incremental angle
        // in degrees. Bubble to super when unhandled.
        #[method(rotateWithEvent:)]
        fn rotate_with_event(&self, event: &NSEvent) {
            if !self.dispatch_wheel(event, WheelSrc::Rotate) {
                let _: () = unsafe { msg_send![super(self), rotateWithEvent: event] };
            }
        }

        // Two-finger trackpad scroll or mouse wheel → `WheelKind::Scroll`.
        #[method(scrollWheel:)]
        fn scroll_wheel(&self, event: &NSEvent) {
            if !self.dispatch_wheel(event, WheelSrc::Scroll) {
                let _: () = unsafe { msg_send![super(self), scrollWheel: event] };
            }
        }

        // Hover enter/exit, delivered via the tracking area installed in
        // `updateTrackingAreas`. Drives the `HOVERED` style state so a button
        // dims on hover on macOS, matching web's `:hover`.
        #[method(mouseEntered:)]
        fn mouse_entered(&self, _event: &NSEvent) {
            self.flip_state(StateBits::HOVERED, true);
            if let Some(h) = self.ivars().hover_handler.borrow().as_ref() {
                h(true);
            }
        }

        #[method(mouseExited:)]
        fn mouse_exited(&self, _event: &NSEvent) {
            self.flip_state(StateBits::HOVERED, false);
            if let Some(h) = self.ivars().hover_handler.borrow().as_ref() {
                h(false);
            }
        }

        // --- OS file drag-and-drop (NSDraggingDestination) -------------------
        // Installed lazily: a view only registers for dragged types (in
        // `set_file_drop_handler`) once it carries an `on_file_drop`, so these
        // fire only on drop-zone views. `draggingEntered:` / `draggingUpdated:`
        // map to `Entered` (like web's `dragenter`/`dragover`), returning a
        // Copy operation only when the handler accepts. `performDragOperation:`
        // reads the file URLs and delivers `Dropped`.

        #[method(draggingEntered:)]
        fn dragging_entered(&self, sender: &AnyObject) -> usize {
            self.dispatch_file_drag_entered(sender)
        }

        #[method(draggingUpdated:)]
        fn dragging_updated(&self, sender: &AnyObject) -> usize {
            // Re-fire `Entered` as the pointer moves within the zone — mirrors
            // web firing `dragover` continuously — and keep the accept decision
            // live. The handler is cheap (it toggles a signal).
            self.dispatch_file_drag_entered(sender)
        }

        #[method(draggingExited:)]
        fn dragging_exited(&self, _sender: &AnyObject) {
            let handler = match self.ivars().file_drop_handler.borrow().as_ref() {
                Some(h) => h.clone(),
                None => return,
            };
            let ev = FileDropEvent {
                phase: FileDropPhase::Exited,
                position: TouchPoint::new(0.0, 0.0),
            };
            let _ = (handler)(&ev);
        }

        #[method(prepareForDragOperation:)]
        fn prepare_for_drag_operation(&self, _sender: &AnyObject) -> bool {
            // We accepted in `draggingEntered:`; proceed to `performDragOperation:`.
            self.ivars().file_drop_handler.borrow().is_some()
        }

        #[method(performDragOperation:)]
        fn perform_drag_operation(&self, sender: &AnyObject) -> bool {
            // Single tail expression (no early `return`): a `#[method] -> bool`
            // only converts the tail bool → ObjC `Bool` (see `can_become_key_view`).
            let handler = self.ivars().file_drop_handler.borrow().clone();
            match handler {
                Some(h) => {
                    let files = collect_dropped_files(sender);
                    let ev = FileDropEvent {
                        phase: FileDropPhase::Dropped(files),
                        position: self.drag_local_position(sender),
                    };
                    let _ = (h)(&ev);
                    true
                }
                None => false,
            }
        }

        // AppKit calls this when the view enters a window and on every
        // geometry change. We (re)build the hover tracking area here so it
        // always matches the current bounds. Only interactive views (those
        // with a `state_setter`) get one; everything else tracks nothing.
        #[method(updateTrackingAreas)]
        fn update_tracking_areas(&self) {
            let _: () = unsafe { msg_send![super(self), updateTrackingAreas] };
            if let Some(old) = self.ivars().tracking_area.borrow_mut().take() {
                let _: () = unsafe { msg_send![self, removeTrackingArea: &*old] };
            }
            // Debug A/B knob: `IDEALYST_MAC_NO_HOVER_TRACKING=1` installs NO
            // tracking areas at all, to test whether per-view hover tracking
            // (recomputed by AppKit on every scroll frame) is the scroll cost.
            #[cfg(debug_assertions)]
            if crate::imp::dev_no_hover_tracking() {
                return;
            }
            // Track hover when the view needs it for styling
            // (`state_setter`), an `on_hover` handler, or an `on_touch`
            // handler (which receives unpressed motion as
            // `TouchPhase::Hovered`). Skip the area entirely for the many
            // views that need none of them.
            let wants_hover_moves = self.ivars().handler.borrow().is_some();
            if self.ivars().state_setter.borrow().is_none()
                && self.ivars().hover_handler.borrow().is_none()
                && !wants_hover_moves
            {
                return;
            }
            // `InVisibleRect` makes AppKit auto-size the area to the view's
            // visible rect (the passed rect is ignored and it stays correct
            // across resizes/scrolls); `ActiveInActiveApp` tracks while our
            // app is frontmost; `MouseEnteredAndExited` delivers the two
            // methods above. Owner is `self`, so they route here.
            // `MouseMoved` (only for views with a touch handler — it's the
            // chatty one) delivers `mouseMoved:` → `TouchPhase::Hovered`.
            let mut opts = NSTrackingAreaOptions::NSTrackingMouseEnteredAndExited
                | NSTrackingAreaOptions::NSTrackingActiveInActiveApp
                | NSTrackingAreaOptions::NSTrackingInVisibleRect;
            if wants_hover_moves {
                opts |= NSTrackingAreaOptions::NSTrackingMouseMoved;
            }
            let mtm = MainThreadMarker::from(self);
            let area: Retained<NSTrackingArea> = unsafe {
                msg_send_id![
                    mtm.alloc::<NSTrackingArea>(),
                    initWithRect: CGRect::ZERO,
                    options: opts,
                    owner: self,
                    userInfo: std::ptr::null::<objc2::runtime::AnyObject>(),
                ]
            };
            let _: () = unsafe { msg_send![self, addTrackingArea: &*area] };
            *self.ivars().tracking_area.borrow_mut() = Some(area);
        }

        // AppKit calls this to (re)build the view's cursor rects whenever the
        // window's cursor rects are invalidated — on geometry changes and on
        // our explicit `invalidateCursorRectsForView:` in `set_cursor`. We
        // install a single rect over the whole bounds carrying the styled
        // cursor; with no styled cursor we add nothing, so the view shows the
        // OS default. Reading `self.bounds` here (not at set time) keeps the
        // rect correct across resizes.
        #[method(resetCursorRects)]
        fn reset_cursor_rects(&self) {
            if let Some(cursor) = self.ivars().cursor.borrow().as_ref() {
                let bounds: CGRect = unsafe { msg_send![self, bounds] };
                let _: () = unsafe { msg_send![self, addCursorRect: bounds, cursor: &**cursor] };
            }
        }

        // --- Keyboard focus (Tab traversal) for interactive hosts ------------
        // A bare layout `view` carries no `activate` and stays Tab-transparent.
        // A `pressable` / `link` opts in (see `set_activate`) so it behaves like
        // an `NSButton`: reachable in the window's key-view loop, focus-ringed
        // while focused, and activated by Space/Return. The framework's tap
        // handler already covers mouse; this closes the keyboard half so Tab
        // navigation reaches every control (Rule #7 parity with web's
        // `<div role=button tabindex=0>`).

        // Only interactive hosts accept first responder — a layout container
        // must never steal focus or become a tab stop.
        #[method(acceptsFirstResponder)]
        fn accepts_first_responder(&self) -> bool {
            self.is_keyboard_interactive() || self.focus_keys().is_focusable()
        }

        // Join the Tab ring with the SAME Full-Keyboard-Access gating `NSButton`
        // uses: a non-text control is a tab stop only when the user enabled Full
        // Keyboard Access. Text fields (NSTextField) ignore this and always tab
        // via their own logic — so the reported Field→Field case works
        // unconditionally, while buttons follow the platform convention.
        #[method(canBecomeKeyView)]
        fn can_become_key_view(&self) -> bool {
            // Single tail expression (no early `return`): a `#[method] -> bool`
            // only converts the tail bool→ObjC `Bool`, so an early `return false`
            // would type-mismatch.
            // A focusable view is a tab stop the way a text field is, not
            // gated on Full Keyboard Access.
            self.focus_keys().is_focusable()
                || self.is_keyboard_interactive()
                && unsafe {
                    let app: *mut AnyObject =
                        msg_send![objc2::class!(NSApplication), sharedApplication];
                    !app.is_null() && {
                        let enabled: bool = msg_send![app, isFullKeyboardAccessEnabled];
                        enabled
                    }
                }
        }

        // First-responder transitions ARE the focus events for a keyboard-
        // interactive host (pressable / link). Drive `StateBits::FOCUSED` so a
        // `state focused` style variant (the indigo border) resolves — the
        // cross-platform focus indicator that replaces AppKit's native ring
        // (None'd in `set_activate`). Mirrors the NSTextView host's
        // become/resignFirstResponder wiring.
        #[method(becomeFirstResponder)]
        fn become_first_responder(&self) -> bool {
            // A disabled host refuses programmatic focus too:
            // `makeFirstResponder:` asks this, not `acceptsFirstResponder`.
            // Gated on `disabled` alone (not on being interactive) so a plain
            // layout view still takes first responder when code hands it
            // focus deliberately.
            let ok: bool = !self.ivars().disabled.get()
                && unsafe { msg_send![super(self), becomeFirstResponder] };
            // A CLICK still makes the control first responder (so keyboard
            // activation and Tab continue from it, as before), but it must
            // not light the focus ring: `StateBits::FOCUSED` is the
            // `:focus-visible` rule on every backend, and a ring that lit on
            // every click read as a stuck "selected" state on buttons and
            // switches. Tab / programmatic focus arrive on a non-mouse event
            // and still show it.
            if ok {
                // Same `:focus-visible` rule for `on_focus`: a click-focused
                // control reports `false` (deduped by the vocabulary), so a
                // focus-driven HoverCard does not open on every click.
                let keyboard = !current_event_is_pointer_press();
                if keyboard {
                    self.fire_focus_state(true);
                }
                report_focus_within(self, keyboard);
                // Own focus counts a press too (`on_focus_change`).
                super::focus_view::report_own_focus(self, true);
            }
            ok
        }
        #[method(resignFirstResponder)]
        fn resign_first_responder(&self) -> bool {
            let ok: bool = unsafe { msg_send![super(self), resignFirstResponder] };
            if ok {
                self.fire_focus_state(false);
                report_focus_within(self, false);
                super::focus_view::report_own_focus(self, false);
            }
            ok
        }

        // Fill the focus-ring mask with our bounds so AppKit strokes an exterior
        // ring around the control while it's first responder. A rectangular mask
        // is a safe, always-visible default (rounded corners would need the
        // layer path; the ring sits just outside the box either way).
        #[method(drawFocusRingMask)]
        fn draw_focus_ring_mask(&self) {
            let bounds: CGRect = unsafe { msg_send![self, bounds] };
            unsafe {
                let path: *mut AnyObject =
                    msg_send![objc2::class!(NSBezierPath), bezierPathWithRect: bounds];
                let _: () = msg_send![path, fill];
            }
        }
        #[method(focusRingMaskBounds)]
        fn focus_ring_mask_bounds(&self) -> CGRect {
            unsafe { msg_send![self, bounds] }
        }

        // Space (keyCode 49) / Return (36) activate the focused control, matching
        // `NSButton` and web's Enter/Space on a `role=button`. Any other key
        // defers to the responder chain so Tab still reaches the window's
        // key-view navigation.
        #[method(keyDown:)]
        fn key_down(&self, event: &NSEvent) {
            // A focusable view with `on_text`: the input method gets the key
            // (`focus_view::interpret_key`). Its handlers already ran in the
            // key monitor.
            if super::focus_view::interpret_key(self, event as *const NSEvent as *mut AnyObject) {
                return;
            }
            const KEY_SPACE: u16 = 49;
            const KEY_RETURN: u16 = 36;
            let key_code: u16 = unsafe { msg_send![event, keyCode] };
            if key_code == KEY_SPACE || key_code == KEY_RETURN {
                // Clone the Rc out before firing so a re-entrant handler can
                // freely touch `activate` without a RefCell double-borrow.
                let cb = self.ivars().activate.borrow().clone();
                if let Some(cb) = cb {
                    cb();
                    return;
                }
            }
            let _: () = unsafe { msg_send![super(self), keyDown: event] };
        }

        // VoiceOver / AX `AXPress` on a `pressable` / `link`: fire the same
        // activation closure as Space/Return, once. A plain `NSView` answers
        // `NO` here and synthesizes no click, so without this an AT press on a
        // pressable would do nothing. Views without an activation closure
        // keep AppKit's answer.
        #[method(accessibilityPerformPress)]
        // Single tail expression: `declare_class!` wraps the body, so an
        // early `return` mistypes.
        fn accessibility_perform_press(&self) -> bool {
            self.fire_activate()
                || unsafe { msg_send![super(self), accessibilityPerformPress] }
        }

        // A control the author didn't label takes its name from what it holds
        // (`a11y::content_name`). Computed when AppKit asks, so a changed
        // text renames it.
        #[method_id(accessibilityLabel)]
        fn accessibility_label(&self) -> Option<Retained<NSString>> {
            let own: Option<Retained<NSString>> = unsafe { msg_send_id![super(self), accessibilityLabel] };
            backend_apple_core::crash::abort_on_panic("FlippedView::accessibilityLabel", || self.name_or(own))
        }

        // Attach notification for `ViewHandle::focus` before attach (see
        // `pending_focus`).
        #[method(viewDidMoveToWindow)]
        fn view_did_move_to_window(&self) {
            let _: () = unsafe { msg_send![super(self), viewDidMoveToWindow] };
            crate::imp::pending_focus::view_moved_to_window(self);
        }

        // Only a focusable view with `on_text` is a text client: every other
        // view answers nil, so taking first responder (a pressable, a
        // keys-only view) never activates an input method.
        #[method(inputContext)]
        fn input_context(&self) -> *mut AnyObject {
            let keys = self.focus_keys();
            if keys.is_focusable() && keys.has_text() {
                unsafe { msg_send![super(self), inputContext] }
            } else {
                std::ptr::null_mut()
            }
        }

        // The Edit menu's Paste (and ⌘V through it) reaches the first
        // responder that answers `paste:`. Only a text-taking view does, so
        // on any other view Paste stays disabled and the responder chain
        // goes on past it.
        #[method(respondsToSelector:)]
        fn responds_to_selector(&self, sel: objc2::runtime::Sel) -> bool {
            if sel == objc2::sel!(paste:) {
                let keys = self.focus_keys();
                keys.is_focusable() && keys.has_text()
            } else {
                unsafe { msg_send![super(self), respondsToSelector: sel] }
            }
        }

        #[method(paste:)]
        fn paste(&self, _sender: *mut AnyObject) {
            super::focus_view::paste(self);
        }
    }

    // A focusable view with `on_text` is the input method's client
    // (`focus_view`). Commit-only: a composition is held, not drawn, so the
    // geometry answers are the view's own box and the document is empty.
    unsafe impl NSTextInputClient for FlippedView {
        #[method(insertText:replacementRange:)]
        fn insert_text(&self, string: &AnyObject, _range: objc2_foundation::NSRange) {
            let text = unsafe { super::focus_view::string_of(string as *const AnyObject as *mut AnyObject) };
            super::focus_view::insert_text(self, text);
        }

        // Commands the key bindings map an unprevented key to (Enter →
        // `insertNewline:`, arrows → `moveLeft:`): the view's `on_key_down`
        // already heard the key, so nothing more happens, and no beep.
        #[method(doCommandBySelector:)]
        fn do_command_by_selector(&self, _sel: objc2::runtime::Sel) {}

        #[method(setMarkedText:selectedRange:replacementRange:)]
        fn set_marked_text(
            &self,
            string: &AnyObject,
            _selected: objc2_foundation::NSRange,
            _replacement: objc2_foundation::NSRange,
        ) {
            let text = unsafe { super::focus_view::string_of(string as *const AnyObject as *mut AnyObject) };
            super::focus_view::set_marked(self, text);
        }

        #[method(unmarkText)]
        fn unmark_text(&self) {
            super::focus_view::unmark(self);
        }

        #[method(selectedRange)]
        fn selected_range(&self) -> objc2_foundation::NSRange {
            objc2_foundation::NSRange { location: self.focus_keys().marked_len_utf16(), length: 0 }
        }

        #[method(markedRange)]
        fn marked_range(&self) -> objc2_foundation::NSRange {
            let len = self.focus_keys().marked_len_utf16();
            if len == 0 {
                // `{NSNotFound, 0}`: no composition.
                objc2_foundation::NSRange { location: isize::MAX as usize, length: 0 }
            } else {
                objc2_foundation::NSRange { location: 0, length: len }
            }
        }

        #[method(hasMarkedText)]
        fn has_marked_text(&self) -> bool {
            self.focus_keys().has_marked_text()
        }

        #[method(attributedSubstringForProposedRange:actualRange:)]
        fn attributed_substring(
            &self,
            _range: objc2_foundation::NSRange,
            _actual: *mut objc2_foundation::NSRange,
        ) -> *mut AnyObject {
            std::ptr::null_mut()
        }

        #[method(validAttributesForMarkedText)]
        fn valid_attributes_for_marked_text(&self) -> *mut AnyObject {
            unsafe { msg_send![objc2::class!(NSArray), array] }
        }

        // Where the input method puts its candidate window: under the view,
        // in screen coordinates.
        #[method(firstRectForCharacterRange:actualRange:)]
        fn first_rect_for_character_range(
            &self,
            _range: objc2_foundation::NSRange,
            _actual: *mut objc2_foundation::NSRange,
        ) -> CGRect {
            unsafe {
                let bounds: CGRect = msg_send![self, bounds];
                let nil: *mut AnyObject = std::ptr::null_mut();
                let in_window: CGRect = msg_send![self, convertRect: bounds, toView: nil];
                let window: *mut AnyObject = msg_send![self, window];
                if window.is_null() {
                    in_window
                } else {
                    msg_send![window, convertRectToScreen: in_window]
                }
            }
        }

        #[method(characterIndexForPoint:)]
        fn character_index_for_point(&self, _point: CGPoint) -> usize {
            0
        }
    }
);

/// `layer.zPosition` of each subview, in `subviews` order — where the
/// static `z_index` (`StyleRules::stacking_z`) and animated
/// `AnimProp::ZIndex` both land. A view without a layer reads `0`.
pub(crate) fn subview_zs(subviews: &[&NSView]) -> Vec<f64> {
    subviews
        .iter()
        .map(|sub| {
            let layer: *mut AnyObject = unsafe { msg_send![*sub, layer] };
            if layer.is_null() {
                0.0
            } else {
                let z: CGFloat = unsafe { msg_send![layer, zPosition] };
                z as f64
            }
        })
        .collect()
}

/// Whether `view` is a reactive anchor (`create_anchor`: a `FlippedView`
/// marked `layout_transparent`).
fn is_anchor(view: &NSView) -> bool {
    let is_flipped: bool =
        unsafe { msg_send![view, isKindOfClass: FlippedView::class()] };
    is_flipped && {
        // SAFETY: dynamic class just confirmed `IdealystFlippedView`.
        let fv = unsafe { &*(view as *const NSView as *const FlippedView) };
        fv.ivars().layout_transparent.get()
    }
}

/// The views that compete for a hit directly under `view`, in tree order:
/// its subviews, with every reactive anchor (the `display: contents` node)
/// replaced by ITS candidates. On web an anchor's children are flex items
/// of the anchor's parent and stack against the anchor's siblings by
/// `z-index`; the anchor's `CATransformLayer` paints them that way
/// (`makeBackingLayer`), and this list hit-tests them that way. A hidden
/// anchor contributes nothing, as AppKit's walk would skip it.
pub(crate) fn hit_candidates(view: &NSView) -> Vec<Retained<NSView>> {
    fn collect(view: &NSView, out: &mut Vec<Retained<NSView>>) {
        let subviews: Retained<objc2_foundation::NSArray<NSView>> =
            unsafe { msg_send_id![view, subviews] };
        for sub in subviews.iter() {
            let sub: &NSView = sub;
            if is_anchor(sub) {
                let hidden: bool = unsafe { msg_send![sub, isHidden] };
                if !hidden {
                    collect(sub, out);
                }
            } else if let Some(sub) =
                unsafe { Retained::retain(sub as *const NSView as *mut NSView) }
            {
                out.push(sub);
            }
        }
    }
    let mut out = Vec::new();
    collect(view, &mut out);
    out
}

/// `hitTest:` on candidate `sub` of `view` with `local` in `view`'s space.
/// AppKit's `hitTest:` takes the point in the receiver's SUPERVIEW space,
/// which for a candidate folded up from an anchor is that anchor.
fn probe(view: &NSView, sub: &NSView, local: CGPoint) -> Option<Retained<NSView>> {
    let sup: *mut NSView = unsafe { msg_send![sub, superview] };
    let p: CGPoint = if sup.is_null() || std::ptr::eq(sup as *const NSView, view as *const NSView)
    {
        local
    } else {
        unsafe { msg_send![sup, convertPoint: local, fromView: view] }
    };
    unsafe { msg_send_id![sub, hitTest: p] }
}

/// Hit-test `view`'s candidates ([`hit_candidates`]) topmost-PAINTED
/// first with `local` in `view`'s own space, returning the first hit
/// (`nil` when none claims it). AppKit's subview walk with its index
/// order replaced by `backend_apple_core::z_order` (reverse paint order:
/// `zPosition`, ties in tree order — identical to AppKit's walk when every
/// z is 0 and no anchor sits in between).
pub(crate) fn walk_subviews_topmost_first(view: &NSView, local: CGPoint) -> Option<Retained<NSView>> {
    let subs = hit_candidates(view);
    let refs: Vec<&NSView> = subs.iter().map(|v| &**v).collect();
    let zs = subview_zs(&refs);
    backend_apple_core::z_order::first_hit(&zs, |i| probe(view, refs[i], local))
}

/// AppKit's default `hitTest:` for `view` (`point` in its superview's
/// space), but walking its candidates ([`hit_candidates`]) in sibling
/// `z_index` paint order. AppKit's own walk goes by `subviews` index and
/// ignores `zPosition`, so a sibling raised with `z_index` would paint on
/// top yet lose the click to the later sibling it covers
/// (`StyleRules::z_index`: "hit-testing follows paint").
///
/// `None` when no candidate has a nonzero `zPosition`: AppKit's walk (an
/// anchor walking its own children) is then already paint order, and the
/// caller keeps calling `super`. Otherwise `Some(hit)`, reproducing the
/// default's checks on `view` itself (hidden → `nil`; the point must fall
/// in `frame`, tested with the superview's `mouse:inRect:` so the
/// flipped-edge convention matches AppKit's) and answering with `view`
/// when no candidate claims the point.
pub(crate) fn z_ordered_hit_test(view: &NSView, point: CGPoint) -> Option<Option<Retained<NSView>>> {
    let subs = hit_candidates(view);
    let refs: Vec<&NSView> = subs.iter().map(|v| &**v).collect();
    let zs = subview_zs(&refs);
    if !backend_apple_core::z_order::needs_z_walk(&zs) {
        return None;
    }
    let hidden: bool = unsafe { msg_send![view, isHidden] };
    if hidden {
        return Some(None);
    }
    let frame: CGRect = unsafe { msg_send![view, frame] };
    let superview: *mut NSView = unsafe { msg_send![view, superview] };
    let (inside, local) = if superview.is_null() {
        let inside = point.x >= frame.origin.x
            && point.x < frame.origin.x + frame.size.width
            && point.y >= frame.origin.y
            && point.y < frame.origin.y + frame.size.height;
        (inside, CGPoint { x: point.x - frame.origin.x, y: point.y - frame.origin.y })
    } else {
        let inside: bool = unsafe { msg_send![superview, mouse: point, inRect: frame] };
        let local: CGPoint = unsafe { msg_send![view, convertPoint: point, fromView: superview] };
        (inside, local)
    };
    if !inside {
        return Some(None);
    }
    let hit = backend_apple_core::z_order::first_hit(&zs, |i| probe(view, refs[i], local));
    Some(hit.or_else(|| unsafe { Retained::retain(view as *const NSView as *mut NSView) }))
}

/// The hit for `point` (in `view`'s superview space) among `view`'s
/// children that stand out of its bounds, when AppKit's walk found none.
///
/// AppKit hit-tests a subview only where its superview's frame contains the
/// point, so a child laid out past its parent's edge drew but took no clicks.
/// CSS hit-tests an overflowing descendant wherever it paints unless an
/// ancestor clips it; this follows that. Never answers with `view` itself
/// (the point is outside it). `None` when `view` is hidden, clips
/// (`masksToBounds`, `overflow: hidden`), or keeps every candidate inside its
/// bounds, which is the common case and costs one painted-frame check per child.
///
/// A descendant reached only through a child that is itself inside the
/// bounds (overflow two levels down, out of both) is not found: that needs
/// subtree extents. Children standing out directly, at any depth of the
/// walk, are.
pub(crate) fn overflow_hit_test(view: &NSView, point: CGPoint) -> Option<Retained<NSView>> {
    let hidden: bool = unsafe { msg_send![view, isHidden] };
    if hidden {
        return None;
    }
    let layer: Option<Retained<objc2::runtime::NSObject>> = unsafe { msg_send_id![view, layer] };
    if let Some(layer) = layer {
        let clips: bool = unsafe { msg_send![&layer, masksToBounds] };
        if clips {
            return None;
        }
    }
    let bounds: CGRect = unsafe { msg_send![view, bounds] };
    let subs = hit_candidates(view);
    // Where they paint: a child can stand out by its transform alone.
    let overflows =
        subs.iter().any(|sub| !rect_within(crate::imp::animated::painted_frame(sub), bounds));
    if !overflows {
        return None;
    }
    let superview: *mut NSView = unsafe { msg_send![view, superview] };
    let local: CGPoint = if superview.is_null() {
        let frame: CGRect = unsafe { msg_send![view, frame] };
        CGPoint { x: point.x - frame.origin.x, y: point.y - frame.origin.y }
    } else {
        unsafe { msg_send![view, convertPoint: point, fromView: superview] }
    };
    walk_subviews_topmost_first(view, local)
}

/// Whether `inner` lies within `outer` (both in the same space).
fn rect_within(inner: CGRect, outer: CGRect) -> bool {
    inner.origin.x >= outer.origin.x
        && inner.origin.y >= outer.origin.y
        && inner.origin.x + inner.size.width <= outer.origin.x + outer.size.width
        && inner.origin.y + inner.size.height <= outer.origin.y + outer.size.height
}

/// Put the portal containers mounted in `host` (the host content view
/// they mount into, AppKit's class) into `z_index` paint order within its
/// `subviews`. AppKit's `hitTest:` walks by index and ignores
/// `zPosition`: two portals whose z disagrees with their mount order
/// would paint one way and take clicks the other. Reordering the array
/// makes index order paint order (`backend_apple_core::z_order::
/// host_subview_order`, ties by `mount_seq`); a no-op when it already is.
/// `sortSubviewsUsingFunction:context:` permutes in place, so no view
/// leaves the window.
pub(crate) fn order_portals_in_host(
    host: &NSView,
    mount_seq: &std::collections::HashMap<usize, u64>,
) {
    let subviews: Retained<objc2_foundation::NSArray<NSView>> =
        unsafe { msg_send_id![host, subviews] };
    let subs: Vec<&NSView> = subviews.iter().collect();
    let seqs: Vec<Option<u64>> = subs
        .iter()
        .map(|v| mount_seq.get(&(*v as *const NSView as usize)).copied())
        .collect();
    let zs = subview_zs(&subs);
    let order = backend_apple_core::z_order::host_subview_order(&zs, &seqs);
    if order.iter().enumerate().all(|(i, &j)| i == j) {
        return;
    }
    // Rank of each subview (by pointer) in the desired order; the
    // comparator reads it through `context`.
    let rank: std::collections::HashMap<usize, usize> = order
        .iter()
        .enumerate()
        .map(|(r, &i)| (subs[i] as *const NSView as usize, r))
        .collect();
    extern "C" fn by_rank(
        a: *mut NSView,
        b: *mut NSView,
        ctx: *mut std::ffi::c_void,
    ) -> isize {
        // SAFETY: `ctx` is the `rank` map borrowed for the duration of the
        // synchronous `sortSubviewsUsingFunction:context:` call below.
        let rank = unsafe { &*(ctx as *const std::collections::HashMap<usize, usize>) };
        let ra = rank.get(&(a as usize)).copied().unwrap_or(usize::MAX);
        let rb = rank.get(&(b as usize)).copied().unwrap_or(usize::MAX);
        // NSOrderedAscending = -1, NSOrderedSame = 0, NSOrderedDescending = 1.
        ra.cmp(&rb) as isize
    }
    let f: extern "C" fn(*mut NSView, *mut NSView, *mut std::ffi::c_void) -> isize = by_rank;
    let ctx = &rank as *const _ as *mut std::ffi::c_void;
    let _: () = unsafe { msg_send![host, sortSubviewsUsingFunction: f, context: ctx] };
}

/// Mount the app root in `host`, the host content view, below every portal
/// container already there. A portal open in the first build mounts itself
/// while the tree is built, before `finish` has the root: appending the root
/// would put the whole app on top of it, for paint and for clicks.
pub(crate) fn add_app_root_to_host(
    host: &NSView,
    root: &NSView,
    mount_seq: &std::collections::HashMap<usize, u64>,
) {
    let subviews: Retained<objc2_foundation::NSArray<NSView>> =
        unsafe { msg_send_id![host, subviews] };
    let lowest_portal =
        subviews.iter().find(|v| mount_seq.contains_key(&(*v as *const NSView as usize)));
    let Some(portal) = lowest_portal else {
        unsafe { host.addSubview(root) };
        return;
    };
    let _: () = unsafe {
        msg_send![
            host,
            addSubview: root,
            positioned: objc2_app_kit::NSWindowOrderingMode::NSWindowBelow,
            relativeTo: portal,
        ]
    };
    // A root with a raised `z_index` is painted above the portals it beats,
    // so it has to take their clicks too.
    order_portals_in_host(host, mount_seq);
}

impl FlippedView {
    pub(crate) fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = mtm.alloc::<Self>();
        let this = this.set_ivars(FlippedViewIvars {
            handler: RefCell::new(None),
            wheel_handler: RefCell::new(None),
            active: Cell::new(false),
            observing: Cell::new(false),
            cursor: RefCell::new(None),
            state_setter: RefCell::new(None),
            hover_handler: RefCell::new(None),
            focus_within_handler: RefCell::new(None),
            tracking_area: RefCell::new(None),
            file_drop_handler: RefCell::new(None),
            activate: RefCell::new(None),
            disabled: Cell::new(false),
            pointer_events: Cell::new(None),
            preserves_focus: Cell::new(false),
            layout_transparent: Cell::new(false),
            named_by_content: Cell::new(false),
            fallback_name: RefCell::new(None),
            focus_keys: Default::default(),
        });
        unsafe { msg_send_id![super(this), init] }
    }

    /// `view(focusable = …)`'s state (`imp::focus_view`).
    pub(crate) fn focus_keys(&self) -> &super::focus_view::FocusKeys {
        &self.ivars().focus_keys
    }

    /// Flag this view as a focus-preserving press region. Called by
    /// `InputOps::mark_preserves_focus`; consulted (self + ancestors) by
    /// `mouse_down`'s blur-on-outside-click resign via
    /// [`subtree_preserves_focus`].
    pub(crate) fn set_preserves_focus(&self, preserve: bool) {
        self.ivars().preserves_focus.set(preserve);
    }

    /// Map `StyleRules::pointer_events` onto this host. Called by
    /// `apply_style` on every restyle, so a dropped value goes back to none.
    /// Consulted by the `hitTest:` override above.
    pub(crate) fn set_pointer_events(&self, v: Option<runtime_shared::PointerEvents>) {
        self.ivars().pointer_events.set(v);
    }

    /// Mark this view as a reactive anchor: hit-transparent itself, its
    /// subviews hit-tested without regard to its frame. See
    /// `layout_transparent`. Set once at `create_anchor`.
    pub(crate) fn set_layout_transparent(&self) {
        self.ivars().layout_transparent.set(true);
    }

    pub(crate) fn set_named_by_content(&self, named: bool) {
        self.ivars().named_by_content.set(named);
    }

    pub(crate) fn named_by_content(&self) -> bool {
        self.ivars().named_by_content.get()
    }

    /// The name to use when neither the author nor the content gives one.
    pub(crate) fn set_fallback_name(&self, name: String) {
        *self.ivars().fallback_name.borrow_mut() = Some(name);
    }

    /// The label `own` the author set, or the name this view answers with
    /// instead when its role reads as one element.
    fn name_or(&self, own: Option<Retained<NSString>>) -> Option<Retained<NSString>> {
        if !self.named_by_content() || own.as_ref().is_some_and(|label| label.length() > 0) {
            return own;
        }
        super::a11y::content_name(self)
            .or_else(|| self.ivars().fallback_name.borrow().clone())
            .map(|name| NSString::from_str(&name))
    }

    /// Mark this host as keyboard-interactive (a `pressable` / `link`): store the
    /// closure a Tab-focus + Space/Return activation fires. Called by
    /// `create_pressable` / `create_link` with the SAME handler the `on_touch`
    /// click uses, so keyboard and mouse activation converge.
    pub(crate) fn set_activate(&self, activate: Rc<dyn Fn()>) {
        *self.ivars().activate.borrow_mut() = Some(activate);
        // NSFocusRingTypeNone = 1. We suppress AppKit's exterior blue ring and
        // instead drive `StateBits::FOCUSED` from the first-responder
        // transitions below, so focus is shown by a styled `state focused`
        // border (the cross-platform focus indicator web renders via `:focus`).
        // Mirrors the text-field path, which None's its ring for the same
        // reason (see `apply_framework_field_chrome`).
        let _: () = unsafe { msg_send![self, setFocusRingType: 1usize] };
    }

    /// Run the activation closure (`set_activate`) once, as a keyboard /
    /// assistive-tech / programmatic (`PressableOps::click`) press does.
    /// Returns `false` when this view carries none. The `Rc` is cloned out
    /// first so a handler that re-enters `activate` can't double-borrow.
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

    /// `true` if this view opted into keyboard activation (a `pressable` /
    /// `link`) and is not disabled — i.e. it participates in the Tab
    /// key-view loop right now. Backs `acceptsFirstResponder` /
    /// `canBecomeKeyView`; also the test hook.
    pub(crate) fn is_keyboard_interactive(&self) -> bool {
        !self.ivars().disabled.get() && self.ivars().activate.borrow().is_some()
    }

    /// `true` for a `pressable` / `link` host (it carries an activation
    /// closure), disabled or not — what `set_disabled` dispatches on.
    pub(crate) fn has_activate(&self) -> bool {
        self.ivars().activate.borrow().is_some()
    }

    /// Take this interactive host out of (or back into) the key-view loop.
    /// Disabling a view that is the window's first responder hands first
    /// responder back to the window, so "disabled ⇒ not focused" holds
    /// even when it goes inert under the user's focus. Press blocking is
    /// NOT done here: the framework's press-block flag (`mount_pressable`)
    /// already wraps the `activate` / tap closure on every backend.
    pub(crate) fn set_disabled(&self, disabled: bool) {
        self.ivars().disabled.set(disabled);
        if disabled {
            resign_if_first_responder(self);
        }
    }

    /// Install (or replace) the `on_touch` handler. Called by
    /// `InputOps::install_touch_handler`.
    pub(crate) fn set_handler(&self, handler: TouchHandler) {
        *self.ivars().handler.borrow_mut() = Some(handler);
    }

    /// Install (or replace) the `on_wheel` handler. Called by
    /// `InputOps::install_wheel_handler`.
    pub(crate) fn set_wheel_handler(&self, handler: WheelHandler) {
        *self.ivars().wheel_handler.borrow_mut() = Some(handler);
    }

    /// Install (or replace) the `on_hover` handler and build the hover
    /// tracking area. Called by `InputOps::install_hover_handler`. Idempotent
    /// — re-runs `updateTrackingAreas`, which swaps the area cleanly (and is
    /// what makes a non-styled view start tracking once it has a hover
    /// handler).
    pub(crate) fn set_hover_handler(&self, handler: HoverHandler) {
        *self.ivars().hover_handler.borrow_mut() = Some(handler);
        let _: () = unsafe { msg_send![self, updateTrackingAreas] };
    }

    /// Install (or replace) the `on_focus` handler. Called by
    /// `InputOps::install_focus_handler`; fired by [`report_focus_within`].
    pub(crate) fn set_focus_within_handler(&self, handler: runtime_shared::FocusWithinHandler) {
        *self.ivars().focus_within_handler.borrow_mut() = Some(handler);
    }

    /// Install (or replace) the `on_file_drop` handler and register this view as
    /// an OS drag destination for file URLs. Called by
    /// `InputOps::install_file_drop_handler`. Registering is idempotent —
    /// AppKit keeps one registration per view.
    pub(crate) fn set_file_drop_handler(&self, handler: FileDropHandler) {
        *self.ivars().file_drop_handler.borrow_mut() = Some(handler);
        // registerForDraggedTypes:@[ NSPasteboardTypeFileURL ] — the drag
        // machinery only routes `draggingEntered:` etc. here once a type the
        // view accepts is on the pasteboard.
        let ty = NSString::from_str(NS_PASTEBOARD_TYPE_FILE_URL);
        unsafe {
            let arr: *mut AnyObject = msg_send![objc2::class!(NSArray), arrayWithObject: &*ty];
            let _: () = msg_send![self, registerForDraggedTypes: arr];
        }
    }

    /// Fire a [`FileDropPhase::Entered`] for a live drag and return the AppKit
    /// drag operation (`Copy` when the handler accepts, else `None`).
    fn dispatch_file_drag_entered(&self, sender: &AnyObject) -> usize {
        let handler = match self.ivars().file_drop_handler.borrow().as_ref() {
            Some(h) => h.clone(),
            None => return NS_DRAG_OPERATION_NONE,
        };
        let ev = FileDropEvent {
            phase: FileDropPhase::Entered,
            position: self.drag_local_position(sender),
        };
        if (handler)(&ev).consumed {
            NS_DRAG_OPERATION_COPY
        } else {
            NS_DRAG_OPERATION_NONE
        }
    }

    /// Convert an `id<NSDraggingInfo>`'s window-space `draggingLocation` into
    /// this view's local (flipped, top-left) coordinates — same conversion as
    /// [`dispatch_wheel`](Self::dispatch_wheel).
    fn drag_local_position(&self, sender: &AnyObject) -> TouchPoint {
        let win: CGPoint = unsafe { msg_send![sender, draggingLocation] };
        let local: CGPoint =
            unsafe { msg_send![self, convertPoint: win, fromView: std::ptr::null::<NSView>()] };
        TouchPoint::new(local.x as f32, local.y as f32)
    }

    /// `true` if an `on_touch` handler has been installed — i.e. this view is
    /// an interactive control. The private-layer passthrough hit-test uses
    /// this to decide whether a click should be CAPTURED (a real control) or
    /// fall through to the app window beneath (a bare layout container). The
    /// macOS analogue of iOS's `IdealystTouchView::has_handler`.
    pub(crate) fn has_handler(&self) -> bool {
        self.ivars().handler.borrow().is_some()
    }

    /// Install the interaction-state setter (from `StyleOps::attach_states`)
    /// and build the hover tracking area. Idempotent — replacing the setter
    /// re-runs `updateTrackingAreas`, which swaps the area cleanly.
    pub(crate) fn set_state_setter(&self, setter: Rc<dyn Fn(StateBits, bool)>) {
        *self.ivars().state_setter.borrow_mut() = Some(setter);
        // Build the area now; AppKit also calls `updateTrackingAreas` once the
        // view is in a window and on later geometry changes.
        let _: () = unsafe { msg_send![self, updateTrackingAreas] };
    }

    /// Flip one interaction-state bit through the installed setter, if any.
    /// Snapshots the `Rc` first so the ivar borrow isn't held across the
    /// callback (it re-enters the backend to re-resolve + re-apply style).
    fn flip_state(&self, bit: StateBits, on: bool) {
        let setter = self.ivars().state_setter.borrow().clone();
        if let Some(s) = setter {
            s(bit, on);
        }
    }

    /// Drive `StateBits::FOCUSED` from a first-responder transition, DEFERRED one
    /// run-loop tick and wrapped in a reactive `cycle`. AppKit calls
    /// `becomeFirstResponder` from inside `makeFirstResponder`, which the app may
    /// itself invoke from WITHIN a reactive flush (a programmatic focus, an
    /// effect-driven autofocus). The setter re-enters `apply_style`, so firing
    /// synchronously there would abort with "RefCell already borrowed". A real
    /// click / Tab already lands on a clean turn, so the defer is invisible.
    /// Mirrors [`cell_fire_focus`] for the text-field host. No-op when no
    /// `state_setter` is installed (a pressable with no interactive style states).
    fn fire_focus_state(&self, on: bool) {
        let setter = self.ivars().state_setter.borrow().clone();
        let Some(setter) = setter else { return };
        runtime_shared::after_ms_detached(0, move || {
            runtime_shared::cycle(|| setter(StateBits::FOCUSED, on));
        });
    }

    /// Whether a hover cursor is installed.
    pub(crate) fn has_cursor(&self) -> bool {
        self.ivars().cursor.borrow().is_some()
    }

    /// Set (or clear, with `None`) the hover cursor and ask the window to
    /// rebuild this view's cursor rects so the change takes effect without
    /// waiting for the next geometry pass. Called from `apply_style`; `None`
    /// restores the OS default.
    pub(crate) fn set_cursor(&self, cursor: Option<Retained<NSCursor>>) {
        *self.ivars().cursor.borrow_mut() = cursor;
        // `invalidateCursorRectsForView:` is a no-op when the view isn't in a
        // window yet; the rect is (re)built on the first `resetCursorRects`
        // after the view is mounted, so a pre-mount style apply still lands.
        let window: *mut objc2::runtime::AnyObject = unsafe { msg_send![self, window] };
        if !window.is_null() {
            let _: () = unsafe { msg_send![window, invalidateCursorRectsForView: self] };
        }
    }

    /// Translate one AppKit mouse event into a `TouchEvent` and dispatch it to
    /// the installed handler. Returns `true` when the event was handled (so the
    /// caller does NOT bubble it to `super`); `false` when there's no handler
    /// or it's a drag/up we didn't start, letting the responder chain carry it
    /// to an ancestor that does have a handler.
    fn dispatch_mouse(&self, event: &NSEvent, phase: TouchPhase, button: PointerButton) -> bool {
        // Snapshot the handler so we don't hold the ivar borrow across the
        // closure (it may re-enter the backend / signals).
        let handler = match self.ivars().handler.borrow().as_ref() {
            Some(h) => h.clone(),
            None => return false,
        };
        // Drag/up only matter if we accepted or observe the down.
        if matches!(phase, TouchPhase::Moved | TouchPhase::Ended)
            && !self.ivars().active.get()
            && !self.ivars().observing.get()
        {
            return false;
        }

        // Window coords (AppKit bottom-left) → this view's local coords. Since
        // `FlippedView` is `isFlipped`, the result is top-left (dp), matching
        // Taffy frames and the canvas Scene — no density scaling on macOS.
        let win: CGPoint = unsafe { msg_send![event, locationInWindow] };
        // `convertPoint:` is frame-based and ignores CALayer transforms, so for
        // a view moved by one (its own or an ancestor's) it answers relative to
        // the untransformed frame. `position` is the point *within the painted
        // view* — matching web/iOS. Without this the grab offset for a drag
        // preview comes out as ~the window position, flinging the ghost to the
        // top-left and offsetting it more the further the grabbed view sits from
        // the origin.
        let local = crate::imp::animated::point_in_painted_view(self, win);

        // True top-left WINDOW coords. We can't reuse `local` (it's relative to
        // THIS view) for `window_position`: a drag handler that moves its own
        // view by the pointer delta would feed the moving frame back into the
        // delta → the widget never tracks the cursor and flickers (the macOS
        // "camera repositioning is janky" bug). Convert the window-space
        // location into the window's `contentView` — that view is the flipped,
        // full-window host, so its coordinate space IS top-left window space.
        let win_tl: CGPoint = unsafe {
            let window: *mut objc2::runtime::AnyObject = msg_send![self, window];
            if window.is_null() {
                local
            } else {
                let content: *mut objc2::runtime::AnyObject =
                    msg_send![window, contentView];
                if content.is_null() {
                    local
                } else {
                    msg_send![content, convertPoint: win, fromView: std::ptr::null::<NSView>()]
                }
            }
        };
        let ts: f64 = unsafe { msg_send![event, timestamp] };

        let ev = TouchEvent {
            id: TouchId(MOUSE_TOUCH_ID),
            phase,
            position: TouchPoint::new(local.x as f32, local.y as f32),
            window_position: TouchPoint::new(win_tl.x as f32, win_tl.y as f32),
            timestamp_ns: (ts * 1_000_000_000.0) as u64,
            force: None,
        };
        // Surface the keyboard modifiers for this event so a handler can read them
        // via `runtime_shared::pointer_modifiers()` (e.g. Cmd/Shift-click to extend a
        // selection). Same `NSEventModifierFlags` bits the keyboard path uses.
        {
            const FLAG_SHIFT: usize = 1 << 17;
            const FLAG_CONTROL: usize = 1 << 18;
            const FLAG_OPTION: usize = 1 << 19;
            const FLAG_COMMAND: usize = 1 << 20;
            let flags: usize = unsafe { msg_send![event, modifierFlags] };
            set_pointer_modifiers(PointerModifiers {
                shift: flags & FLAG_SHIFT != 0,
                ctrl: flags & FLAG_CONTROL != 0,
                alt: flags & FLAG_OPTION != 0,
                meta: flags & FLAG_COMMAND != 0,
            });
        }
        // Auto-batch: run the handler inside a reactive `batch` so every signal
        // write it makes (a camera move writes pan_x, pan_y, zoom, + a repaint
        // tick) fans out its effects ONCE, after the handler returns, instead of
        // synchronously per write. Without this the canvas repaint effect runs
        // mid-update and presents inconsistent intermediate frames (pan moved,
        // zoom not yet) → visible flicker/jitter. Batching collapses the burst to
        // a single consistent render per input event — the native analogue of the
        // web renderer's rAF coalescing, and it lets app code drop manual
        // `batch(..)` around camera mutations.
        // Batching is automatic: the `on_touch` handler is wrapped in a
        // reactive cycle at attach time (see `runtime_shared::cycle`), so a
        // burst of camera signal writes coalesces into one consistent render
        // per input event — no backend-side `batch()` needed.
        // Which button produced this event, read out-of-band by the handler
        // (`runtime_shared::pointer_button`) — same seam as the modifiers.
        set_pointer_button(button);
        let was_observing = self.ivars().observing.get();
        let response = (handler)(&ev);

        match phase {
            // A non-primary press is `Began`-only (the `PointerButton`
            // contract): it never enters the accepted state, so no
            // drag/up is routed for it and nothing is left open when its
            // release arrives on a selector we don't observe.
            TouchPhase::Began if !button.is_primary() => return response.consumed,
            TouchPhase::Began => {
                if response.consumed || response.claim {
                    self.ivars().active.set(true);
                    self.join_press(event, true);
                } else if response.observes() {
                    // Watch without owning: the `mouseDown:` still climbs
                    // to an ancestor that may own it.
                    self.ivars().observing.set(true);
                    self.join_press(event, false);
                    return false;
                }
            }
            // An observer that consumes a drag or the release takes the
            // press over. A `Cancelled` can never take over.
            TouchPhase::Moved | TouchPhase::Ended if was_observing && response.consumed => {
                self.take_over_press(event, phase);
                return true;
            }
            TouchPhase::Ended | TouchPhase::Cancelled => {
                self.ivars().active.set(false);
                self.ivars().observing.set(false);
                self.leave_press();
            }
            _ => {}
        }
        if was_observing {
            // Heard, not taken: the event climbs on to the owner.
            return false;
        }

        // Handled (don't bubble) if the handler consumed, or we're mid-gesture
        // it already accepted. An explicit IGNORED on `Began` returns false so
        // the event still bubbles to a parent handler.
        response.consumed || self.ivars().active.get()
    }

    /// This view, retained (for the [`MOUSE_PRESS`] record).
    fn retained(&self) -> Retained<FlippedView> {
        // SAFETY: `self` is a live FlippedView; retaining it is always sound.
        unsafe { Retained::retain(self as *const Self as *mut Self) }.expect("self is non-null")
    }

    /// Record this view in the current primary press as its owner or as an
    /// observer, starting a fresh record when `event` is a new `mouseDown:`.
    fn join_press(&self, event: &NSEvent, owner: bool) {
        let me = self.retained();
        let stale = MOUSE_PRESS.with(|p| {
            let mut p = p.borrow_mut();
            let fresh = !matches!(&*p, Some(r) if std::ptr::eq(&*r.down, event));
            let stale = if fresh {
                // SAFETY: `event` is the live event AppKit is dispatching.
                let down = unsafe { Retained::retain(event as *const NSEvent as *mut NSEvent) }
                    .expect("event is non-null");
                p.replace(MousePress { down, owner: None, observers: Vec::new() })
            } else {
                None
            };
            let rec = p.as_mut().expect("just set");
            if owner {
                rec.owner = Some(me);
            } else {
                rec.observers.push(me);
            }
            stale
        });
        // A press whose release never arrived: its views stop waiting for it.
        if let Some(old) = stale {
            for v in old.owner.iter().chain(old.observers.iter()) {
                v.ivars().active.set(false);
                v.ivars().observing.set(false);
            }
        }
    }

    /// Drop this view from the current press once its part has ended; the
    /// owner ending ends the record.
    fn leave_press(&self) {
        MOUSE_PRESS.with(|p| {
            let mut p = p.borrow_mut();
            let Some(rec) = p.as_mut() else { return };
            if rec.owner.as_deref().is_some_and(|o| std::ptr::eq(o, self)) {
                *p = None;
            } else {
                rec.observers.retain(|v| !std::ptr::eq(&**v, self));
            }
        });
    }

    /// An observer consumed `phase` (a drag or the release): it becomes the
    /// press's owner. The old owner and the other observers hear `Cancelled`
    /// in place of this event, and every view above this one leaves its
    /// pressed state (each got the `mouseDown:` on its way up, and will not
    /// get the release, which now stops here).
    fn take_over_press(&self, event: &NSEvent, phase: TouchPhase) {
        let rec = MOUSE_PRESS.with(|p| p.borrow_mut().take());
        self.ivars().observing.set(false);
        if let Some(rec) = &rec {
            for v in rec.owner.iter().chain(rec.observers.iter()) {
                if !std::ptr::eq(&**v, self) {
                    v.dispatch_mouse(event, TouchPhase::Cancelled, PointerButton::Primary);
                    v.ivars().active.set(false);
                    v.ivars().observing.set(false);
                }
            }
        }
        let mut cur: Option<Retained<NSView>> = unsafe { msg_send_id![self, superview] };
        while let Some(v) = cur {
            let is_host: bool = unsafe { msg_send![&*v, isKindOfClass: objc2::class!(IdealystFlippedView)] };
            if is_host {
                // SAFETY: checked the class just above.
                let fv = unsafe { &*(&*v as *const NSView as *const FlippedView) };
                fv.flip_state(StateBits::PRESSED, false);
            }
            cur = unsafe { msg_send_id![&*v, superview] };
        }
        if phase == TouchPhase::Moved {
            self.ivars().active.set(true);
            if let Some(rec) = rec {
                MOUSE_PRESS.with(|p| {
                    *p.borrow_mut() =
                        Some(MousePress { down: rec.down, owner: Some(self.retained()), observers: Vec::new() })
                });
            }
        } else {
            self.ivars().active.set(false);
        }
    }

    /// Translate one AppKit `magnify:` / `scrollWheel:` event into a
    /// [`WheelEvent`] and dispatch it. [`WheelSrc`] selects which AppKit event
    /// is being translated (`magnifyWithEvent:` → `Zoom`, `rotateWithEvent:` →
    /// `Rotate`, `scrollWheel:` → `Scroll`). Returns `true` when the handler
    /// consumed the event (caller does NOT bubble to `super`).
    fn dispatch_wheel(&self, event: &NSEvent, src: WheelSrc) -> bool {
        let handler = match self.ivars().wheel_handler.borrow().as_ref() {
            Some(h) => h.clone(),
            None => return false,
        };

        // Same window→local conversion as `dispatch_mouse`: `isFlipped` makes
        // this top-left dp.
        let win: CGPoint = unsafe { msg_send![event, locationInWindow] };
        let local: CGPoint =
            unsafe { msg_send![self, convertPoint: win, fromView: std::ptr::null::<NSView>()] };
        let win_tl: CGPoint = unsafe {
            let window: *mut objc2::runtime::AnyObject = msg_send![self, window];
            if window.is_null() {
                local
            } else {
                let content: *mut objc2::runtime::AnyObject = msg_send![window, contentView];
                if content.is_null() {
                    local
                } else {
                    msg_send![content, convertPoint: win, fromView: std::ptr::null::<NSView>()]
                }
            }
        };
        let ts: f64 = unsafe { msg_send![event, timestamp] };

        let (kind, delta_x, delta_y, scale, rotation) = match src {
            WheelSrc::Zoom => {
                // `NSEvent.magnification` is the incremental zoom fraction for
                // this event; `scale = 1 + magnification` is the per-event
                // multiplier the framework's normalized `WheelEvent::scale`
                // expects (web's ctrl+wheel maps onto the same scale via
                // `exp()`).
                let magnification: f64 = unsafe { msg_send![event, magnification] };
                (WheelKind::Zoom, 0.0, 0.0, 1.0 + magnification as f32, 0.0)
            }
            WheelSrc::Rotate => {
                // `NSEvent.rotation` is the incremental rotation in DEGREES for
                // this event, with AppKit's counter-clockwise-positive sign.
                // The framework's `WheelEvent::rotation` is RADIANS and
                // clockwise-positive (matching the `rotate` touch recognizer),
                // so negate and convert — a consumer reads one consistent sign
                // whether the rotation came from touch or trackpad.
                let degrees: f64 = unsafe { msg_send![event, rotation] };
                let radians = -(degrees as f32).to_radians();
                (WheelKind::Rotate, 0.0, 0.0, 1.0, radians)
            }
            WheelSrc::Scroll => {
                let dx: f64 = unsafe { msg_send![event, scrollingDeltaX] };
                let dy: f64 = unsafe { msg_send![event, scrollingDeltaY] };
                (WheelKind::Scroll, dx as f32, dy as f32, 1.0, 0.0)
            }
        };

        let we = WheelEvent {
            kind,
            delta_x,
            delta_y,
            scale,
            rotation,
            position: TouchPoint::new(local.x as f32, local.y as f32),
            window_position: TouchPoint::new(win_tl.x as f32, win_tl.y as f32),
            timestamp_ns: (ts * 1_000_000_000.0) as u64,
        };
        // Batching is automatic via the core `on_wheel` cycle wrapper (see
        // `dispatch_mouse` and `runtime_shared::cycle`) — wheel pan/zoom writes to
        // several camera signals coalesce into one render per event.
        (handler)(&we).consumed
    }
}

/// Read the dropped file URLs off an `id<NSDraggingInfo>`'s pasteboard into
/// neutral [`DroppedFile`]s. Each carries a real filesystem `path` (macOS gives
/// us one, unlike web), so the `file-picker` SDK streams it via `std::fs` — no
/// opaque backend `source` handle needed. Size comes from `fs::metadata`.
fn collect_dropped_files(sender: &AnyObject) -> Vec<DroppedFile> {
    let mut out = Vec::new();
    unsafe {
        let pboard: *mut AnyObject = msg_send![sender, draggingPasteboard];
        if pboard.is_null() {
            return out;
        }
        // classes = @[ [NSURL class] ]; options = nil. Returns NSArray<NSURL*>.
        let url_class: *const AnyObject = objc2::class!(NSURL) as *const _ as *const AnyObject;
        let classes: *mut AnyObject = msg_send![objc2::class!(NSArray), arrayWithObject: url_class];
        let nil_opts: *const AnyObject = std::ptr::null();
        let urls: *mut AnyObject =
            msg_send![pboard, readObjectsForClasses: classes, options: nil_opts];
        if urls.is_null() {
            return out;
        }
        let count: usize = msg_send![urls, count];
        for i in 0..count {
            let url: *mut AnyObject = msg_send![urls, objectAtIndex: i];
            if url.is_null() {
                continue;
            }
            let path_ns: *mut NSString = msg_send![url, path];
            if path_ns.is_null() {
                continue;
            }
            let path_str = (*path_ns).to_string();
            let path = std::path::PathBuf::from(&path_str);
            let name = path
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| path_str.clone());
            let size = std::fs::metadata(&path).ok().map(|m| m.len());
            out.push(DroppedFile {
                name,
                mime: runtime_shared::file_drop::mime_for_path(&path).to_string(),
                size,
                path: Some(path),
                source: None,
            });
        }
    }
    out
}

/// Map a framework [`runtime_shared::Cursor`] to the matching [`NSCursor`].
/// Returns `None` for `Auto` (and `None` means "install no cursor rect", so
/// the view shows the OS default). Values with no AppKit equivalent fall back
/// to the arrow — the honest default rather than a per-platform hack; web
/// still gets the precise keyword. Built via `msg_send` against the
/// `NSCursor` class methods so it doesn't depend on a specific binding's
/// method coverage.
pub(crate) fn cursor_for(c: runtime_shared::Cursor) -> Option<Retained<NSCursor>> {
    use runtime_shared::Cursor;
    // SAFETY: each is a documented `NSCursor` class method returning a
    // shared, autoreleased cursor; `msg_send_id` retains it.
    unsafe {
        let cls = objc2::class!(NSCursor);
        Some(match c {
            Cursor::Auto => return None,
            Cursor::Default | Cursor::Wait | Cursor::Progress | Cursor::Help | Cursor::Move => {
                msg_send_id![cls, arrowCursor]
            }
            Cursor::Pointer => msg_send_id![cls, pointingHandCursor],
            Cursor::Text => msg_send_id![cls, IBeamCursor],
            Cursor::NotAllowed => msg_send_id![cls, operationNotAllowedCursor],
            Cursor::Grab => msg_send_id![cls, openHandCursor],
            Cursor::Grabbing => msg_send_id![cls, closedHandCursor],
            Cursor::Crosshair => msg_send_id![cls, crosshairCursor],
            Cursor::ColResize | Cursor::EwResize => msg_send_id![cls, resizeLeftRightCursor],
            Cursor::RowResize | Cursor::NsResize => msg_send_id![cls, resizeUpDownCursor],
        })
    }
}

/// Marker ivars for [`ScrollDocumentView`] (it holds no state).
pub struct ScrollDocumentViewIvars;

declare_class!(
    /// Minimal flipped container used as an `NSScrollView`'s documentView.
    /// Provides top-left origin (`isFlipped`) and NOTHING else — deliberately NOT
    /// a full `FlippedView`, because AppKit disables **responsive scrolling**
    /// (overdraw / tile-ahead pre-rasterization, the thing that keeps native
    /// scrolling smooth) for any scroll view whose documentView overrides
    /// `scrollWheel:`. The wheel/touch/hover/cursor behavior lives on the CONTENT
    /// views inside (still `FlippedView`s), not on this positioning container.
    /// Verified: with a `FlippedView` documentView, overdraw was OFF
    /// (`preparedContentRect == visibleRect`); with this class it engages at
    /// ~3.8× the viewport.
    pub struct ScrollDocumentView;

    unsafe impl ClassType for ScrollDocumentView {
        type Super = NSView;
        type Mutability = mutability::MainThreadOnly;
        const NAME: &'static str = "IdealystScrollDocumentView";
    }

    impl DeclaredClass for ScrollDocumentView {
        type Ivars = ScrollDocumentViewIvars;
    }

    unsafe impl ScrollDocumentView {
        #[method(isFlipped)]
        fn is_flipped(&self) -> bool {
            true
        }
    }
);

impl ScrollDocumentView {
    pub(crate) fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = mtm.alloc::<Self>();
        let this = this.set_ivars(ScrollDocumentViewIvars);
        unsafe { msg_send_id![super(this), init] }
    }
}

declare_class!(
    /// Non-interactive display label — the framework's `text()` primitive.
    ///
    /// Overrides `hitTest:` to return `nil` so mouse events (clicks AND
    /// scroll-wheel) pass THROUGH the text to whatever is behind/under it: a
    /// `Link` / `Pressable` parent that owns the tap, or an enclosing
    /// `NSScrollView` that owns the scroll. A plain `NSTextField` label sits in
    /// the hit-test path and `NSControl`'s mouse tracking SWALLOWS the click
    /// (and the scroll wheel) on a non-editable/non-selectable cell — so a
    /// button whose face is mostly its text never fired, and a page whose body
    /// is mostly text wouldn't scroll when the pointer was over the text. This
    /// is the macOS analogue of iOS labels' `userInteractionEnabled = false`.
    pub struct IdealystLabel;

    unsafe impl ClassType for IdealystLabel {
        type Super = NSTextField;
        type Mutability = mutability::MainThreadOnly;
        const NAME: &'static str = "IdealystLabel";
    }

    impl DeclaredClass for IdealystLabel {
        type Ivars = LabelIvars;
    }

    unsafe impl IdealystLabel {
        #[method_id(hitTest:)]
        fn hit_test(&self, point: CGPoint) -> Option<Retained<NSView>> {
            // Decline everywhere but over a link run: a display label must
            // not capture mouse events, so AppKit resolves the interactive
            // view behind it. `point` is in the superview's coordinates.
            let local: CGPoint = unsafe {
                let superview: Option<Retained<NSView>> = msg_send_id![self, superview];
                msg_send![self, convertPoint: point, fromView: superview.as_deref()]
            };
            if self.ivars().links.borrow().handler.is_some() && self.link_at(local).is_some() {
                let this: &NSView = self.as_super().as_super().as_super();
                Some(this.retain())
            } else {
                None
            }
        }

        // A link activates on a release over the link it was pressed on,
        // as a click on an `<a>` does: dragging off cancels it.
        #[method(mouseDown:)]
        fn mouse_down(&self, event: &NSEvent) {
            let at = self.event_point(event);
            *self.ivars().links.borrow().pressed.borrow_mut() = self.link_at(at);
        }

        #[method(mouseUp:)]
        fn mouse_up(&self, event: &NSEvent) {
            let at = self.event_point(event);
            let (pressed, handler) = {
                let links = self.ivars().links.borrow();
                let pressed = links.pressed.borrow_mut().take();
                (pressed, links.handler.clone())
            };
            if let (Some(pressed), Some(handler)) = (pressed, handler) {
                if self.link_at(at).as_deref() == Some(pressed.as_str()) {
                    handler(&pressed);
                }
            }
        }

        // Single tail expressions (no early `return`) below: `declare_class!`
        // wraps each body, so a `return` would leave the wrapper's type.
        #[method(resetCursorRects)]
        fn reset_cursor_rects(&self) {
            if self.ivars().links.borrow().handler.is_some() {
                let hand: Retained<NSCursor> = NSCursor::pointingHandCursor();
                for (_, _, rect) in self.link_rects() {
                    let _: () = unsafe { msg_send![self, addCursorRect: rect, cursor: &*hand] };
                }
            }
        }

        /// One accessibility element per link run (per line it wraps
        /// onto), with the link role and a press action, after the label's
        /// own children.
        #[method_id(accessibilityChildren)]
        fn accessibility_children(&self) -> Option<Retained<objc2_foundation::NSArray<AnyObject>>> {
            let own: Option<Retained<objc2_foundation::NSArray<AnyObject>>> =
                unsafe { msg_send_id![super(self), accessibilityChildren] };
            let handler = self.ivars().links.borrow().handler.clone();
            match handler {
                Some(handler) => Some(self.with_link_elements(own, handler)),
                None => own,
            }
        }

        /// Layout's box for the label. The label keeps it, and is drawn
        /// wider when a word overflows it ([`IdealystLabel::place`]).
        #[method(setFrame:)]
        fn set_frame(&self, frame: CGRect) {
            self.ivars().box_frame.set(Some(frame));
            self.place();
        }

        #[method(setStringValue:)]
        fn set_string_value(&self, value: *mut AnyObject) {
            let _: () = unsafe { msg_send![super(self), setStringValue: value] };
            self.text_changed();
        }

        #[method(setAttributedStringValue:)]
        fn set_attributed_string_value(&self, value: *mut AnyObject) {
            let _: () = unsafe { msg_send![super(self), setAttributedStringValue: value] };
            self.text_changed();
        }

        #[method(setFont:)]
        fn set_font(&self, font: *mut AnyObject) {
            let _: () = unsafe { msg_send![super(self), setFont: font] };
            self.text_changed();
        }

        #[method(setMaximumNumberOfLines:)]
        fn set_maximum_number_of_lines(&self, lines: isize) {
            let _: () = unsafe { msg_send![super(self), setMaximumNumberOfLines: lines] };
            self.text_changed();
        }
    }
);

/// A label's link runs (`TextRun::link`) and what activates them.
#[derive(Default)]
pub struct LabelLinks {
    /// The runs the label shows, kept to map a character to its run.
    runs: Vec<runtime_shared::TextRun>,
    /// `TextOps::set_text_link_handler`'s callback. `None` leaves the label
    /// fully hit-transparent.
    handler: Option<Rc<dyn Fn(&str)>>,
    /// The link a mouse press went down on, until it comes up.
    pressed: StdRefCell<Option<String>>,
}

pub struct LabelIvars {
    /// The link runs and their handler.
    links: StdRefCell<LabelLinks>,
    /// The text's widest unbreakable run in points
    /// (`backend_apple_core::word_overflow`), `None` until measured after
    /// the text, its font or its line limit changes.
    widest_run: StdCell<Option<CGFloat>>,
    /// The frame layout last gave the label, before [`IdealystLabel::place`]
    /// widens it for a word that overflows; `None` until layout places it.
    box_frame: StdCell<Option<CGRect>>,
}

impl IdealystLabel {
    /// Create a hit-transparent display label configured like
    /// `+[NSTextField labelWithString:]` (non-editable, non-selectable, no
    /// bezel/border, transparent background). `create_text` applies the cell's
    /// wrap config + font/color styling on top, exactly as it did for the
    /// stock label.
    pub(crate) fn label_with_string(mtm: MainThreadMarker, s: &NSString) -> Retained<NSTextField> {
        let this = mtm.alloc::<Self>().set_ivars(LabelIvars {
            links: StdRefCell::new(LabelLinks::default()),
            widest_run: StdCell::new(None),
            box_frame: StdCell::new(None),
        });
        let this: Retained<Self> = unsafe { msg_send_id![super(this), initWithFrame: CGRect::default()] };
        // Swap in an `IdealystLabelCell` so author `padding_*` on a `text()`
        // node insets the drawn glyphs (see that type). Must happen BEFORE the
        // configuration below so `setStringValue:` etc. land on the new cell.
        let cell = IdealystLabelCell::new(mtm);
        unsafe {
            let _: () = msg_send![&this, setCell: &*cell];
            let _: () = msg_send![&this, setStringValue: s];
            let _: () = msg_send![&this, setEditable: false];
            let _: () = msg_send![&this, setSelectable: false];
            let _: () = msg_send![&this, setBordered: false];
            let _: () = msg_send![&this, setBezeled: false];
            let _: () = msg_send![&this, setDrawsBackground: false];
            // A hand-built cell starts at `Left`; `labelWithString:` and every
            // other backend start at the text's own direction.
            let _: () = msg_send![&this, setAlignment: NSTextAlignment::Natural.0];
        }
        // IdealystLabel IS-A NSTextField; expose it as the super type the rest
        // of the backend (measure_fn, MacosNode::Label) already speaks.
        Retained::into_super(this)
    }

    /// The widest unbreakable run of `label`'s text, or 0 for a label with
    /// a line limit (that one truncates in its box, as web clips it) or a
    /// field that is not an `IdealystLabel`. The measure fits the text at
    /// least this wide, so a word too long for its line stays whole.
    pub(crate) fn widest_run_of(label: &NSTextField) -> CGFloat {
        let ours: bool = unsafe { msg_send![label, isKindOfClass: Self::class()] };
        if !ours {
            return 0.0;
        }
        // SAFETY: checked above.
        let this = unsafe { &*(label as *const NSTextField as *const Self) };
        this.widest_run_if_wrapping()
    }

    fn widest_run_if_wrapping(&self) -> CGFloat {
        let lines: isize = unsafe { msg_send![self, maximumNumberOfLines] };
        if lines != 0 {
            return 0.0;
        }
        if let Some(w) = self.ivars().widest_run.get() {
            return w;
        }
        let text: Option<Retained<objc2_foundation::NSAttributedString>> =
            unsafe { msg_send_id![self, attributedStringValue] };
        let w = text.map_or(0.0, |t| {
            use backend_apple_core::word_overflow::{widest_line_width, widest_unbreakable_width};
            let widest = widest_unbreakable_width(&t);
            if widest == 0.0 {
                return 0.0;
            }
            // The cell sets its text inside a line-fragment padding, so a
            // run needs its own width plus that padding to fit a line. The
            // padding is the cell's one-line width less the text's.
            let unbounded = CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: CGSize { width: 10_000.0, height: 10_000.0 } };
            let cell: *mut AnyObject = unsafe { msg_send![self, cell] };
            let one_line: CGSize = unsafe { msg_send![cell, cellSizeForBounds: unbounded] };
            (widest + (one_line.width - widest_line_width(&t)).max(0.0)).ceil()
        });
        self.ivars().widest_run.set(Some(w));
        w
    }

    fn text_changed(&self) {
        self.ivars().widest_run.set(None);
        self.place();
        self.links_moved();
    }

    /// `own` accessibility children followed by one [`IdealystLinkElement`]
    /// per link rect.
    fn with_link_elements(
        &self,
        own: Option<Retained<objc2_foundation::NSArray<AnyObject>>>,
        handler: Rc<dyn Fn(&str)>,
    ) -> Retained<objc2_foundation::NSArray<AnyObject>> {
        let mut items: Vec<Retained<AnyObject>> = own.map(|a| a.to_vec_retained()).unwrap_or_default();
        for (target, words, rect) in self.link_rects() {
            let element = IdealystLinkElement::new(self, target, words, rect, handler.clone());
            items.push(Retained::into_super(Retained::into_super(element)));
        }
        objc2_foundation::NSArray::from_vec(items)
    }

    /// `label` as an `IdealystLabel`, when it is one.
    fn ours(label: &NSTextField) -> Option<&Self> {
        let ours: bool = unsafe { msg_send![label, isKindOfClass: Self::class()] };
        // SAFETY: checked above.
        ours.then(|| unsafe { &*(label as *const NSTextField as *const Self) })
    }

    /// Record the runs a styled label shows, so a point can be mapped to
    /// its link run. Called on every realization of the runs.
    pub(crate) fn set_link_runs(label: &NSTextField, runs: &[runtime_shared::TextRun]) {
        if let Some(this) = Self::ours(label) {
            this.ivars().links.borrow_mut().runs = runs.to_vec();
            this.links_moved();
        }
    }

    /// `TextOps::set_text_link_handler`: from now on the label takes the
    /// mouse over its link runs and calls `handler` with a run's target.
    pub(crate) fn set_link_handler(label: &NSTextField, handler: Rc<dyn Fn(&str)>) {
        if let Some(this) = Self::ours(label) {
            this.ivars().links.borrow_mut().handler = Some(handler);
            this.links_moved();
        }
    }

    /// The link rects changed (new text, font or frame): rebuild the hand
    /// cursor's rects.
    fn links_moved(&self) {
        if self.ivars().links.borrow().handler.is_none() {
            return;
        }
        unsafe {
            let window: Option<Retained<AnyObject>> = msg_send_id![self, window];
            if let Some(window) = window {
                let _: () = msg_send![&*window, invalidateCursorRectsForView: self];
            }
        }
    }

    fn event_point(&self, event: &NSEvent) -> CGPoint {
        unsafe {
            let in_window: CGPoint = msg_send![event, locationInWindow];
            msg_send![self, convertPoint: in_window, fromView: std::ptr::null::<NSView>()]
        }
    }

    /// Where the cell draws the text, in the label's coordinates, and the
    /// line-fragment padding it sets each line inside: the frame the cell
    /// is drawn in (the bounds), less the author padding
    /// (`IdealystLabelCell`), through the cell's own `titleRectForBounds:`.
    /// The padding is read the way [`Self::widest_run_if_wrapping`] reads
    /// it: the cell's one-line width less the text's own.
    fn text_rect(&self, text: &objc2_foundation::NSAttributedString) -> (CGRect, CGFloat) {
        let bounds: CGRect = unsafe { msg_send![self, bounds] };
        let cell: *mut AnyObject = unsafe { msg_send![self, cell] };
        if cell.is_null() {
            return (bounds, 0.0);
        }
        let is_label_cell: bool = unsafe { msg_send![cell, isKindOfClass: IdealystLabelCell::class()] };
        // SAFETY: checked to be an `IdealystLabelCell`.
        let i = if is_label_cell { unsafe { &*(cell as *const IdealystLabelCell) }.ivars().insets.get() } else { LabelInsets::default() };
        let inset = CGRect {
            origin: CGPoint { x: bounds.origin.x + i.left, y: bounds.origin.y + i.top },
            size: CGSize {
                width: (bounds.size.width - i.left - i.right).max(0.0),
                height: (bounds.size.height - i.top - i.bottom).max(0.0),
            },
        };
        let title: CGRect = unsafe { msg_send![cell, titleRectForBounds: inset] };
        let unbounded = CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: CGSize { width: 10_000.0, height: 10_000.0 } };
        let one_line: CGSize = unsafe { msg_send![cell, cellSizeForBounds: unbounded] };
        let padding = ((one_line.width - backend_apple_core::word_overflow::widest_line_width(text)) / 2.0).max(0.0);
        (title, padding)
    }

    /// The label's text laid out as the cell draws it, with the text rect
    /// and whether the view is flipped.
    fn text_layout(&self) -> Option<(backend_apple_core::text_links::TextLayout, CGRect, bool)> {
        let text: Option<Retained<objc2_foundation::NSAttributedString>> =
            unsafe { msg_send_id![self, attributedStringValue] };
        let text = text?;
        let (rect, padding) = self.text_rect(&text);
        let lines: isize = unsafe { msg_send![self, maximumNumberOfLines] };
        let layout = backend_apple_core::text_links::TextLayout::new(&text, rect.size.width, padding, lines.max(0) as usize)?;
        let flipped: bool = unsafe { msg_send![self, isFlipped] };
        Some((layout, rect, flipped))
    }

    /// The link target of the run under `point` (label coordinates).
    fn link_at(&self, point: CGPoint) -> Option<String> {
        let links = self.ivars().links.borrow();
        if !runtime_shared::styled_text::has_links(&links.runs) {
            return None;
        }
        let (layout, rect, flipped) = self.text_layout()?;
        // TextKit's origin is the text rect's top-left.
        let y = if flipped { point.y - rect.origin.y } else { rect.origin.y + rect.size.height - point.y };
        let index = layout.char_at(CGPoint { x: point.x - rect.origin.x, y })?;
        runtime_shared::styled_text::link_at_utf16(&links.runs, index).map(str::to_string)
    }

    /// Each link run's target, words and rects (label coordinates, one per
    /// line it wraps onto).
    fn link_rects(&self) -> Vec<(String, String, CGRect)> {
        let links = self.ivars().links.borrow();
        let ranges = runtime_shared::styled_text::link_ranges_utf16(&links.runs);
        if ranges.is_empty() {
            return Vec::new();
        }
        let Some((layout, rect, flipped)) = self.text_layout() else { return Vec::new() };
        let mut out = Vec::new();
        for (start, end, target) in ranges {
            let words: String = links
                .runs
                .iter()
                .find(|r| r.link.as_deref() == Some(target))
                .map(|r| r.text.clone())
                .unwrap_or_default();
            for r in layout.rects_for(start, end) {
                let y = if flipped {
                    rect.origin.y + r.origin.y
                } else {
                    rect.origin.y + rect.size.height - r.origin.y - r.size.height
                };
                out.push((
                    target.to_string(),
                    words.clone(),
                    CGRect { origin: CGPoint { x: rect.origin.x + r.origin.x, y }, size: r.size },
                ));
            }
        }
        out
    }

    /// Set the label's real frame from layout's box: the box itself, or,
    /// when a word is wider than the box's content width, the box widened
    /// to that word at its end edge (right, or left in a right-to-left
    /// layout). The word draws whole and overflows, as on web.
    ///
    /// Not drawn past the frame instead: an `NSView` draws clipped to its
    /// bounds. A background on such a label covers the widened box, where
    /// web's covers the box alone.
    fn place(&self) {
        let Some(mut frame) = self.ivars().box_frame.get() else { return };
        let cell: *mut AnyObject = unsafe { msg_send![self, cell] };
        let insets = if cell.is_null() {
            LabelInsets::default()
        } else {
            let is_label_cell: bool = unsafe { msg_send![cell, isKindOfClass: IdealystLabelCell::class()] };
            // SAFETY: checked to be an `IdealystLabelCell`.
            if is_label_cell { unsafe { &*(cell as *const IdealystLabelCell) }.ivars().insets.get() } else { LabelInsets::default() }
        };
        let content = (frame.size.width - insets.left - insets.right).max(0.0);
        let widest = self.widest_run_if_wrapping();
        let extra = (backend_apple_core::word_overflow::layout_width(content, widest, false) - content).max(0.0);
        if extra > 0.0 {
            frame.size.width += extra;
            let direction: isize = unsafe { msg_send![self, userInterfaceLayoutDirection] };
            if direction == 1 {
                frame.origin.x -= extra;
            }
        }
        let _: () = unsafe { msg_send![super(self), setFrame: frame] };
    }
}

declare_class!(
    /// One link run of an [`IdealystLabel`] as an accessibility element:
    /// the link role, the run's words as its label, its rect on screen, and
    /// a press action that activates the link. AppKit takes any object
    /// answering the `NSAccessibility` methods as a child, so this is a
    /// plain `NSObject`.
    pub(crate) struct IdealystLinkElement;

    unsafe impl ClassType for IdealystLinkElement {
        type Super = objc2_foundation::NSObject;
        type Mutability = mutability::MainThreadOnly;
        const NAME: &'static str = "IdealystLinkElement";
    }

    impl DeclaredClass for IdealystLinkElement {
        type Ivars = LinkElementIvars;
    }

    unsafe impl IdealystLinkElement {
        #[method(isAccessibilityElement)]
        fn is_accessibility_element(&self) -> bool {
            true
        }

        #[method_id(accessibilityRole)]
        fn accessibility_role(&self) -> Retained<NSString> {
            NSString::from_str("AXLink")
        }

        #[method_id(accessibilityLabel)]
        fn accessibility_label(&self) -> Retained<NSString> {
            NSString::from_str(&self.ivars().words)
        }

        #[method_id(accessibilityURL)]
        fn accessibility_url(&self) -> Option<Retained<AnyObject>> {
            let s = NSString::from_str(&self.ivars().target);
            unsafe { msg_send_id![objc2::class!(NSURL), URLWithString: &*s] }
        }

        #[method_id(accessibilityParent)]
        fn accessibility_parent(&self) -> Option<Retained<NSView>> {
            self.ivars().label.load().map(|l| Retained::into_super(Retained::into_super(Retained::into_super(l))))
        }

        /// The link's rect on screen, from its rect in the label.
        #[method(accessibilityFrame)]
        fn accessibility_frame(&self) -> CGRect {
            let Some(label) = self.ivars().label.load() else { return CGRect::default() };
            unsafe {
                let in_window: CGRect = msg_send![&*label, convertRect: self.ivars().rect, toView: std::ptr::null::<NSView>()];
                let window: Option<Retained<AnyObject>> = msg_send_id![&*label, window];
                match window {
                    Some(w) => msg_send![&*w, convertRectToScreen: in_window],
                    None => in_window,
                }
            }
        }

        #[method(accessibilityPerformPress)]
        fn accessibility_perform_press(&self) -> bool {
            (self.ivars().handler)(&self.ivars().target);
            true
        }
    }
);

pub(crate) struct LinkElementIvars {
    label: objc2::rc::Weak<IdealystLabel>,
    target: String,
    words: String,
    rect: CGRect,
    handler: Rc<dyn Fn(&str)>,
}

impl IdealystLinkElement {
    fn new(label: &IdealystLabel, target: String, words: String, rect: CGRect, handler: Rc<dyn Fn(&str)>) -> Retained<Self> {
        let mtm = MainThreadMarker::from(label);
        let this = mtm.alloc::<Self>().set_ivars(LinkElementIvars {
            label: objc2::rc::Weak::from(label),
            target,
            words,
            rect,
            handler,
        });
        unsafe { msg_send_id![super(this), init] }
    }
}

declare_class!(
    /// The `text_input` field (plain). Exists for ONE override:
    /// `viewDidMoveToWindow`, the attach notification the attach-safe
    /// `focus()` contract needs — a field focused before it had a window
    /// becomes first responder once it gets one (see `pending_focus`).
    /// Everything else is stock `NSTextField`; the framework's centering /
    /// chrome lives on the cell, as before.
    pub(crate) struct IdealystTextField;

    unsafe impl ClassType for IdealystTextField {
        type Super = NSTextField;
        type Mutability = mutability::MainThreadOnly;
        const NAME: &'static str = "IdealystTextField";
    }

    impl DeclaredClass for IdealystTextField {
        type Ivars = ();
    }

    unsafe impl IdealystTextField {
        #[method(viewDidMoveToWindow)]
        fn view_did_move_to_window(&self) {
            let _: () = unsafe { msg_send![super(self), viewDidMoveToWindow] };
            crate::imp::pending_focus::view_moved_to_window(self);
        }
    }
);

declare_class!(
    /// The `secure` `text_input` field — [`IdealystTextField`]'s
    /// `NSSecureTextField` twin (same single override), so a password field
    /// created `secure` keeps `NSSecureTextField`'s own behavior.
    pub(crate) struct IdealystSecureTextField;

    unsafe impl ClassType for IdealystSecureTextField {
        type Super = NSSecureTextField;
        type Mutability = mutability::MainThreadOnly;
        const NAME: &'static str = "IdealystSecureTextField";
    }

    impl DeclaredClass for IdealystSecureTextField {
        type Ivars = ();
    }

    unsafe impl IdealystSecureTextField {
        #[method(viewDidMoveToWindow)]
        fn view_did_move_to_window(&self) {
            let _: () = unsafe { msg_send![super(self), viewDidMoveToWindow] };
            crate::imp::pending_focus::view_moved_to_window(self);
        }
    }
);

pub(crate) struct TextViewIvars {
    /// Placeholder string, drawn by `drawRect:` in the text view's OWN text
    /// system (at `textContainerInset` + `lineFragmentPadding`) only while the
    /// view is empty — so it lands EXACTLY where the first typed glyph will,
    /// unlike an overlaid `NSTextField` (whose cell adds its own inset +
    /// centering). NSTextView has no native `placeholderString`.
    placeholder: StdRefCell<Option<Retained<NSString>>>,
    /// The placeholder's ink (`TextInputOps::update_text_area_placeholder_color`);
    /// `None` draws in AppKit's `placeholderTextColor`.
    placeholder_color: StdRefCell<Option<Retained<NSColor>>>,
    /// `StateBits::FOCUSED` driver, installed by `attach_states`. An NSTextView
    /// is its OWN editor (no field-editor cell), so we fire this from its
    /// first-responder transitions — the macOS analogue of the single-line
    /// field's cell focus hook. Drives the `state focused` border on the chrome
    /// container (the focus ring), matching web `:focus` + the Field component.
    focus_setter: StdRefCell<Option<Rc<dyn Fn(bool)>>>,
    /// The author's focus handler (`TextInputOps::set_text_input_focus_handler`
    /// on a `text_area` node), fired from the same transitions. Its own slot:
    /// the `FOCUSED` driver is installed separately and must not be replaced.
    author_focus: StdRefCell<Option<Rc<dyn Fn(bool)>>>,
}

declare_class!(
    /// `text_area` backing view: an `NSTextView` that draws a placeholder in its
    /// own `drawRect:` (AppKit's NSTextView, unlike NSTextField, has no
    /// `placeholderString`). Drawing it in the text view's own text system — at
    /// `textContainerInset` + `lineFragmentPadding` — lands it exactly where the
    /// first typed glyph will, matching web (`<textarea placeholder>`) / iOS. It
    /// also drives `StateBits::FOCUSED` from its first-responder transitions (the
    /// focus ring), since an NSTextView is its own editor.
    pub(crate) struct IdealystTextView;

    unsafe impl ClassType for IdealystTextView {
        type Super = NSTextView;
        type Mutability = mutability::MainThreadOnly;
        const NAME: &'static str = "IdealystTextView";
    }
    impl DeclaredClass for IdealystTextView {
        type Ivars = TextViewIvars;
    }
    unsafe impl IdealystTextView {
        // Draw the placeholder (when empty) in the text view's own coordinate
        // system, exactly where the first glyph would land.
        #[method(drawRect:)]
        fn draw_rect(&self, dirty: CGRect) {
            let _: () = unsafe { msg_send![super(self), drawRect: dirty] };
            self.draw_placeholder();
        }
        // The text system calls this after every content change (type, paste,
        // delete). Repaint so the placeholder shows/hides with emptiness.
        #[method(didChangeText)]
        fn did_change_text(&self) {
            let _: () = unsafe { msg_send![super(self), didChangeText] };
            let _: () = unsafe { msg_send![self, setNeedsDisplay: true] };
        }
        // Attach notification for the attach-safe `focus()` (see
        // `pending_focus`). AppKit sends it to every view in a subtree that
        // moves into a window, so the text view inside its scroll wrapper
        // gets it when the wrapper is inserted.
        #[method(viewDidMoveToWindow)]
        fn view_did_move_to_window(&self) {
            let _: () = unsafe { msg_send![super(self), viewDidMoveToWindow] };
            crate::imp::pending_focus::view_moved_to_window(self);
        }
        // A disabled `text_area` (`set_disabled` → not editable, not
        // selectable) must refuse focus. NSTextView keeps taking first
        // responder with both flags off (measured: `makeFirstResponder:`
        // still landed on it), so a disabled Textarea stayed focusable and
        // drew the focus ring. `makeFirstResponder:` does not consult
        // `acceptsFirstResponder` — it asks `becomeFirstResponder` — so the
        // refusal lives in BOTH: this one keeps it out of the Tab key-view
        // loop, `becomeFirstResponder` below refuses programmatic focus.
        // Inert only when it can neither edit nor select — a read-only but
        // selectable text view keeps accepting focus.
        #[method(acceptsFirstResponder)]
        fn accepts_first_responder(&self) -> bool {
            self.can_take_focus()
        }
        // An NSTextView is its OWN editor (no field-editor cell), so first-
        // responder transitions ARE the focus events. Drive `StateBits::FOCUSED`
        // from them so the chrome container's `state focused` border (the focus
        // ring) resolves — like the single-line Field.
        #[method(becomeFirstResponder)]
        fn become_first_responder(&self) -> bool {
            // Short-circuit: an inert text view refuses without asking super.
            let ok: bool =
                self.can_take_focus() && unsafe { msg_send![super(self), becomeFirstResponder] };
            if ok {
                if let Some(f) = self.ivars().focus_setter.borrow().as_ref() {
                    f(true);
                }
                let author = self.ivars().author_focus.borrow().clone();
                if let Some(f) = author {
                    f(true);
                }
                // A text area is `:focus-visible` on any focus.
                report_focus_within(self, true);
            }
            ok
        }
        #[method(resignFirstResponder)]
        fn resign_first_responder(&self) -> bool {
            let ok: bool = unsafe { msg_send![super(self), resignFirstResponder] };
            if ok {
                if let Some(f) = self.ivars().focus_setter.borrow().as_ref() {
                    f(false);
                }
                let author = self.ivars().author_focus.borrow().clone();
                if let Some(f) = author {
                    f(false);
                }
                report_focus_within(self, false);
            }
            ok
        }
    }
);

impl IdealystTextView {
    /// Whether this text view may take keyboard focus: unless `set_disabled`
    /// made it neither editable nor selectable.
    fn can_take_focus(&self) -> bool {
        let editable: bool = unsafe { msg_send![self, isEditable] };
        let selectable: bool = unsafe { msg_send![self, isSelectable] };
        editable || selectable
    }

    pub(crate) fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = mtm.alloc::<Self>();
        let this = this.set_ivars(TextViewIvars {
            placeholder: StdRefCell::new(None),
            placeholder_color: StdRefCell::new(None),
            focus_setter: StdRefCell::new(None),
            author_focus: StdRefCell::new(None),
        });
        unsafe { msg_send_id![super(this), init] }
    }

    /// Install the `StateBits::FOCUSED` driver (see the ivar).
    pub(crate) fn set_focus_setter(&self, setter: Rc<dyn Fn(bool)>) {
        *self.ivars().focus_setter.borrow_mut() = Some(setter);
    }

    /// Install / update / clear the placeholder text, then repaint. `mtm` is
    /// accepted for signature parity with the field path (unused — the
    /// placeholder is drawn, not a subview).
    pub(crate) fn set_placeholder(&self, _mtm: MainThreadMarker, text: Option<&str>) {
        *self.ivars().placeholder.borrow_mut() = match text {
            Some(t) if !t.is_empty() => Some(NSString::from_str(t)),
            _ => None,
        };
        let _: () = unsafe { msg_send![self, setNeedsDisplay: true] };
    }

    /// Set the placeholder's ink (`None`: AppKit's placeholder color).
    pub(crate) fn set_placeholder_color(&self, color: Option<Retained<NSColor>>) {
        *self.ivars().placeholder_color.borrow_mut() = color;
        let _: () = unsafe { msg_send![self, setNeedsDisplay: true] };
    }

    /// Repaint so the placeholder shows/hides against the current content.
    /// Called after a programmatic `setString:` (which doesn't fire
    /// `didChangeText`).
    pub(crate) fn sync_placeholder(&self) {
        let _: () = unsafe { msg_send![self, setNeedsDisplay: true] };
    }

    /// The placeholder, when one shows (set, and the view empty), with the
    /// attributes it draws in: the placeholder ink and the (restyled) input
    /// font, so it lines up with typed glyphs.
    fn shown_placeholder(&self) -> Option<(Retained<NSString>, Retained<AnyObject>)> {
        let ph = self.ivars().placeholder.borrow().clone()?;
        unsafe {
            let s: *mut NSString = msg_send![self, string];
            let len: usize = if s.is_null() { 0 } else { msg_send![s, length] };
            if len != 0 {
                return None;
            }
            // Muted system placeholder color; font = the (restyled) input font,
            // falling back to the system font so the attributes are never nil.
            let color: Retained<NSColor> = match self.ivars().placeholder_color.borrow().clone() {
                Some(c) => c,
                None => msg_send_id![objc2::class!(NSColor), placeholderTextColor],
            };
            let mut font: *mut AnyObject = msg_send![self, font];
            if font.is_null() {
                font = msg_send![objc2::class!(NSFont), systemFontOfSize: 13.0_f64];
            }
            // Attribute dictionary `{foreground: color, font: font}`. The runtime
            // values of `NSForegroundColorAttributeName` / `NSFontAttributeName`
            // are the stable AppKit strings `"NSColor"` / `"NSFont"` (objc2-app-kit
            // doesn't expose the NSAttributedString key statics in this build).
            let fg_key = NSString::from_str("NSColor");
            let font_key = NSString::from_str("NSFont");
            let objs: [*mut AnyObject; 2] = [Retained::as_ptr(&color) as *mut AnyObject, font];
            let keys: [*mut AnyObject; 2] = [
                Retained::as_ptr(&fg_key) as *mut AnyObject,
                Retained::as_ptr(&font_key) as *mut AnyObject,
            ];
            let dict: Option<Retained<AnyObject>> = msg_send_id![
                objc2::class!(NSDictionary),
                dictionaryWithObjects: objs.as_ptr(),
                forKeys: keys.as_ptr(),
                count: 2usize
            ];
            Some((ph, dict?))
        }
    }

    /// The width the text lays out in at view width `view_w`: less the
    /// container inset and line-fragment padding on each side.
    fn text_width(&self, view_w: CGFloat) -> CGFloat {
        unsafe {
            let inset: CGSize = msg_send![self, textContainerInset];
            let container: *mut AnyObject = msg_send![self, textContainer];
            let lfp: CGFloat = if container.is_null() { 0.0 } else { msg_send![container, lineFragmentPadding] };
            (view_w - 2.0 * (inset.width + lfp)).max(0.0)
        }
    }

    /// The placeholder's height wrapped at view width `view_w` (∞: one line),
    /// or `None` when none shows. The text area's measure takes the larger of
    /// this and its text's height (`text_area_content_height`), so a
    /// placeholder that wraps isn't clipped to the one line an empty text view
    /// measures.
    pub(crate) fn placeholder_height(&self, view_w: CGFloat) -> Option<CGFloat> {
        let (ph, attrs) = self.shown_placeholder()?;
        let width = if view_w.is_finite() && view_w < CGFloat::MAX { self.text_width(view_w) } else { CGFloat::MAX };
        // `NSStringDrawingUsesLineFragmentOrigin`: lay out as wrapped lines
        // in the width, the way `draw_placeholder` draws them.
        let rect: CGRect = unsafe {
            msg_send![
                &*ph,
                boundingRectWithSize: CGSize { width, height: CGFloat::MAX },
                options: NS_STRING_DRAWING_USES_LINE_FRAGMENT_ORIGIN,
                attributes: &*attrs,
                context: std::ptr::null_mut::<AnyObject>()
            ]
        };
        Some(rect.size.height.ceil())
    }

    /// Draw the placeholder (when the view is empty) where the layout manager
    /// places the first glyph, wrapped at the text width like typed text.
    fn draw_placeholder(&self) {
        let Some((ph, attrs)) = self.shown_placeholder() else { return };
        unsafe {
            let inset: CGSize = msg_send![self, textContainerInset];
            let container: *mut AnyObject = msg_send![self, textContainer];
            let lfp: CGFloat = if container.is_null() {
                0.0
            } else {
                msg_send![container, lineFragmentPadding]
            };
            let bounds: CGRect = msg_send![self, bounds];
            let rect = CGRect {
                origin: CGPoint { x: inset.width + lfp, y: inset.height },
                size: CGSize { width: self.text_width(bounds.size.width), height: CGFloat::MAX },
            };
            let _: () = msg_send![
                &*ph,
                drawWithRect: rect,
                options: NS_STRING_DRAWING_USES_LINE_FRAGMENT_ORIGIN,
                attributes: &*attrs,
                context: std::ptr::null_mut::<AnyObject>()
            ];
        }
    }
}

/// `NSStringDrawingUsesLineFragmentOrigin`: lay a string out as wrapped lines
/// from the rect's origin (without it AppKit draws one baseline-origin line).
const NS_STRING_DRAWING_USES_LINE_FRAGMENT_ORIGIN: isize = 1;

/// The placeholder height of a `text_area`'s inner [`IdealystTextView`] at view
/// width `view_w` ([`IdealystTextView::placeholder_height`]); `None` for any
/// other view or when no placeholder shows.
pub(crate) fn text_area_placeholder_height(view: &NSView, view_w: CGFloat) -> Option<CGFloat> {
    as_idealyst_text_view(view)?.placeholder_height(view_w)
}

/// Re-sync a `text_area`'s placeholder visibility against its current content,
/// if `view` is an [`IdealystTextView`]. Called after a programmatic
/// `setString:` (`update_text_area_value`), since that doesn't fire the text
/// system's `didChangeText` the typing path rides. No-op for any other view.
pub(crate) fn sync_text_area_placeholder(view: &NSView) {
    if let Some(tv) = as_idealyst_text_view(view) {
        tv.sync_placeholder();
    }
}

/// Set a `text_area`'s placeholder text if `view` is an [`IdealystTextView`];
/// no-op for any other view.
pub(crate) fn set_text_area_placeholder(view: &NSView, text: Option<&str>) {
    if let Some(tv) = as_idealyst_text_view(view) {
        // SAFETY: AppKit views are only touched on the main thread.
        tv.set_placeholder(unsafe { MainThreadMarker::new_unchecked() }, text);
    }
}

/// Set a `text_area`'s placeholder ink if `view` is an [`IdealystTextView`];
/// no-op for any other view.
pub(crate) fn set_text_area_placeholder_color(view: &NSView, color: Option<Retained<NSColor>>) {
    if let Some(tv) = as_idealyst_text_view(view) {
        tv.set_placeholder_color(color);
    }
}

/// Install a `text_area`'s `StateBits::FOCUSED` driver on `view` if it's the
/// inner [`IdealystTextView`]. Called by `attach_states` with the container's
/// inner text view so the focus ring lights when the field is edited. No-op for
/// any other view.
pub(crate) fn set_text_area_focus_setter(view: &NSView, setter: Rc<dyn Fn(bool)>) {
    if let Some(tv) = as_idealyst_text_view(view) {
        tv.set_focus_setter(setter);
    }
}

/// Install the author's focus handler on a `text_area`'s inner
/// [`IdealystTextView`]. `false` when `view` is not one.
pub(crate) fn set_text_area_author_focus(view: &NSView, handler: Rc<dyn Fn(bool)>) -> bool {
    match as_idealyst_text_view(view) {
        Some(tv) => {
            *tv.ivars().author_focus.borrow_mut() = Some(handler);
            true
        }
        None => false,
    }
}

/// Downcast `&NSView` → `&IdealystTextView` when the dynamic class matches.
fn as_idealyst_text_view(view: &NSView) -> Option<&IdealystTextView> {
    let is: bool = unsafe { msg_send![view, isKindOfClass: IdealystTextView::class()] };
    // SAFETY: dynamic class confirmed `IdealystTextView`.
    is.then(|| unsafe { &*(view as *const NSView as *const IdealystTextView) })
}

/// Per-side text inset in points (top, left, bottom, right).
#[derive(Clone, Copy, Default)]
pub(crate) struct LabelInsets {
    pub top: f64,
    pub left: f64,
    pub bottom: f64,
    pub right: f64,
}

pub(crate) struct CellIvars {
    insets: StdCell<LabelInsets>,
    /// Focus-state setter installed by `StyleOps::attach_states` (via
    /// [`set_text_field_focus_setter`]) for an editable field's cell. The cell
    /// fires `(true)` when its field editor engages (`editWithFrame:` /
    /// `selectWithFrame:`) and `(false)` on `endEditing:`, driving
    /// `StateBits::FOCUSED` so a `focused` style variant (the input focus ring)
    /// resolves. The control's begin/end-editing notifications AND its delegate
    /// proved unreliable for our framework-chromed field, but these cell methods
    /// are ALWAYS invoked (they position the field editor — that's how the caret
    /// stays centered), so they're the dependable focus hook. Unused by
    /// `IdealystLabelCell` (a non-editable label never edits).
    focus_setter: RefCell<Option<Rc<dyn Fn(bool)>>>,
    /// Cancelable-blur handler (see
    /// [`runtime_shared::primitives::text_input::BlurOutcome`]). The `FlippedView`
    /// outside-click handler consults it before resigning this field — `Keep`
    /// keeps focus. Also unused by `IdealystLabelCell`.
    blur_handler: RefCell<Option<BlurHandler>>,
    /// Author-facing focus notifier (`TextInputOps::set_text_input_focus_handler`).
    /// Fired `(true)` / `(false)` from the SAME cell edit/endEditing events that
    /// drive `focus_setter` — but this is the AUTHOR's `on_focus`, used by the
    /// idea-ui `Field` to light its bordered shell's ring for an adorned
    /// (borderless-input) layout. Distinct from `focus_setter` (the framework's
    /// internal `StateBits::FOCUSED` driver). Unused by `IdealystLabelCell`.
    author_focus: RefCell<Option<Rc<dyn Fn(bool)>>>,
    /// `NSTextAlignment` waiting for the current edit to end. Set by
    /// [`set_alignment_after_edit`]; unused by `IdealystLabelCell`.
    alignment_after_edit: StdCell<Option<isize>>,
    /// The placeholder's ink, for an editable field's cell. With one set,
    /// the cell holds an attributed placeholder of `placeholder_text` in its
    /// current font and this ink, rebuilt by [`apply_placeholder_ink`] when
    /// the ink, the text or the font changes: AppKit does not apply the
    /// cell's font to an attributed placeholder, and it draws the one set
    /// through `setPlaceholderAttributedString:` (an override of the getter
    /// is never asked). Unused by `IdealystLabelCell`.
    placeholder_color: RefCell<Option<Retained<NSColor>>>,
    /// The plain placeholder text last given to `setPlaceholderString:`,
    /// kept because `placeholderString` does not describe an attributed
    /// placeholder. Unused by `IdealystLabelCell`.
    placeholder_text: RefCell<Option<Retained<NSString>>>,
}

impl Default for CellIvars {
    fn default() -> Self {
        CellIvars {
            insets: StdCell::new(LabelInsets::default()),
            alignment_after_edit: StdCell::new(None),
            focus_setter: RefCell::new(None),
            blur_handler: RefCell::new(None),
            author_focus: RefCell::new(None),
            placeholder_color: RefCell::new(None),
            placeholder_text: RefCell::new(None),
        }
    }
}

// =========================================================================
// Shared logic for the framework's two editable text cells —
// `VCenterTextFieldCell` (plain) and `VCenterSecureTextFieldCell` (password).
// They differ ONLY in their ObjC superclass (`NSTextFieldCell` vs
// `NSSecureTextFieldCell`, the latter masking glyphs); every override below
// has byte-identical behavior, so the bodies delegate to these free helpers
// and the secure cell inherits the same vertical-centering, author insets,
// focus/blur event wiring, and chrome the plain cell has. This closes the
// former "secure field uses AppKit's stock cell" gap (no centering, no focus
// ring) — Rule #7: both backends' editable inputs converge in output.
// =========================================================================

/// The vertically-centered, horizontally-inset drawing rect for an editable
/// field cell. `base` is the superclass `drawingRectForBounds:` rect, `natural`
/// the one-line content size; horizontal sides inset by the author's
/// `padding_left/right`, vertical content centered in the padding-inflated box.
fn centered_drawing_rect(base: CGRect, natural: CGSize, i: LabelInsets) -> CGRect {
    let x = base.origin.x + i.left;
    let w = (base.size.width - i.left - i.right).max(0.0);
    let delta = base.size.height - natural.height;
    let (y, h) = if delta > 0.0 {
        (base.origin.y + delta / 2.0, natural.height)
    } else {
        (base.origin.y, base.size.height)
    };
    CGRect { origin: CGPoint { x, y }, size: CGSize { width: w, height: h } }
}

/// Drive a cell's focus listeners from its edit/endEditing events: BOTH the
/// framework's internal `focus_setter` (`StateBits::FOCUSED`) AND the author's
/// `on_focus` notifier.
///
/// DEFERRED to the next tick (and batched in one reactive `cycle`): both
/// listeners write signals that synchronously flush style Effects, and
/// `AppKit` calls these cell methods from inside `makeFirstResponder` — which
/// the app itself may invoke from WITHIN a reactive flush (a programmatic
/// `TextInputHandle::focus()`, the robot's `focus` verb, an effect-driven
/// autofocus). Firing synchronously there re-enters `apply_style` and aborts
/// ("RefCell already borrowed"). A real user click already arrives on a clean
/// run-loop turn, so deferring one tick is invisible there and makes every
/// other focus path safe. Cloned out of the `RefCell`s first (reentrancy).
/// Report keyboard focus entering (`true`) / leaving (`false`) `view` to the
/// `on_focus` handlers of `view` and every ancestor `FlippedView` — the
/// focus-within walk (web's bubbling `focusin`/`focusout`).
///
/// Called from every first-responder transition the backend observes:
/// pressable / link hosts, the text-field cells, the text area. Moving focus
/// between two descendants of one wrapper reports `false` (old responder
/// resigns) then `true` (new one becomes); the vocabulary dedups to
/// transitions, and both land on the same deferred turn in order.
///
/// Deferred one run-loop tick in a reactive `cycle`, as
/// `fire_focus_state` is: `makeFirstResponder:` can run inside a reactive
/// flush (programmatic focus, autofocus), and the author handler writes
/// signals — firing synchronously there aborts with "RefCell already
/// borrowed".
pub(crate) fn report_focus_within(view: &NSView, focused: bool) {
    let mut handlers: Vec<runtime_shared::FocusWithinHandler> = Vec::new();
    let flipped = FlippedView::class();
    let mut cur: *const NSView = view;
    while !cur.is_null() {
        // SAFETY: `cur` is `view` or a superview AppKit just returned; the
        // chain is retained by the window for this synchronous walk.
        let v: &NSView = unsafe { &*cur };
        let is_flipped: bool = unsafe { msg_send![v, isKindOfClass: flipped] };
        if is_flipped {
            let fv: &FlippedView = unsafe { &*(cur as *const FlippedView) };
            if let Some(h) = fv.ivars().focus_within_handler.borrow().clone() {
                handlers.push(h);
            }
        }
        cur = unsafe { msg_send![v, superview] };
    }
    if handlers.is_empty() {
        return;
    }
    runtime_shared::after_ms_detached(0, move || {
        runtime_shared::cycle(|| {
            for h in &handlers {
                h(focused);
            }
        });
    });
}

/// Write the alignment a style asked for during the edit that just ended.
fn cell_apply_alignment_after_edit<T: objc2::Message>(cell: &T, ivars: &CellIvars) {
    if let Some(alignment) = ivars.alignment_after_edit.take() {
        let _: () = unsafe { msg_send![cell, setAlignment: alignment] };
    }
}

/// Have `field`'s cell take `alignment` when its current edit ends, or clear what
/// was waiting with `None`. `setAlignment:` on the cell would abort the edit.
pub(crate) fn set_alignment_after_edit(field: &NSView, alignment: Option<isize>) {
    if let Some(ivars) = framework_cell_ivars(field) {
        ivars.alignment_after_edit.set(alignment);
    }
}

/// `endEditing:` hands the cell no view; its control view is the field.
fn cell_report_focus_left<T: objc2::Message>(cell: &T) {
    let control: *const NSView = unsafe { msg_send![cell, controlView] };
    if !control.is_null() {
        report_focus_within(unsafe { &*control }, false);
    }
}

fn cell_fire_focus(ivars: &CellIvars, on: bool) {
    let cb = ivars.focus_setter.borrow().clone();
    let author = ivars.author_focus.borrow().clone();
    if cb.is_none() && author.is_none() {
        return;
    }
    runtime_shared::after_ms_detached(0, move || {
        runtime_shared::cycle(|| {
            if let Some(cb) = cb {
                cb(on);
            }
            if let Some(author) = author {
                author(on);
            }
        });
    });
}

/// Whether a cell's installed blur handler permits blurring now (no handler →
/// allow; `Keep` → veto). Cloned out of the `RefCell` first (reentrancy).
fn cell_blur_allows(ivars: &CellIvars) -> bool {
    let cb = ivars.blur_handler.borrow().clone();
    match cb {
        Some(cb) => cb() != BlurOutcome::Keep,
        None => true,
    }
}

declare_class!(
    /// `NSTextFieldCell` subclass that draws its text inset by author
    /// `padding_*`.
    ///
    /// The framework's `StyleRules.padding_*` is applied by Taffy as the text
    /// node's padding rect, which grows the label's outer frame but does NOT
    /// push the glyphs in — `NSTextFieldCell` paints at `cellFrame.origin`, so
    /// `text(style = padding: 12)` rendered its glyphs flush in a corner with the
    /// padding space dumped on the opposite sides. Overriding
    /// `drawInteriorWithFrame:inView:` to inset the frame by the same padding
    /// puts the glyphs in the content rect — the macOS analogue of iOS's
    /// `IdealystLabel.drawText(in:)` inset.
    ///
    /// We intentionally do NOT touch `cellSizeForBounds:`: Taffy keeps the
    /// padding on the node (reserving the outer size) and hands the measure the
    /// content-box width, so the glyphs wrap to the same width they're drawn in.
    /// Inset only the drawing — sizing already accounts for the padding.
    pub(crate) struct IdealystLabelCell;

    unsafe impl ClassType for IdealystLabelCell {
        type Super = NSTextFieldCell;
        type Mutability = mutability::MainThreadOnly;
        const NAME: &'static str = "IdealystLabelCell";
    }

    impl DeclaredClass for IdealystLabelCell {
        type Ivars = CellIvars;
    }

    unsafe impl IdealystLabelCell {
        #[method(drawInteriorWithFrame:inView:)]
        fn draw_interior(&self, frame: CGRect, view: &NSView) {
            let i = self.ivars().insets.get();
            let inset = CGRect {
                origin: CGPoint {
                    x: frame.origin.x + i.left,
                    y: frame.origin.y + i.top,
                },
                size: CGSize {
                    width: (frame.size.width - i.left - i.right).max(0.0),
                    height: (frame.size.height - i.top - i.bottom).max(0.0),
                },
            };
            let _: () = unsafe { msg_send![super(self), drawInteriorWithFrame: inset, inView: view] };
        }
    }
);

impl IdealystLabelCell {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = mtm.alloc::<Self>();
        let this = this.set_ivars(CellIvars::default());
        let empty = NSString::from_str("");
        unsafe { msg_send_id![super(this), initTextCell: &*empty] }
    }

    /// Update the per-side text insets. Called by `apply_style` from the text
    /// node's `padding_*`. Repaints via the control view so the change shows
    /// without a relayout (`setNeedsDisplay:` is an `NSView` method — an
    /// `NSCell` redraws through its `controlView`).
    pub(crate) fn set_insets(&self, insets: LabelInsets) {
        self.ivars().insets.set(insets);
        let cv: *mut NSView = unsafe { msg_send![self, controlView] };
        if !cv.is_null() {
            let _: () = unsafe { msg_send![cv, setNeedsDisplay: true] };
        }
    }
}

/// Set per-side text insets on `label` if its cell is an [`IdealystLabelCell`].
/// `apply_style` calls this for every `MacosNode::Label` so author `padding_*`
/// on a `text()` node insets the glyphs. No-op for any other cell class.
pub(crate) fn set_label_insets(label: &NSView, insets: LabelInsets) {
    let cell: *mut NSTextFieldCell = unsafe { msg_send![label, cell] };
    if cell.is_null() {
        return;
    }
    let cls = IdealystLabelCell::class();
    let is_ours: bool = unsafe { msg_send![cell, isKindOfClass: cls] };
    if !is_ours {
        return;
    }
    // SAFETY: just confirmed the dynamic class is `IdealystLabelCell`.
    let cell: &IdealystLabelCell = unsafe { &*(cell as *const IdealystLabelCell) };
    cell.set_insets(insets);
}


// =========================================================================
// VCenterTextFieldCell — `NSTextFieldCell` that vertically centers its text.
// =========================================================================

declare_class!(
    /// `NSTextFieldCell` subclass that vertically centers its content within
    /// the cell bounds. AppKit's default cell TOP-aligns text, so an editable
    /// `text_input` whose style adds vertical padding (making the field taller
    /// than one line) renders its text / placeholder pinned to the top — see
    /// the search field in a sidebar. Overriding `drawingRectForBounds:` (the
    /// rect AppKit uses for BOTH drawing and positioning the field editor)
    /// centers the resting text, the placeholder, AND the caret while typing.
    /// Matches web / iOS, which center single-line input text.
    ///
    /// Also insets horizontally by the author's `padding_left/right` (set via
    /// [`set_text_field_insets`]) — AppKit paints text flush at the cell origin
    /// otherwise, so a styled input's text would touch the border. The vertical
    /// padding is handled by the centering, not an inset, so the text sits in
    /// the visual middle.
    pub(crate) struct VCenterTextFieldCell;

    unsafe impl ClassType for VCenterTextFieldCell {
        type Super = NSTextFieldCell;
        type Mutability = mutability::MainThreadOnly;
        const NAME: &'static str = "IdealystVCenterTextFieldCell";
    }

    impl DeclaredClass for VCenterTextFieldCell {
        type Ivars = CellIvars;
    }

    unsafe impl VCenterTextFieldCell {
        /// Keeps the plain text for [`apply_placeholder_ink`], which redraws
        /// it in the ink when one is set.
        #[method(setPlaceholderString:)]
        fn set_placeholder_string(&self, text: *mut NSString) {
            *self.ivars().placeholder_text.borrow_mut() = unsafe { Retained::retain(text) };
            let _: () = unsafe { msg_send![super(self), setPlaceholderString: text] };
            if self.ivars().placeholder_color.borrow().is_some() {
                apply_placeholder_ink(self, self.ivars());
            }
        }

        /// A restyle's font reaches an inked placeholder too.
        #[method(setFont:)]
        fn set_font(&self, font: *mut AnyObject) {
            let _: () = unsafe { msg_send![super(self), setFont: font] };
            if self.ivars().placeholder_color.borrow().is_some() {
                apply_placeholder_ink(self, self.ivars());
            }
        }

        #[method(drawingRectForBounds:)]
        fn drawing_rect_for_bounds(&self, bounds: CGRect) -> CGRect {
            let i = self.ivars().insets.get();
            let base: CGRect = unsafe { msg_send![super(self), drawingRectForBounds: bounds] };
            // The natural one-line content height for these bounds.
            let natural: CGSize = unsafe { msg_send![self, cellSizeForBounds: bounds] };
            centered_drawing_rect(base, natural, i)
        }

        // When the field is FOCUSED, AppKit hands the field editor (an NSText)
        // the cell frame, not `drawingRectForBounds:`, so the live text + caret
        // would top-align even though the resting placeholder centers. Re-frame
        // the editor to the same centered rect so typing stays centered too.
        #[method(editWithFrame:inView:editor:delegate:event:)]
        fn edit_with_frame(
            &self,
            frame: CGRect,
            view: &NSView,
            editor: &NSText,
            delegate: Option<&AnyObject>,
            event: Option<&NSEvent>,
        ) {
            let r: CGRect = unsafe { msg_send![self, drawingRectForBounds: frame] };
            let _: () = unsafe {
                msg_send![
                    super(self),
                    editWithFrame: r,
                    inView: view,
                    editor: editor,
                    delegate: delegate,
                    event: event
                ]
            };
            // Kill the SQUARE focus ring drawn during editing on top of our
            // rounded framework border. The field's `focusRingType` is None, but
            // a scrollable single-line field hosts its field editor inside an
            // NSScrollView, and the scroll view (and editor) draw their own ring.
            // None them both. 1 = NSFocusRingTypeNone — leaves only the themed
            // `focused` border (the cross-platform focus indicator).
            suppress_editor_focus_ring(editor);
            // The field editor just engaged → the field is focused.
            cell_fire_focus(self.ivars(), true);
            report_focus_within(view, true);
        }

        #[method(selectWithFrame:inView:editor:delegate:start:length:)]
        fn select_with_frame(
            &self,
            frame: CGRect,
            view: &NSView,
            editor: &NSText,
            delegate: Option<&AnyObject>,
            start: isize,
            length: isize,
        ) {
            let r: CGRect = unsafe { msg_send![self, drawingRectForBounds: frame] };
            let _: () = unsafe {
                msg_send![
                    super(self),
                    selectWithFrame: r,
                    inView: view,
                    editor: editor,
                    delegate: delegate,
                    start: start,
                    length: length
                ]
            };
            // Suppress the square editing focus ring (see `editWithFrame:`) so
            // only the rounded themed border shows.
            suppress_editor_focus_ring(editor);
            // Click-to-edit installs the field editor here → focused.
            cell_fire_focus(self.ivars(), true);
            report_focus_within(view, true);
        }

        // Editing ended (focus lost / committed) → clear FOCUSED.
        #[method(endEditing:)]
        fn end_editing(&self, editor: &NSText) {
            let _: () = unsafe { msg_send![super(self), endEditing: editor] };
            cell_apply_alignment_after_edit(self, self.ivars());
            cell_fire_focus(self.ivars(), false);
            cell_report_focus_left(self);
        }
    }
);

impl VCenterTextFieldCell {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = mtm.alloc::<Self>();
        let this = this.set_ivars(CellIvars::default());
        let empty = NSString::from_str("");
        unsafe { msg_send_id![super(this), initTextCell: &*empty] }
    }
}

declare_class!(
    /// Secure (password-masking) sibling of [`VCenterTextFieldCell`]. Its
    /// superclass is `NSSecureTextFieldCell` (so glyphs render as bullets),
    /// but every override is byte-identical to the plain cell — the bodies
    /// delegate to the same `centered_drawing_rect` / `cell_fire_focus`
    /// helpers. This gives a `secure` text input the SAME vertical centering,
    /// author insets, and focus/blur event wiring a plain input has, instead
    /// of AppKit's stock `NSSecureTextFieldCell` (which top-aligns and never
    /// fires our focus hook, so the themed focus border never appeared and the
    /// native bezel/ring showed through). Rule #7: a secure field converges in
    /// output with a plain one.
    pub(crate) struct VCenterSecureTextFieldCell;

    unsafe impl ClassType for VCenterSecureTextFieldCell {
        type Super = NSSecureTextFieldCell;
        type Mutability = mutability::MainThreadOnly;
        const NAME: &'static str = "IdealystVCenterSecureTextFieldCell";
    }

    impl DeclaredClass for VCenterSecureTextFieldCell {
        type Ivars = CellIvars;
    }

    unsafe impl VCenterSecureTextFieldCell {
        /// Keeps the plain text for [`apply_placeholder_ink`], which redraws
        /// it in the ink when one is set.
        #[method(setPlaceholderString:)]
        fn set_placeholder_string(&self, text: *mut NSString) {
            *self.ivars().placeholder_text.borrow_mut() = unsafe { Retained::retain(text) };
            let _: () = unsafe { msg_send![super(self), setPlaceholderString: text] };
            if self.ivars().placeholder_color.borrow().is_some() {
                apply_placeholder_ink(self, self.ivars());
            }
        }

        /// A restyle's font reaches an inked placeholder too.
        #[method(setFont:)]
        fn set_font(&self, font: *mut AnyObject) {
            let _: () = unsafe { msg_send![super(self), setFont: font] };
            if self.ivars().placeholder_color.borrow().is_some() {
                apply_placeholder_ink(self, self.ivars());
            }
        }

        #[method(drawingRectForBounds:)]
        fn drawing_rect_for_bounds(&self, bounds: CGRect) -> CGRect {
            let i = self.ivars().insets.get();
            let base: CGRect = unsafe { msg_send![super(self), drawingRectForBounds: bounds] };
            let natural: CGSize = unsafe { msg_send![self, cellSizeForBounds: bounds] };
            centered_drawing_rect(base, natural, i)
        }

        #[method(editWithFrame:inView:editor:delegate:event:)]
        fn edit_with_frame(
            &self,
            frame: CGRect,
            view: &NSView,
            editor: &NSText,
            delegate: Option<&AnyObject>,
            event: Option<&NSEvent>,
        ) {
            let r: CGRect = unsafe { msg_send![self, drawingRectForBounds: frame] };
            let _: () = unsafe {
                msg_send![
                    super(self),
                    editWithFrame: r,
                    inView: view,
                    editor: editor,
                    delegate: delegate,
                    event: event
                ]
            };
            suppress_editor_focus_ring(editor);
            cell_fire_focus(self.ivars(), true);
            report_focus_within(view, true);
        }

        #[method(selectWithFrame:inView:editor:delegate:start:length:)]
        fn select_with_frame(
            &self,
            frame: CGRect,
            view: &NSView,
            editor: &NSText,
            delegate: Option<&AnyObject>,
            start: isize,
            length: isize,
        ) {
            let r: CGRect = unsafe { msg_send![self, drawingRectForBounds: frame] };
            let _: () = unsafe {
                msg_send![
                    super(self),
                    selectWithFrame: r,
                    inView: view,
                    editor: editor,
                    delegate: delegate,
                    start: start,
                    length: length
                ]
            };
            suppress_editor_focus_ring(editor);
            cell_fire_focus(self.ivars(), true);
            report_focus_within(view, true);
        }

        #[method(endEditing:)]
        fn end_editing(&self, editor: &NSText) {
            let _: () = unsafe { msg_send![super(self), endEditing: editor] };
            cell_apply_alignment_after_edit(self, self.ivars());
            cell_fire_focus(self.ivars(), false);
            cell_report_focus_left(self);
        }
    }
);

impl VCenterSecureTextFieldCell {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = mtm.alloc::<Self>();
        let this = this.set_ivars(CellIvars::default());
        let empty = NSString::from_str("");
        unsafe { msg_send_id![super(this), initTextCell: &*empty] }
    }
}

/// Install a focus-state setter on a text input's framework cell (plain OR
/// secure) so the field drives `StateBits::FOCUSED` from its field-editor
/// engage/resign. The macOS analogue of the FlippedView state setter for
/// editable fields; no-op for any other cell (e.g. AppKit's stock cells).
pub(crate) fn set_text_field_focus_setter(field: &NSView, setter: Rc<dyn Fn(bool)>) {
    if let Some(iv) = framework_cell_ivars(field) {
        *iv.focus_setter.borrow_mut() = Some(setter);
    }
}

/// Install the cancelable-blur handler on a text input's framework cell (plain
/// OR secure). No-op for any non-framework cell.
pub(crate) fn set_text_field_blur_handler(field: &NSView, handler: BlurHandler) {
    if let Some(iv) = framework_cell_ivars(field) {
        *iv.blur_handler.borrow_mut() = Some(handler);
    }
}

/// Install the author-facing `on_focus` notifier on a text input's framework
/// cell (plain OR secure). Fired `(true)`/`(false)` from the cell's
/// edit/endEditing events alongside the framework `focus_setter`. No-op for any
/// non-framework cell. Backs `TextInputOps::set_text_input_focus_handler`.
pub(crate) fn set_text_field_author_focus(field: &NSView, handler: Rc<dyn Fn(bool)>) {
    if let Some(iv) = framework_cell_ivars(field) {
        *iv.author_focus.borrow_mut() = Some(handler);
    }
}

/// Whether `field` (an editing NSTextField) may blur now — consults its cell's
/// `on_blur`. `true` (allow) when it isn't our cell or has no handler. Used by
/// the [`FlippedView`] outside-click handler to honor a `Keep` veto.
pub(crate) fn text_field_blur_allows(field: &NSView) -> bool {
    match framework_cell_ivars(field) {
        Some(iv) => cell_blur_allows(iv),
        None => true,
    }
}

/// True when `view` or any superview is a [`FlippedView`] flagged by
/// `InputOps::mark_preserves_focus` — i.e. a press that landed here belongs
/// to a focus-preserving region (a combobox's anchored menu, an input
/// adornment) and must not resign the active field editor. Walked from the
/// pressed view because AppKit delivers `mouseDown:` to the deepest
/// hit-test view; the flag usually sits on a wrapping container.
pub(crate) fn subtree_preserves_focus(view: &FlippedView) -> bool {
    let cls = objc2::class!(IdealystFlippedView);
    let mut cur: *const AnyObject = view as *const FlippedView as *const AnyObject;
    unsafe {
        while !cur.is_null() {
            let is_flipped: bool = msg_send![&*cur, isKindOfClass: cls];
            if is_flipped {
                // SAFETY: dynamic class confirmed `IdealystFlippedView`.
                let fv: &FlippedView = &*(cur as *const FlippedView);
                if fv.ivars().preserves_focus.get() {
                    return true;
                }
            }
            cur = msg_send![&*cur, superview];
        }
    }
    false
}

/// Borrow the shared [`CellIvars`] of `field`'s cell if it's one of the
/// framework's editable cells — [`VCenterTextFieldCell`] (plain) or
/// [`VCenterSecureTextFieldCell`] (secure). `None` for any other cell class.
/// Both cells declare `type Ivars = CellIvars`, so a single borrow handle
/// covers focus/blur/insets regardless of the secure/plain split.
fn framework_cell_ivars(field: &NSView) -> Option<&CellIvars> {
    // Guard by RESPONDS-TO-SELECTOR before sending `cell`: a multi-line
    // `text_area` is backed by an `NSTextView`, which is NOT an `NSControl`
    // and has no `cell` method. Blind-sending `cell` to it aborts with
    // "invalid message send to -[NSTextView cell]: method not found". Every
    // text-input setter (focus/blur/insets/author-focus) funnels through here,
    // so the guard keeps `text_area` nodes a clean no-op rather than a crash.
    let responds: bool = unsafe { msg_send![field, respondsToSelector: objc2::sel!(cell)] };
    if !responds {
        return None;
    }
    let cell: *mut NSTextFieldCell = unsafe { msg_send![field, cell] };
    if cell.is_null() {
        return None;
    }
    unsafe {
        if msg_send![cell, isKindOfClass: VCenterTextFieldCell::class()] {
            // SAFETY: dynamic class confirmed `VCenterTextFieldCell`.
            Some((*(cell as *const VCenterTextFieldCell)).ivars())
        } else if msg_send![cell, isKindOfClass: VCenterSecureTextFieldCell::class()] {
            // SAFETY: dynamic class confirmed `VCenterSecureTextFieldCell`.
            Some((*(cell as *const VCenterSecureTextFieldCell)).ivars())
        } else {
            None
        }
    }
}

/// Give `cell` its inked placeholder: `ivars.placeholder_text` in the cell's
/// current font and `ivars.placeholder_color`, as an attributed placeholder.
/// With no ink, the attributed one is cleared and the plain text set again,
/// so AppKit draws its own. Calls `setPlaceholderString:` only on that path,
/// where the override does not call back here.
fn apply_placeholder_ink(cell: &NSTextFieldCell, ivars: &CellIvars) {
    let color = ivars.placeholder_color.borrow().clone();
    let text = ivars.placeholder_text.borrow().clone();
    unsafe {
        let _: () = msg_send![cell, setPlaceholderAttributedString: std::ptr::null::<AnyObject>()];
        let Some(color) = color else {
            let plain: *const NSString = text.as_deref().map_or(std::ptr::null(), |t| t as *const NSString);
            let _: () = msg_send![cell, setPlaceholderString: plain];
            return;
        };
        let Some(text) = text else { return };
        let mut font: *mut AnyObject = msg_send![cell, font];
        if font.is_null() {
            font = msg_send![objc2::class!(NSFont), systemFontOfSize: 13.0_f64];
        }
        let fg_key = NSString::from_str("NSColor");
        let font_key = NSString::from_str("NSFont");
        let objs: [*const AnyObject; 2] = [Retained::as_ptr(&color) as *const AnyObject, font];
        let keys: [*const AnyObject; 2] = [
            Retained::as_ptr(&fg_key) as *const AnyObject,
            Retained::as_ptr(&font_key) as *const AnyObject,
        ];
        let dict: *mut AnyObject = msg_send![
            objc2::class!(NSDictionary),
            dictionaryWithObjects: objs.as_ptr(),
            forKeys: keys.as_ptr(),
            count: 2usize
        ];
        let alloc: *mut AnyObject = msg_send![objc2::class!(NSAttributedString), alloc];
        let attributed: Option<Retained<AnyObject>> =
            Retained::from_raw(msg_send![alloc, initWithString: &*text, attributes: dict]);
        if let Some(a) = attributed {
            let _: () = msg_send![cell, setPlaceholderAttributedString: &*a];
        }
    }
}

/// Set a text input's placeholder ink (`None`: AppKit's own) on its
/// framework cell, and repaint. No-op for any other view.
pub(crate) fn set_text_field_placeholder_color(field: &NSView, color: Option<Retained<NSColor>>) {
    let cell: *mut NSTextFieldCell = unsafe { msg_send![field, cell] };
    if let Some(iv) = framework_cell_ivars(field) {
        *iv.placeholder_color.borrow_mut() = color;
        // SAFETY: `framework_cell_ivars` found a framework cell, so `cell` is one.
        apply_placeholder_ink(unsafe { &*cell }, iv);
        let _: () = unsafe { msg_send![field, setNeedsDisplay: true] };
    }
}

/// Push the author's `padding_*` into a text input's framework cell (plain OR
/// secure) so its text is inset from the border (AppKit otherwise paints
/// flush). The macOS analogue of `set_label_insets` for editable fields; no-op
/// for any other cell. Repaints via the field so the change shows without a
/// relayout.
pub(crate) fn set_text_field_insets(field: &NSView, insets: LabelInsets) {
    if let Some(iv) = framework_cell_ivars(field) {
        iv.insets.set(insets);
        let _: () = unsafe { msg_send![field, setNeedsDisplay: true] };
    }
}

/// Suppress the SQUARE focus ring AppKit draws while a field is editing. The
/// field's `focusRingType` is None, but the field editor (an NSTextView) is
/// hosted in an `_NSKeyboardFocusClipView` (the editor's superview) whose
/// `focusRingType` defaults to 0 (Default) — THAT draws the square ring around
/// its rectangular bounds, fighting the rounded framework `focused` border.
/// None the editor AND its clip-view superview (1 = NSFocusRingTypeNone),
/// leaving only the themed border as the focus indicator. Confirmed culprit via
/// a subtree dump — `_NSKeyboardFocusClipView frt=0`, everything else frt=1.
fn suppress_editor_focus_ring(editor: &NSText) {
    unsafe {
        let _: () = msg_send![editor, setFocusRingType: 1usize];
        let clip: *mut AnyObject = msg_send![editor, superview];
        if !clip.is_null() {
            let _: () = msg_send![clip, setFocusRingType: 1usize];
        }
    }
    // NB: we deliberately do NOT zero the field editor's `lineFragmentPadding`
    // / `textContainerInset`. `NSTextFieldCell` draws the RESTING placeholder
    // through the same text-layout machinery (which uses the default 5px
    // `lineFragmentPadding`), so the editing text must keep that same 5px or the
    // placeholder visibly jumps ~5px sideways the moment the field is focused.
    // (An earlier attempt to zero it was chasing a padding bug that was really
    // the `with_computed` single-slot overwrite — see field.rs.)
}

/// Swap `field`'s cell for a [`VCenterTextFieldCell`] so its text/placeholder
/// vertically centers, and standardize the field to FRAMEWORK-controlled chrome
/// — exactly like [`IdealystLabel::label_with_string`]: no native bezel/border
/// (the style's background + border draw it), so the macOS text input matches
/// web/iOS/Android instead of stacking AppKit's bezel inset on top of the
/// authored padding. Colors, font, and background still come from `apply_style`.
///
/// Call only on a NON-secure field — its glyphs render in cleartext. Use
/// [`vertically_center_secure_text_field`] for password masking.
pub(crate) fn vertically_center_text_field(mtm: MainThreadMarker, field: &NSTextField) {
    let centered = VCenterTextFieldCell::new(mtm);
    unsafe { apply_framework_field_chrome(field, &*centered) };
}

/// Secure (password-masking) sibling of [`vertically_center_text_field`]:
/// installs a [`VCenterSecureTextFieldCell`] so a `secure` text input gets the
/// SAME framework chrome, vertical centering, author insets, and focus/blur
/// wiring a plain field has — masking comes from the secure cell's superclass.
/// Replaces the former path that left a `secure` field on AppKit's stock
/// `NSSecureTextFieldCell` (top-aligned, native bezel/ring, no focus hook).
pub(crate) fn vertically_center_secure_text_field(mtm: MainThreadMarker, field: &NSTextField) {
    let centered = VCenterSecureTextFieldCell::new(mtm);
    unsafe { apply_framework_field_chrome(field, &*centered) };
}

/// Install `cell` on `field` and standardize the field to FRAMEWORK-controlled
/// chrome — exactly like [`IdealystLabel::label_with_string`]: no native
/// bezel/border (the style's background + border draw it), native focus ring
/// suppressed (a `focused` style variant is the cross-platform focus
/// indicator), single-line horizontally-scrolling editable text. Shared by the
/// plain and secure centering installers so the two converge byte-for-byte.
/// `cell` must be a [`VCenterTextFieldCell`] or [`VCenterSecureTextFieldCell`].
///
/// # Safety
/// `field` must be a valid `NSTextField` (or subclass) and `cell` a valid cell.
unsafe fn apply_framework_field_chrome<C: objc2::Message>(field: &NSTextField, cell: &C) {
    let _: () = msg_send![field, setCell: cell];
    // A hand-built cell starts at `Left`; an input starts at the text's own direction.
    let _: () = msg_send![field, setAlignment: NSTextAlignment::Natural.0];
    // Framework owns the chrome — drop AppKit's bezel (its inset is the
    // "extra padding" around the text) and let the style draw bg + border.
    let _: () = msg_send![field, setBordered: false];
    let _: () = msg_send![field, setBezeled: false];
    // Kill the native focus ring: with no bezel it draws as a SQUARE blue
    // outline that fights the style's rounded border. `NSFocusRingTypeNone`
    // = 1. (A focused style variant is the standardized, cross-platform way
    // to show focus; the native ring isn't.)
    let _: () = msg_send![field, setFocusRingType: 1usize];
    let _: () = msg_send![field, setEditable: true];
    let _: () = msg_send![field, setSelectable: true];
    // Single-line, horizontally scrolling editable text (the search-box shape).
    let _: () = msg_send![cell, setScrollable: true];
    let _: () = msg_send![cell, setUsesSingleLineMode: true];
}

/// Toggle an editable `NSTextField`'s secure-entry (password masking) mode
/// IN PLACE, preserving the `NSView` node identity the realized tree holds.
///
/// INVARIANT: secure entry on AppKit is a property of the *cell class*, not
/// a settable flag — `NSSecureTextField` is just an `NSTextField` whose cell
/// is an `NSSecureTextFieldCell`. Toggling at runtime therefore means a cell
/// swap, NOT a new view: the field's `NSView` is unchanged, so the realized
/// `MacosNode::View` handle stays valid and the controlled `value` carries
/// across the toggle. (Recreating the field would strand that node.)
///
/// The cell swap blanks the new cell, so the string value, placeholder,
/// themed colors, font, and alignment are read off the field first and written
/// back after. If the field is mid-edit (its window's first responder is the
/// field editor), first-responder is re-established so the field editor is
/// rebuilt in the right (secure / plain) mode and masking engages live.
///
/// Both modes use a framework centering cell ([`VCenterTextFieldCell`] /
/// [`VCenterSecureTextFieldCell`]), so a toggle keeps vertical-centering,
/// author insets, framework chrome, and focus/blur-event wiring on BOTH sides.
/// The cell swap blanks the new cell's ivars, so the installed focus setter,
/// blur handler, and insets are read off the old cell first and re-installed
/// after (otherwise a field toggled into/out of secure mode would silently
/// lose its themed focus border and padding).
///
/// DEVICE-VERIFY: the live field-editor re-establishment is AppKit behavior
/// that must be confirmed on a real Mac (toggle while the field is focused
/// and mid-typing).
pub(crate) fn set_text_field_secure(mtm: MainThreadMarker, field: &NSView, secure: bool) {
    unsafe {
        // Current mode = is the cell an NSSecureTextFieldCell?
        let secure_cls = objc2::class!(NSSecureTextFieldCell);
        let cell: *mut AnyObject = msg_send![field, cell];
        let is_secure: bool =
            !cell.is_null() && msg_send![cell, isKindOfClass: secure_cls];
        if is_secure == secure {
            return; // idempotent — already in the requested mode
        }

        // Save state the cell swap would drop (it lives on the cell).
        let value: *mut AnyObject = msg_send![field, stringValue];
        let placeholder: *mut AnyObject = msg_send![field, placeholderString];
        let text_color: *mut AnyObject = msg_send![field, textColor];
        let bg_color: *mut AnyObject = msg_send![field, backgroundColor];
        let draws_bg: bool = msg_send![field, drawsBackground];
        let font: *mut AnyObject = msg_send![field, font];
        let alignment: isize = msg_send![field, alignment];

        // The focus setter, blur handler, author on_focus, and author insets
        // live on the cell's ivars — the swap below blanks them, so carry them
        // across. Clone the Rc/handler out so the restore writes them onto the
        // NEW cell.
        let (carry_focus, carry_blur, carry_author, carry_insets, carry_ph_color, carry_ph_text) =
            match framework_cell_ivars(field) {
                Some(iv) => (
                    iv.focus_setter.borrow().clone(),
                    iv.blur_handler.borrow().clone(),
                    iv.author_focus.borrow().clone(),
                    Some(iv.insets.get()),
                    iv.placeholder_color.borrow().clone(),
                    iv.placeholder_text.borrow().clone(),
                ),
                None => (None, None, None, None, None, None),
            };

        // Is the field currently being edited? The window's first responder
        // is the shared field editor; its delegate is the field while it
        // owns editing.
        let window: *mut AnyObject = msg_send![field, window];
        let was_editing: bool = if window.is_null() {
            false
        } else {
            let fr: *mut AnyObject = msg_send![window, firstResponder];
            !fr.is_null() && {
                let deleg: *mut AnyObject = msg_send![fr, delegate];
                std::ptr::eq(deleg as *const AnyObject, field as *const NSView as *const AnyObject)
            }
        };

        // Install the matching framework centering cell (both re-apply the
        // chrome). The node IS an NSTextField, so the reinterpret is sound.
        let tf: &NSTextField = &*(field as *const NSView as *const NSTextField);
        if secure {
            vertically_center_secure_text_field(mtm, tf);
        } else {
            vertically_center_text_field(mtm, tf);
        }

        // Re-install the carried-over cell ivars onto the new cell.
        if carry_focus.is_some()
            || carry_blur.is_some()
            || carry_author.is_some()
            || carry_insets.is_some()
        {
            if let Some(iv) = framework_cell_ivars(field) {
                if carry_focus.is_some() {
                    *iv.focus_setter.borrow_mut() = carry_focus;
                }
                if carry_blur.is_some() {
                    *iv.blur_handler.borrow_mut() = carry_blur;
                }
                if carry_author.is_some() {
                    *iv.author_focus.borrow_mut() = carry_author;
                }
                if let Some(insets) = carry_insets {
                    iv.insets.set(insets);
                }
                if carry_ph_color.is_some() {
                    *iv.placeholder_color.borrow_mut() = carry_ph_color;
                }
            }
        }

        // Restore the carried-over state onto the new cell. The framework
        // cell's own copy of the text first: with an ink set, the field's
        // `placeholderString` does not describe the attributed placeholder.
        // The new cell's override re-inks it (its ink was restored above).
        if let Some(text) = carry_ph_text.as_deref() {
            let _: () = msg_send![field, setPlaceholderString: text];
        } else if !placeholder.is_null() {
            let _: () = msg_send![field, setPlaceholderString: placeholder];
        }
        if !font.is_null() {
            let _: () = msg_send![field, setFont: font];
        }
        if !text_color.is_null() {
            let _: () = msg_send![field, setTextColor: text_color];
        }
        let _: () = msg_send![field, setAlignment: alignment];
        let _: () = msg_send![field, setDrawsBackground: draws_bg];
        if !bg_color.is_null() {
            let _: () = msg_send![field, setBackgroundColor: bg_color];
        }
        if !value.is_null() {
            let _: () = msg_send![field, setStringValue: value];
        }

        // Rebuild the field editor in the new mode if we were editing.
        if was_editing && !window.is_null() {
            let _: () = msg_send![window, makeFirstResponder: field];
        }
    }
}

#[cfg(test)]
mod secure_cell_tests {
    use super::{centered_drawing_rect, LabelInsets, VCenterSecureTextFieldCell, VCenterTextFieldCell};
    use objc2::{msg_send, ClassType};
    use objc2_app_kit::{NSSecureTextFieldCell, NSTextField, NSTextFieldCell, NSTextView};
    use objc2_foundation::{CGPoint, CGRect, CGSize};

    // Regression: a `secure` text input on macOS used to keep AppKit's stock
    // `NSSecureTextFieldCell` — which top-aligns its text and draws the native
    // bezel + square focus ring, so the field looked thick/misaligned (the
    // reported bug) and never fired the framework focus hook (no themed focus
    // border). The fix routes secure fields through `VCenterSecureTextFieldCell`,
    // a SUBCLASS of `NSSecureTextFieldCell` (so bullet masking survives) that
    // shares the plain cell's centering + focus/blur wiring.
    //
    // The cell's live drawing/focus behavior needs a main-thread NSApplication +
    // a real field editor to exercise (the `cargo test` harness runs off the main
    // thread, so a `MainThreadOnly` cell can't be instantiated here) — that path
    // is verified by running the macOS app. These assertions pin the reachable,
    // deterministic guarantees: the class hierarchy (masking preserved, distinct
    // from the plain cell) and the shared centering math.

    #[test]
    fn secure_cell_subclasses_nssecuretextfieldcell_for_masking() {
        let secure = VCenterSecureTextFieldCell::class();
        let plain = VCenterTextFieldCell::class();
        // Masking comes from the secure superclass — losing it would print the
        // password in cleartext.
        let is_secure: bool =
            unsafe { msg_send![secure, isSubclassOfClass: NSSecureTextFieldCell::class()] };
        assert!(is_secure, "secure cell must subclass NSSecureTextFieldCell (bullet masking)");
        // Plain cell is a plain NSTextFieldCell and NOT a secure cell, so the
        // two never collapse into one (a plain field must never mask).
        let plain_is_textcell: bool =
            unsafe { msg_send![plain, isSubclassOfClass: NSTextFieldCell::class()] };
        let plain_is_secure: bool =
            unsafe { msg_send![plain, isSubclassOfClass: NSSecureTextFieldCell::class()] };
        assert!(plain_is_textcell, "plain cell stays an NSTextFieldCell");
        assert!(!plain_is_secure, "plain cell must NOT be a secure cell");
        // Distinct registered classes.
        assert!(!std::ptr::eq(secure, plain), "secure and plain cells are distinct classes");
    }

    #[test]
    fn both_cells_override_the_focus_centering_selectors() {
        // The overrides that wire vertical-centering + the FOCUSED state hook.
        // If a future change drops one from the secure cell, the secure field
        // regresses to top-aligned text / no themed focus border.
        let selectors = [
            objc2::sel!(drawingRectForBounds:),
            objc2::sel!(editWithFrame:inView:editor:delegate:event:),
            objc2::sel!(selectWithFrame:inView:editor:delegate:start:length:),
            objc2::sel!(endEditing:),
        ];
        for sel in selectors {
            for cls in [VCenterSecureTextFieldCell::class(), VCenterTextFieldCell::class()] {
                let responds: bool = unsafe { msg_send![cls, instancesRespondToSelector: sel] };
                assert!(responds, "cell {:?} must respond to {:?}", cls, sel);
            }
        }
    }

    #[test]
    fn centering_math_centers_one_line_in_a_padded_box() {
        // Shared by both cells: a one-line content (height 17) in a 40-tall box
        // with 8px horizontal insets sits centered vertically and inset
        // horizontally — the same result regardless of secure/plain.
        let base = CGRect {
            origin: CGPoint { x: 0.0, y: 0.0 },
            size: CGSize { width: 100.0, height: 40.0 },
        };
        let natural = CGSize { width: 100.0, height: 17.0 };
        let insets = LabelInsets { top: 0.0, left: 8.0, bottom: 0.0, right: 8.0 };
        let r = centered_drawing_rect(base, natural, insets);
        assert_eq!(r.origin.x, 8.0, "left inset applied");
        assert_eq!(r.size.width, 84.0, "width shrunk by left+right inset");
        assert_eq!(r.origin.y, (40.0 - 17.0) / 2.0, "content vertically centered");
        assert_eq!(r.size.height, 17.0, "content keeps its natural one-line height");
    }

    // Regression: a multi-line `text_area` is backed by an `NSTextView`, which
    // is NOT an `NSControl` and has no `cell` method. `framework_cell_ivars`
    // (the common path for every text-input focus/blur/insets setter) used to
    // blind-send `cell` to the view, aborting on a text_area with "invalid
    // message send to -[NSTextView cell]: method not found". The fix guards the
    // send with `respondsToSelector: cell`. This pins the AppKit contract that
    // guard relies on: NSTextView does NOT respond to `cell`, NSTextField does.
    // If either flips, the guard's premise is wrong and the crash could return.
    #[test]
    fn nstextview_does_not_respond_to_cell_but_nstextfield_does() {
        let textview_responds: bool = unsafe {
            msg_send![NSTextView::class(), instancesRespondToSelector: objc2::sel!(cell)]
        };
        assert!(
            !textview_responds,
            "NSTextView must NOT respond to `cell` — framework_cell_ivars guards on this \
             to keep text_area nodes a no-op instead of aborting"
        );
        let textfield_responds: bool = unsafe {
            msg_send![NSTextField::class(), instancesRespondToSelector: objc2::sel!(cell)]
        };
        assert!(
            textfield_responds,
            "NSTextField must respond to `cell` — single-line text inputs rely on reaching \
             their framework cell's focus/blur/insets ivars"
        );
    }

    // Regression: a programmatically-booted NSApplication ships with no main
    // menu, so the host had no Edit menu — and Cmd-A/C/V/X are dispatched as
    // Edit-menu key equivalents, not key bindings. A focused text control thus
    // never got select-all / copy / paste / cut (the "can't do normal textbox
    // functions" report). `host-appkit::install_main_menu` now wires an Edit
    // menu whose items target these `nil`-routed selectors. This pins the other
    // half of that contract — that an `NSTextView` (the text_area backing) DOES
    // implement them, so the responder-chain dispatch lands. (The live menu is
    // MainThreadOnly, so the wiring itself is verified by running the app; this
    // guards that the selectors it targets are the real, handled ones.)
    #[test]
    fn nstextview_handles_the_standard_editing_selectors() {
        for sel in [
            objc2::sel!(selectAll:),
            objc2::sel!(copy:),
            objc2::sel!(paste:),
            objc2::sel!(cut:),
        ] {
            let responds: bool =
                unsafe { msg_send![NSTextView::class(), instancesRespondToSelector: sel] };
            assert!(
                responds,
                "NSTextView must implement {:?} — the host Edit menu targets it via the \
                 responder chain to give a focused text_area that command",
                sel
            );
        }
    }

    #[test]
    fn centering_math_no_overflow_when_content_taller_than_box() {
        // Degenerate: content taller than bounds — must not produce a negative
        // offset/height (would push the caret off-screen).
        let base = CGRect {
            origin: CGPoint { x: 0.0, y: 0.0 },
            size: CGSize { width: 50.0, height: 10.0 },
        };
        let natural = CGSize { width: 50.0, height: 20.0 };
        let insets = LabelInsets::default();
        let r = centered_drawing_rect(base, natural, insets);
        assert_eq!(r.origin.y, 0.0, "no negative vertical offset");
        assert_eq!(r.size.height, 10.0, "clamped to the box height");
    }
}

/// Whether `view` holds keyboard focus: it is its window's first responder,
/// or (for an `NSTextField`) the window's field editor is editing on its
/// behalf.
pub(crate) fn holds_keyboard_focus(view: &NSView) -> bool {
    unsafe {
        let window: *mut AnyObject = msg_send![view, window];
        if window.is_null() {
            return false;
        }
        let first: *mut AnyObject = msg_send![window, firstResponder];
        if first.is_null() {
            return false;
        }
        let me = view as *const NSView as *mut AnyObject;
        if first == me {
            return true;
        }
        // NSTextField edits through the window's shared field editor (an
        // NSTextView whose delegate is the field), so the field itself is
        // never the first responder while it is being typed into.
        let is_text_view: bool = msg_send![first, isKindOfClass: objc2::class!(NSTextView)];
        if !is_text_view {
            return false;
        }
        let is_field_editor: bool = msg_send![first, isFieldEditor];
        if !is_field_editor {
            return false;
        }
        let delegate: *mut AnyObject = msg_send![first, delegate];
        delegate == me
    }
}

/// Hand first responder back to the window when it is `container` or a
/// view inside it. An `NSTextField` being typed into counts through the
/// window's field editor, which AppKit inserts inside the field and whose
/// delegate is the field. Used when a portal hides because its screen went
/// behind (`PortalOps::portal_focus_release`).
pub(crate) fn resign_focus_within(container: &NSView) {
    unsafe {
        let window: *mut AnyObject = msg_send![container, window];
        if window.is_null() {
            return;
        }
        let first: *mut AnyObject = msg_send![window, firstResponder];
        if first.is_null() {
            return;
        }
        let first_is_view: bool = msg_send![first, isKindOfClass: objc2::class!(NSView)];
        if !first_is_view {
            return;
        }
        let mut inside: bool = msg_send![first, isDescendantOf: container];
        if !inside {
            let is_text_view: bool = msg_send![first, isKindOfClass: objc2::class!(NSTextView)];
            if is_text_view {
                let is_field_editor: bool = msg_send![first, isFieldEditor];
                let delegate: *mut AnyObject = msg_send![first, delegate];
                if is_field_editor && !delegate.is_null() {
                    let delegate_is_view: bool = msg_send![delegate, isKindOfClass: objc2::class!(NSView)];
                    inside = delegate_is_view && msg_send![delegate, isDescendantOf: container];
                }
            }
        }
        if inside {
            let _: bool = msg_send![window, makeFirstResponder: std::ptr::null_mut::<AnyObject>()];
        }
    }
}

/// If `view` is focused ([`holds_keyboard_focus`]), hand first responder
/// back to the window. Used by `set_disabled`: AppKit does not drop focus
/// from a control that goes inert under the user, so a field disabled
/// mid-edit would keep its caret and keep taking keys.
pub(crate) fn resign_if_first_responder(view: &NSView) {
    if !holds_keyboard_focus(view) {
        return;
    }
    unsafe {
        let window: *mut AnyObject = msg_send![view, window];
        let _: bool = msg_send![window, makeFirstResponder: std::ptr::null_mut::<AnyObject>()];
    }
}

/// `NSEventType` raw values for the three mouse-button presses
/// (`NSEventTypeLeftMouseDown` / `RightMouseDown` / `OtherMouseDown`).
const NS_EVENT_LEFT_MOUSE_DOWN: usize = 1;
const NS_EVENT_RIGHT_MOUSE_DOWN: usize = 3;
const NS_EVENT_OTHER_MOUSE_DOWN: usize = 25;

/// Whether an `NSEventType` raw value is a mouse-button press.
fn is_pointer_press_event_type(t: usize) -> bool {
    matches!(t, NS_EVENT_LEFT_MOUSE_DOWN | NS_EVENT_RIGHT_MOUSE_DOWN | NS_EVENT_OTHER_MOUSE_DOWN)
}

/// Whether the event AppKit is dispatching right now is a mouse press — i.e.
/// a first-responder change is happening because the user CLICKED, not
/// because of Tab or code. `NSWindow` makes a clicked view first responder
/// from inside its `mouseDown:` dispatch, so `currentEvent` is that press.
/// (`NSEventType` is an `NSUInteger`: read as `usize`, never `u32`, or the
/// arm64 `msg_send!` encoding check aborts.)
fn current_event_is_pointer_press() -> bool {
    unsafe {
        let app: *mut AnyObject = msg_send![objc2::class!(NSApplication), sharedApplication];
        if app.is_null() {
            return false;
        }
        let event: *mut AnyObject = msg_send![app, currentEvent];
        if event.is_null() {
            return false;
        }
        let ty: usize = msg_send![event, type];
        is_pointer_press_event_type(ty)
    }
}

#[cfg(test)]
mod focus_visible_tests {
    use super::is_pointer_press_event_type;

    // Regression: clicking an idea-ui Button / Switch / segment on macOS made
    // it first responder, which fired `StateBits::FOCUSED` and drew the themed
    // focus ring — after every click, like a stuck "selected" state. A click
    // must not show focus; Tab must. The live first-responder path needs a
    // main-thread NSApp (the harness runs off it), so this pins the event
    // classification the gate rests on: mouse presses suppress the ring,
    // key-down (Tab) and the other event kinds do not.
    #[test]
    fn regression_click_focus_does_not_light_the_ring() {
        for press in [1usize, 3, 25] {
            assert!(is_pointer_press_event_type(press), "mouse press {press} suppresses the ring");
        }
        // keyDown (10), mouseUp (2), mouseMoved (5), appKitDefined (13).
        for other in [10usize, 2, 5, 13] {
            assert!(!is_pointer_press_event_type(other), "event type {other} shows the ring");
        }
    }
}

#[cfg(test)]
mod key_view_tests {
    use super::FlippedView;
    use objc2::{sel, ClassType};
    use objc2_app_kit::NSView;

    // Regression: idea-ui Buttons / Links render as custom `FlippedView`s, and
    // macOS never wired the Tab key-view loop — a focused Field never advanced,
    // and pressables were unreachable by keyboard (web makes them focusable
    // `<div role=button tabindex=0>`). The fix makes an interactive FlippedView
    // OVERRIDE the responder + key-view selectors so it participates like an
    // NSButton (accept first responder, FKA-gated key-view membership, focus
    // ring, Space/Return activation). Exercising the live keyboard behavior needs
    // a main-thread NSApp (the `cargo test` harness runs off the main thread), so
    // we pin the deterministic contract: these are OUR overrides, not NSView's
    // inherited defaults. An IMP identical to NSView's means the override was
    // dropped (the buggy, non-focusable state); a differing IMP proves it's live.
    #[test]
    fn interactive_flipped_view_overrides_key_view_selectors() {
        let sub = FlippedView::class();
        let sup = NSView::class();
        for s in [
            sel!(acceptsFirstResponder),
            sel!(canBecomeKeyView),
            sel!(becomeFirstResponder),
            sel!(resignFirstResponder),
            sel!(keyDown:),
            sel!(drawFocusRingMask),
        ] {
            let sub_imp = sub.instance_method(s).map(|m| m.implementation());
            let sup_imp = sup.instance_method(s).map(|m| m.implementation());
            assert!(sub_imp.is_some(), "FlippedView must respond to {s:?}");
            assert_ne!(
                sub_imp, sup_imp,
                "FlippedView must OVERRIDE {s:?} (not inherit NSView's) for Tab focus/activation"
            );
        }
    }
}

#[cfg(test)]
mod anchor_hit_tests {
    //! A reactive anchor's `hitTest:` against REAL `NSView`s — the
    //! macOS half of what `newcore-ios-smoke` checks on the simulator.
    //! `hitTest:` is geometry only, so it runs without a window.
    //!
    //! The tree hangs under a plain, UNFLIPPED `NSView` root: `hitTest:`
    //! takes its point in the superview's space, and for a view with no
    //! superview AppKit reads it unflipped — so a `FlippedView` tested as
    //! the root sees `(x, y)` as `(x, height - y)`. `hit` takes the
    //! parent's own flipped coordinates and converts.
    use super::FlippedView;
    use objc2::rc::Retained;
    use objc2::{msg_send, msg_send_id};
    use objc2_app_kit::NSView;
    use objc2_foundation::{CGPoint, CGRect, CGSize, MainThreadMarker};

    const SIZE: f64 = 200.0;

    fn view(x: f64, y: f64, w: f64, h: f64) -> Retained<FlippedView> {
        let v = FlippedView::new(unsafe { MainThreadMarker::new_unchecked() });
        let _: () = unsafe {
            msg_send![&v, setFrame: CGRect::new(CGPoint::new(x, y), CGSize::new(w, h))]
        };
        v
    }

    fn same(a: Option<&Retained<NSView>>, b: &FlippedView) -> bool {
        a.map_or(false, |a| {
            std::ptr::eq(&**a as *const NSView, b as *const FlippedView as *const NSView)
        })
    }

    /// A `SIZE`pt flipped parent under an unflipped root, holding an
    /// earlier sibling in its top-left corner and, above it in z-order,
    /// the anchor with one child at `(100, 100)`. `anchor_size` is the
    /// anchor's own frame: the ancestor's full box (what `apply_frames`
    /// gives a contents node) or a corner too small to hold the child.
    fn tree(
        anchor_size: f64,
    ) -> (
        Retained<NSView>,
        Retained<FlippedView>,
        Retained<FlippedView>,
        Retained<FlippedView>,
        Retained<FlippedView>,
    ) {
        let root: Retained<NSView> = unsafe {
            let alloc: *mut objc2::runtime::AnyObject = msg_send![objc2::class!(NSView), alloc];
            let frame = CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(SIZE, SIZE));
            let init: *mut objc2::runtime::AnyObject = msg_send![alloc, initWithFrame: frame];
            Retained::from_raw(init.cast()).expect("NSView")
        };
        let parent = view(0.0, 0.0, SIZE, SIZE);
        let sibling = view(0.0, 0.0, 50.0, 50.0);
        let anchor = view(0.0, 0.0, anchor_size, anchor_size);
        let child = view(100.0, 100.0, 50.0, 50.0);
        let _: () = unsafe { msg_send![&anchor, addSubview: &*child] };
        let _: () = unsafe { msg_send![&parent, addSubview: &*sibling] };
        let _: () = unsafe { msg_send![&parent, addSubview: &*anchor] };
        let _: () = unsafe { msg_send![&root, addSubview: &*parent] };
        (root, parent, sibling, anchor, child)
    }

    /// Hit-test `(x, y)` given in the parent's FLIPPED space.
    fn hit(root: &NSView, x: f64, y: f64) -> Option<Retained<NSView>> {
        unsafe { msg_send_id![root, hitTest: CGPoint::new(x, SIZE - y)] }
    }

    /// Regression: an anchor sized to its ancestor's box is a full-size
    /// view stacked above every earlier sibling, and a plain view there
    /// answers `hitTest:` for its whole frame — so a button that shared a
    /// parent with a later `when`/`for` took no clicks. The control shows
    /// AppKit doing exactly that; the flag makes the anchor step aside.
    #[test]
    fn regression_full_size_anchor_no_longer_shadows_an_earlier_sibling() {
        let (root, _parent, sibling, anchor, _child) = tree(SIZE);
        assert!(same(hit(&root, 25.0, 25.0).as_ref(), &anchor), "control: a plain view shadows");
        anchor.set_layout_transparent();
        assert!(same(hit(&root, 25.0, 25.0).as_ref(), &sibling));
    }

    /// The other half of "no frame check on self": a child that lies
    /// outside the anchor's own frame is still reached. An unclipped plain
    /// view reaches it too ([`overflow_hit_test`], CSS's rule); a clipping
    /// one doesn't, which is the control.
    #[test]
    fn regression_anchor_reaches_a_child_outside_its_own_frame() {
        let (root, parent, _sibling, anchor, child) = tree(50.0);
        assert!(same(hit(&root, 125.0, 125.0).as_ref(), &child), "an unclipped view's overflow takes the click");
        let _: () = unsafe { msg_send![&*anchor, setWantsLayer: true] };
        let layer: Retained<objc2::runtime::NSObject> = unsafe { msg_send_id![&*anchor, layer] };
        let _: () = unsafe { msg_send![&layer, setMasksToBounds: true] };
        assert!(same(hit(&root, 125.0, 125.0).as_ref(), &parent), "control: a clipping view hides it");
        let _: () = unsafe { msg_send![&layer, setMasksToBounds: false] };
        anchor.set_layout_transparent();
        assert!(same(hit(&root, 125.0, 125.0).as_ref(), &child));
    }

    /// A point over the anchor with nothing under it resolves to the
    /// parent, as if the anchor were not there; its child is still found.
    #[test]
    fn transparent_anchor_reaches_children_and_never_answers_for_itself() {
        let (root, parent, _sibling, anchor, child) = tree(SIZE);
        anchor.set_layout_transparent();
        assert!(same(hit(&root, 125.0, 125.0).as_ref(), &child));
        let got = hit(&root, 150.0, 25.0);
        assert!(!same(got.as_ref(), &anchor), "the anchor answered for itself");
        assert!(same(got.as_ref(), &parent));
    }
}
