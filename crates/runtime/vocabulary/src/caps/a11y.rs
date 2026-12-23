//! Accessibility, per-frame animation writes, and dev-time
//! introspection / geometry / screenshots.

use runtime_shared::accessibility::{AccessibilityProps, AccessibilityTree, LiveRegionPriority, Role};
use runtime_shared::animation::AnimProp;
use runtime_shared::introspect::NativeNode;
use runtime_shared::primitives::portal::ViewportRect;
use runtime_shared::Screenshot;
use runtime_scene::Host;

/// The accessibility surface that does NOT live on `create_*` prop
/// bags: reactive prop-bag replacement, live-region announcements, and
/// the GPU-backend parallel semantics tree. Serves a pressable's
/// `a11y_state` binding (`mount_pressable`), the presence placeholder's
/// bag, and the `announce()` free function's installer.
pub trait A11yOps: Host {
    /// Replace the accessibility prop bag on an existing node.
    /// `inferred_role` is the primitive's default role, so update
    /// resolves the same role as create.
    #[allow(unused_variables)]
    fn update_accessibility(
        &mut self,
        node: &Self::Node,
        a11y: &AccessibilityProps,
        inferred_role: Option<Role>,
    ) {
        // default: no-op
    }

    /// Post a one-shot live-region announcement (no focus target).
    #[allow(unused_variables)]
    fn announce_for_accessibility(&mut self, msg: &str, priority: LiveRegionPriority) {
        // default: no-op
    }

    /// GPU/canvas backends: snapshot the parallel semantics tree.
    /// Native widget backends return `None`.
    fn dump_accessibility_tree(&self) -> Option<AccessibilityTree> {
        None
    }
}

/// Per-frame animated property writes from `AnimatedValue` listeners.
/// Serves `runtime_shared::animation::binding` (through handles) and the
/// backends' fast property-write paths.
pub trait AnimationOps: Host {
    /// Per-frame write of an animated scalar property.
    #[allow(unused_variables)]
    fn set_animated_f32(&mut self, node: &Self::Node, prop: AnimProp, value: f32) {
        // default: no-op
    }

    /// Per-frame write of an animated color (`[r, g, b, a]` sRGB,
    /// channels in `0..=1`).
    #[allow(unused_variables)]
    fn set_animated_color(&mut self, node: &Self::Node, prop: AnimProp, value: [f32; 4]) {
        // default: no-op
    }
}

/// Dev/robot-facing geometry and introspection: frames in three
/// coordinate systems, native render-tree reads, and real-surface
/// screenshots. Serves the robot verbs (`frame`,
/// `absolute_frame`, `device_frame`, `introspect_native`,
/// `capture_screenshot`) and overlay anchoring.
pub trait IntrospectionOps: Host {
    /// Whether the backend has released this node before scene teardown
    /// deregisters it. Missing geometry alone can also mean a live node
    /// awaiting layout. A temporarily detached node is still live.
    fn is_released(&self, _node: &Self::Node) -> bool { false }

    /// True during a live stylesheet interpolation on this node. Backends
    /// that snap styles (including static renderers) have nothing to wait for.
    fn style_transition_active(&self, _node: &Self::Node) -> bool { false }

    /// Node's rect in its parent's coordinate system.
    #[allow(unused_variables)]
    fn frame(&self, node: &Self::Node) -> Option<ViewportRect> {
        None
    }

    /// Node's rect in window/viewport coordinates (logical px).
    #[allow(unused_variables)]
    fn absolute_frame(&self, node: &Self::Node) -> Option<ViewportRect> {
        None
    }

    /// Node's rect in physical device-screen pixels (OS-level input
    /// injection).
    #[allow(unused_variables)]
    fn device_frame(&self, node: &Self::Node) -> Option<ViewportRect> {
        None
    }

    /// Whether the toolkit shows `node`: attached to a window, not hidden
    /// (itself or an ancestor), not fully transparent. The robot's
    /// `visible` is this AND a non-empty laid-out box (the rule Playwright
    /// uses), clipped by every ancestor whose [`content_clip`](Self::content_clip)
    /// is [`ContentClip::Hidden`]. `None` = this backend can't tell, and
    /// the robot falls back on the box alone.
    #[allow(unused_variables)]
    fn is_shown(&self, node: &Self::Node) -> Option<bool> {
        None
    }

    /// Whether `node` holds keyboard focus now, read from the toolkit at
    /// call time (the DOM's `document.activeElement`, …) — the robot's
    /// `focused` for a text field. A query, not a replay of the field's
    /// focus notifications: a browser whose window is not the OS's focused
    /// window (a headless test run, a background tab) moves
    /// `document.activeElement` on `element.focus()` but fires no `focus`
    /// event until the window is focused, so the notifications alone would
    /// report a focused field unfocused. `None` = this backend can't tell,
    /// and the robot falls back on the field's focus notifications.
    #[allow(unused_variables)]
    fn is_focused(&self, node: &Self::Node) -> Option<bool> {
        None
    }

    /// Whether `node` cuts its descendants' drawing at its own bounds, read
    /// from the live native object (CSS `overflow`, `clipsToBounds` /
    /// `masksToBounds`, a scroller's viewport). The robot intersects an
    /// element's box with each registered ancestor that clips to report
    /// `visible_frame`, and an element a [`ContentClip::Hidden`] ancestor
    /// cuts away entirely is not visible. `None` = this backend can't
    /// tell, and the node is treated as not clipping.
    #[allow(unused_variables)]
    fn content_clip(&self, node: &Self::Node) -> Option<ContentClip> {
        None
    }

    /// Whether [`introspect_native`](Self::introspect_native) works here. The
    /// robot registers the read only where it does, so a check of the native
    /// widget skips on a backend without one and retries a `None` on a backend
    /// with one.
    fn supports_native_introspection(&self) -> bool {
        false
    }

    /// Read the platform-native render tree rooted at `node` — values
    /// from the live native object, never echoed from style structs. `None` =
    /// not laid out yet.
    #[allow(unused_variables)]
    fn introspect_native(&self, node: &Self::Node) -> Option<NativeNode> {
        None
    }

    /// Note that `node` is a framework-primitive root (introspection
    /// boundary walk).
    #[allow(unused_variables)]
    fn note_introspection_root(&self, node: &Self::Node) {}

    /// Whether [`capture_screenshot`](Self::capture_screenshot) works here.
    fn supports_screenshot(&self) -> bool {
        false
    }

    /// Capture the real rendered surface as PNG bytes, delivered via
    /// `done` (sync backends invoke it inline).
    #[allow(unused_variables)]
    fn capture_screenshot(&self, done: Box<dyn FnOnce(Result<Screenshot, String>)>) {
        done(Err("screenshot capture is not supported on this backend".into()));
    }

    /// Whether the topmost view at `(x, y)` — logical px in
    /// [`absolute_frame`](Self::absolute_frame)'s space, in `node`'s
    /// window — is `node` or one of its descendants: whether a real tap
    /// there would reach it, or something on top (an overlay, a scrim, a
    /// sibling drawn later) would take it. Honors `pointer_events`.
    /// `None` = this backend can't tell.
    #[allow(unused_variables)]
    fn hit_contains(&self, node: &Self::Node, x: f32, y: f32) -> Option<bool> {
        None
    }

    /// Real platform input for `node`'s window: the pointer `steps` (in
    /// [`absolute_frame`](Self::absolute_frame)'s space) as events the
    /// toolkit receives the way it receives a user's — hit testing,
    /// gesture recognizers, the native disabled state, the app pointer
    /// sink. `None` = this backend can't synthesize input.
    ///
    /// Returns the injection rather than performing it: the robot runs it
    /// after releasing the backend borrow, because delivering an event
    /// runs author code that may borrow the backend itself (as a real
    /// event, which arrives with nothing borrowed, can). An injection may
    /// deliver synchronously or queue the events for the toolkit's own
    /// event loop; the robot's callers wait for the effect either way.
    #[allow(unused_variables)]
    fn native_pointer(&self, node: &Self::Node, steps: &[PointerStep]) -> Option<NativeInjection> {
        None
    }

    /// Real platform key input for `node`'s window: `press` as a key down
    /// and up the toolkit receives the way it receives a user's, delivered
    /// to whatever holds keyboard focus there (the robot focuses the target
    /// element first) — a focused field's own editing and `on_key_down`,
    /// the app-level key source, Escape-to-dismiss, the platform's text
    /// path for a typed character. `None` = this backend can't synthesize
    /// key input, and the robot dispatches the press through the
    /// framework's own key paths instead.
    ///
    /// Returned as an injection, like
    /// [`native_pointer`](Self::native_pointer), for the same reason: the
    /// delivery runs author code that may borrow the backend.
    #[allow(unused_variables)]
    fn native_key(&self, node: &Self::Node, press: &super::KeyPress) -> Option<NativeInjection> {
        None
    }

    /// Move keyboard focus in `node`'s window to the next (`forward`) or
    /// previous focusable element, in the platform's own focus order —
    /// what Tab / Shift+Tab does there. The robot's key dispatch (a backend
    /// without [`native_key`](Self::native_key)) runs it for an unconsumed
    /// Tab. `None` = the backend can't move focus, and Tab moves nothing.
    ///
    /// Returned as an injection, like [`native_key`](Self::native_key):
    /// moving focus fires the elements' focus and blur handlers, which are
    /// author code that may borrow the backend.
    #[allow(unused_variables)]
    fn move_focus(&self, node: &Self::Node, forward: bool) -> Option<NativeInjection> {
        None
    }

    /// Whether the platform's shortcut modifier is Command (Meta) — what a
    /// robot `ControlOrMeta` resolves to. Apple platforms by default; the
    /// web backend asks the browser which OS it runs on.
    fn shortcut_modifier_is_meta(&self) -> bool {
        runtime_shared::host::platform().is_apple()
    }

    /// Resize the window holding `node` so its content area — what the
    /// app's viewport reports — is `width × height` logical px: the
    /// robot's `set_viewport`. `None` = the app cannot size its own
    /// window on this platform (a browser tab, a phone screen), and the
    /// robot reports the verb unsupported.
    ///
    /// Returned as an injection, like
    /// [`native_pointer`](Self::native_pointer): the resize runs layout and
    /// the viewport push, which borrow the backend, so the robot runs it
    /// after releasing its own borrow. The new size reaches the viewport
    /// signal through the backend's ordinary resize path, synchronously or
    /// on the toolkit's next configure; callers wait for it.
    #[allow(unused_variables)]
    fn resize_window(&self, node: &Self::Node, width: f32, height: f32) -> Option<NativeInjection> {
        None
    }

    /// Turn the screen holding `node` to `orientation`, as a person turns
    /// the device: the robot's `set_orientation`. The app's interface
    /// rotates and the viewport takes the turned size through the
    /// backend's ordinary rotation path. `None` = the app can't turn its
    /// screen here, and the robot reports the verb unsupported: a desktop
    /// window or a browser tab resizes instead, and an Android app can only
    /// request an orientation, which a large screen answers by letterboxing
    /// the app (`idealyst test` turns an Android display over adb).
    ///
    /// An injection, run after the robot releases its backend borrow, as
    /// [`resize_window`](Self::resize_window) is; callers wait for the new
    /// size.
    #[allow(unused_variables)]
    fn set_orientation(&self, node: &Self::Node, orientation: ScreenOrientation) -> Option<NativeInjection> {
        None
    }

    /// The scroll position and range of a scroller the toolkit scrolls —
    /// `node` itself ([`ScrollTarget::Node`]: a `scroll_view`, a list's own
    /// scroller, a web element whose CSS `overflow` scrolls), or the
    /// scroller OUTSIDE the app's tree that holds `node`
    /// ([`ScrollTarget::Host`]: the web page itself — the document, or an
    /// element above the mount point). The robot's `scroll_into_view`
    /// walks every registered ancestor for the first and the root for the
    /// second, so an element is reached through scrollers no `scroll_view`
    /// declared. `None` = not a scroller, or this backend can't tell (a
    /// native window does not scroll, so `Host` is `None` off the web).
    #[allow(unused_variables)]
    fn scroll_port(&self, node: &Self::Node, target: ScrollTarget) -> Option<ScrollPort> {
        None
    }

    /// Move the scroller [`scroll_port`](Self::scroll_port) reports to the
    /// offset `(x, y)` (logical px, clamped by the toolkit). Returned as an
    /// injection, like [`native_pointer`](Self::native_pointer): a scroll
    /// fires the scroller's own notifications (`on_scroll`, AppKit's
    /// `reflectScrolledClipView:`), whose effects borrow the backend.
    /// `None` = this backend can't move it.
    #[allow(unused_variables)]
    fn set_scroll_offset(&self, node: &Self::Node, target: ScrollTarget, x: f32, y: f32) -> Option<NativeInjection> {
        None
    }

    /// The soft-keyboard kind the toolkit holds for text field `node`, read
    /// back from the native widget (the web's `inputmode`, UIKit's
    /// `keyboardType`, Android's `inputType`) — the robot's
    /// `native_keyboard`, beside the kind the author asked for. `None` =
    /// the platform has no soft keyboard, or the read failed.
    #[allow(unused_variables)]
    fn keyboard_kind(&self, node: &Self::Node) -> Option<runtime_shared::primitives::text_input::KeyboardKind> {
        None
    }

    /// `node`'s visual style as the toolkit resolved it — the browser's
    /// `getComputedStyle`, where CSS (state pseudo-classes, `@media`,
    /// inheritance, preminted classes) decides what the framework never
    /// resolves itself. `None` = the robot reports the rules the framework
    /// resolved and handed the backend, which on a backend that receives
    /// fully resolved rules (every native one) IS the applied style.
    #[allow(unused_variables)]
    fn computed_style(&self, node: &Self::Node) -> Option<ResolvedStyle> {
        None
    }
}

/// Which scroller [`IntrospectionOps::scroll_port`] means.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScrollTarget {
    /// The node itself.
    Node,
    /// The scroller outside the app's tree holding the node: the web page.
    Host,
}

/// A scroller's position and range ([`IntrospectionOps::scroll_port`]),
/// logical px.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrollPort {
    /// The current offset.
    pub x: f32,
    pub y: f32,
    /// The largest offset on each axis; `0` on an axis that does not
    /// scroll (its content fits, or the scroller doesn't scroll that way).
    pub max_x: f32,
    pub max_y: f32,
    /// The part of the window the scroller shows its content in, in
    /// [`IntrospectionOps::absolute_frame`]'s space — its box less borders
    /// and scroll bars. `None` = the robot uses the node's own box.
    pub port: Option<ViewportRect>,
}

impl ScrollPort {
    /// `(x, y)` held to the range, `0` to `max` on each axis: the offset a
    /// clamping `ScrollOps::set_node_scroll` writes. A backend whose
    /// toolkit takes any offset (UIKit's `setContentOffset:`, AppKit's
    /// `scrollToPoint:`) clamps with this, so every backend lands where a
    /// DOM `scrollTop` write does.
    pub fn clamp(&self, x: f32, y: f32) -> (f32, f32) {
        (x.clamp(0.0, self.max_x.max(0.0)), y.clamp(0.0, self.max_y.max(0.0)))
    }
}

#[cfg(test)]
mod scroll_port_tests {
    use super::ScrollPort;

    fn port(max_x: f32, max_y: f32) -> ScrollPort {
        ScrollPort { x: 0.0, y: 0.0, max_x, max_y, port: None }
    }

    /// A restored offset past the end of shorter content stops at the end.
    #[test]
    fn clamp_holds_an_offset_to_the_range() {
        assert_eq!(port(0.0, 260.0).clamp(0.0, 500.0), (0.0, 260.0), "past the end");
        assert_eq!(port(0.0, 260.0).clamp(0.0, 120.0), (0.0, 120.0), "inside the range");
        assert_eq!(port(80.0, 0.0).clamp(-5.0, 40.0), (0.0, 0.0), "before the start, and an axis that doesn't scroll");
        assert_eq!(port(-3.0, 10.0).clamp(4.0, 4.0), (0.0, 4.0), "a negative range reads as none");
    }
}

/// A node's resolved visual style — what the robot's `get_style` reports
/// ([`IntrospectionOps::computed_style`]). Absent fields: the style doesn't
/// set it (framework rules), or the toolkit has no value for it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ResolvedStyle {
    /// Text color, sRGB `[r, g, b, a]` in `0..=1`.
    pub color: Option<[f32; 4]>,
    /// Background color, sRGB `[r, g, b, a]` in `0..=1`.
    pub background: Option<[f32; 4]>,
    pub opacity: Option<f32>,
    /// Logical px.
    pub font_size: Option<f32>,
    /// CSS weight, `100..=900`.
    pub font_weight: Option<u16>,
    pub italic: Option<bool>,
    pub font_family: Option<String>,
    pub underline: Option<bool>,
    pub line_through: Option<bool>,
    /// `"left"`, `"center"`, `"right"` or `"justify"`.
    pub text_align: Option<String>,
    /// Logical px (the top edge's, when the edges differ).
    pub border_width: Option<f32>,
    pub border_color: Option<[f32; 4]>,
    /// Logical px (the top-left corner's).
    pub corner_radius: Option<f32>,
}

/// How a node clips its descendants ([`IntrospectionOps::content_clip`]),
/// named after the CSS `overflow` values it corresponds to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContentClip {
    /// Descendants draw outside the node's bounds.
    Visible,
    /// Descendants are cut at the node's bounds, and nothing brings the
    /// cut part into view: what is outside is not visible.
    Hidden,
    /// A scroller: descendants are cut at its viewport, but scrolling
    /// brings them in, so what is outside is visible, only not in the
    /// viewport.
    Scroll,
}

/// One step of a [`IntrospectionOps::native_pointer`] gesture: the primary
/// button (or one finger) going down, moving while down, or lifting — or a
/// mouse moving with no button held ([`PointerStepPhase::Hover`]), or a
/// secondary-button click ([`PointerStepPhase::SecondaryClick`]) — at
/// `(x, y)` logical px in the window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PointerStep {
    pub phase: PointerStepPhase,
    pub x: f32,
    pub y: f32,
}

/// See [`PointerStep`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PointerStepPhase {
    Down,
    Move,
    Up,
    /// The pointer moves to the point with no button held: what drives
    /// hover (`on_hover`, the `state hovered` style). Touch backends have
    /// no hovering pointer and answer `None` for a gesture containing it.
    Hover,
    /// The secondary (right) mouse button pressed and released at the
    /// point: a context click, delivered as the platform delivers a user's
    /// (`rightMouseDown:`/`rightMouseUp:`, `WM_RBUTTONDOWN`/`UP`, a
    /// `button: 2` pointer sequence and `contextmenu`). It reaches touch
    /// handlers as a `PointerButton::Secondary` `Began`. Touch backends
    /// have no secondary button and answer `None` for a gesture
    /// containing it; their context gesture is a long press.
    SecondaryClick,
}

/// Which way up a screen is: [`IntrospectionOps::set_orientation`].
/// Portrait is taller than wide, landscape wider than tall — the side the
/// device turned to is the platform's choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScreenOrientation {
    Portrait,
    Landscape,
}

impl ScreenOrientation {
    /// `"portrait"` / `"landscape"`: the robot verb's spelling.
    pub fn name(self) -> &'static str {
        match self {
            ScreenOrientation::Portrait => "portrait",
            ScreenOrientation::Landscape => "landscape",
        }
    }

    /// The inverse of [`name`](Self::name).
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "portrait" => Some(ScreenOrientation::Portrait),
            "landscape" => Some(ScreenOrientation::Landscape),
            _ => None,
        }
    }

    /// The orientation a `width × height` viewport has: portrait unless
    /// it is wider than tall.
    pub fn of(width: f32, height: f32) -> Self {
        if width > height { ScreenOrientation::Landscape } else { ScreenOrientation::Portrait }
    }
}

/// A prepared [`IntrospectionOps::native_pointer`] injection; `Err` says
/// why the platform refused it.
pub type NativeInjection = Box<dyn FnOnce() -> Result<(), String>>;
