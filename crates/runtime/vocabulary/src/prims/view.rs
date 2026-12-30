//! Container payloads: `view`, `pressable`, `scroll_view`.

use std::rc::Rc;

use runtime_shared::accessibility::AccessibilityTraits;
use runtime_shared::primitives::scroll_view::{ScrollAxis, ScrollViewHandle};
use runtime_shared::primitives::key::KeyDownHandler;
use runtime_shared::{
    FileDropHandler, FocusWithinHandler, HoverHandler, KeyUpHandler, PressableHandle, SafeAreaSides, TextHandler,
    TouchHandler, ViewHandle, WheelHandler,
};
use runtime_world::Value;

use crate::a11y_prop::A11yProp;
use crate::style_attach::StyleProp;

/// The `view` primitive — plain container.
///
/// `is_container` marks a container-query containment context
/// (`StyleOps::mark_container`); there is no native inline-size feedback
/// loop on top yet (see the crate docs' known gaps).
pub struct ViewPrim {
    /// Robot/automation anchor (`test_id = …`). Always present so the
    /// builder setter compiles in every build; read only by the
    /// `robot`-feature registration in the mount handler.
    pub test_id: Option<crate::TestId>,
    pub style: Option<StyleProp>,
    /// `None`: no edge is padded. The three boxed live flags keep this
    /// payload within the per-row size pin (`tests/payload_sizes.rs`).
    pub safe_area: Option<Box<Value<SafeAreaSides>>>,
    pub on_touch: Option<TouchHandler>,
    pub on_wheel: Option<Box<WheelHandler>>,
    pub on_hover: Option<HoverHandler>,
    /// Keyboard focus entered (`true`) / left (`false`) this view or a
    /// descendant — `InputOps::install_focus_handler`.
    pub on_focus: Option<FocusWithinHandler>,
    /// A keyboard focus target (`focusable = …`): a tab stop, focused by a
    /// press — `InputOps::set_focusable`. The key, text and own-focus
    /// handlers below are installed only on a view that has this.
    pub focusable: Option<Box<Value<bool>>>,
    /// Key presses while this view holds focus — `InputOps::install_key_handlers`.
    pub on_key_down: Option<KeyDownHandler>,
    /// Key releases while this view holds focus.
    pub on_key_up: Option<KeyUpHandler>,
    /// Text put in while this view holds focus; makes it a text client —
    /// `InputOps::install_text_handler`.
    pub on_text: Option<TextHandler>,
    /// This view's own focus (not focus-within) — `InputOps::install_own_focus_handler`.
    pub on_focus_change: Option<FocusWithinHandler>,
    pub on_file_drop: Option<Box<FileDropHandler>>,
    pub preserves_focus: Option<Box<Value<bool>>>,
    /// The view acts as a control for the phones' blank-tap keyboard
    /// dismissal — `InputOps::mark_keeps_keyboard`. Fixed at mount.
    pub keeps_keyboard: bool,
    pub is_container: bool,
    /// `Some` for a `keyboard_avoiding_view`: the backend keeps this view's
    /// content clear of the soft keyboard (`SafeAreaOps::mark_keyboard_avoiding`).
    pub keyboard_avoid: Option<Box<KeyboardAvoidProp>>,
    pub a11y: A11yProp,
    pub ref_fill: Option<Box<dyn FnOnce(ViewHandle)>>,
    /// The `on_mount` hooks, run after `ref_fill` and never on a host whose
    /// [`HostOutput`](crate::caps::HostOutput) is `Document` (SSR, email).
    pub on_mount: Option<Box<dyn FnOnce(ViewHandle)>>,
    /// The in-page anchor props, boxed: few views carry them, and the
    /// repeat fast path copies a `ViewPrim` per row
    /// (`tests/payload_sizes.rs` pins its size).
    pub anchor: Option<Box<ViewAnchor>>,
}

/// A `keyboard_avoiding_view`'s settings, each live.
pub struct KeyboardAvoidProp {
    pub behavior: Value<runtime_shared::KeyboardAvoidBehavior>,
    pub animated: Value<bool>,
}

impl Default for KeyboardAvoidProp {
    fn default() -> Self {
        let d = runtime_shared::KeyboardAvoid::default();
        KeyboardAvoidProp { behavior: Value::Const(d.behavior), animated: Value::Const(d.animated) }
    }
}

/// A view's in-page anchor (`view(anchor = "team", scroll_margin_top = 8.0)`).
#[derive(Default)]
pub struct ViewAnchor {
    /// The anchor's name: a link or `navigate()` to `path#team` scrolls the
    /// nearest vertical scroller to this view (`handlers::nav_anchor`).
    /// Fixed at mount. `None` (only a margin was set): not an anchor.
    pub name: Option<String>,
    /// Gap kept above this view when it is scrolled to as an anchor, in
    /// logical px (CSS `scroll-margin-top`). Adds to the scroller's
    /// `scroll_padding_top`.
    pub scroll_margin_top: Option<Value<f32>>,
}

/// The `pressable` primitive — tappable container. `disabled` drives
/// both the backend's `set_disabled` and the handler-level press-block
/// flag (a bare pressable is not a native form control, so the callback
/// must be blocked uniformly).
pub struct PressablePrim {
    /// Robot/automation anchor (`test_id = …`). Always present so the
    /// builder setter compiles in every build; read only by the
    /// `robot`-feature registration in the mount handler.
    pub test_id: Option<crate::TestId>,
    pub on_press: Rc<dyn Fn()>,
    /// Which moment of a pointer press fires `on_press`: the release
    /// (default) or the down. Picks `PressableOps::create_pressable` or
    /// `create_pressable_on_down` at mount.
    pub activation: Value<runtime_shared::PressActivation>,
    /// Pointer-enter/leave notifications (`true` on enter), installed
    /// through the same `InputOps::install_hover_handler` as a view's.
    pub on_hover: Option<HoverHandler>,
    /// Keyboard focus entered (`true`) / left (`false`) this pressable
    /// or a descendant, as on a view.
    pub on_focus: Option<FocusWithinHandler>,
    pub disabled: Option<Value<bool>>,
    /// Live accessibility state (checked, expanded, selected, …), ORed onto
    /// `a11y.traits` and re-sent through `A11yOps::update_accessibility` when
    /// it changes. The node stays put, so keyboard focus survives; rebuilding
    /// the element to change a trait would drop it.
    pub a11y_state: Option<Value<AccessibilityTraits>>,
    pub preserves_focus: Value<bool>,
    pub style: Option<StyleProp>,
    pub a11y: A11yProp,
    pub ref_fill: Option<Box<dyn FnOnce(PressableHandle)>>,
}

/// The `scroll_view` primitive. Safe-area
/// opt-in routes through the *contentInset* path
/// (`apply_scroll_view_safe_area_inset`), the one place it diverges from
/// `view`.
pub struct ScrollViewPrim {
    /// Robot/automation anchor (`test_id = …`). Always present so the
    /// builder setter compiles in every build; read only by the
    /// `robot`-feature registration in the mount handler.
    pub test_id: Option<crate::TestId>,
    /// Which axes scroll. `on_scroll` reports both offsets on every
    /// axis; a fixed axis's offset stays 0.
    pub axis: ScrollAxis,
    pub on_scroll: Option<Rc<dyn Fn(f32, f32)>>,
    /// Called when the reader arrives within `end_reached_threshold` of
    /// the end of the scroll axis — once per arrival, not per event. A
    /// [`ScrollAxis::Both`] scroller's end is its bottom
    /// ([`ScrollAxis::end_axis_is_horizontal`]).
    ///
    /// This exists because `on_scroll` cannot answer it. An offset says
    /// where the reader is, and "how much is left" needs the viewport
    /// and the content extent too, neither of which an app can measure.
    ///
    /// Answered by the iOS, Android, web, macOS, Linux and Windows
    /// backends. On the GPU backend the default
    /// `ScrollOps::observe_scroll_end` is a no-op and this never fires,
    /// so a list that ONLY grows this way stops growing rather than
    /// degrading to something.
    pub on_end_reached: Option<Rc<dyn Fn()>>,
    /// How close to the end counts as arriving, in logical px. `0`
    /// means the very end; a screenful is the usual choice for
    /// prefetching a list so the next page is there before the reader
    /// is.
    pub end_reached_threshold: Value<f32>,
    /// Safe-area treatment, as a THREE-state value.
    ///
    /// - `None` — the author said nothing. The backend is not called and
    ///   the platform default stands (on iOS, UIKit's
    ///   `contentInsetAdjustmentBehavior = .automatic`).
    /// - `Some(sides)` — the author opted in for those sides.
    /// - `Some(SafeAreaSides::NONE)` — the author opted OUT explicitly.
    ///   The scroller bleeds edge to edge and owns its own content
    ///   offset.
    ///
    /// The third state is the reason this is an `Option` rather than a
    /// bare `SafeAreaSides`. The backends have always implemented the
    /// opt-out — `apply_scroll_view_safe_area_inset` maps an empty
    /// `sides` to "never adjust" — but with a bare set there was no way
    /// to REACH it: an empty set was indistinguishable from silence, the
    /// call was skipped, and the platform default survived. That made a
    /// container's inset depend on whether some ancestor scroller
    /// happened to span the window, which is not a property anything
    /// declares.
    pub safe_area: Option<Value<SafeAreaSides>>,
    /// Whether the scroller may travel past its content and spring back
    /// — iOS rubber-banding, Android's stretch, the browser's bounce.
    ///
    /// Three-state for the same reason `safe_area` is: `None` is
    /// silence and the platform default stands, `Some(false)` clamps
    /// the scroll to its content, `Some(true)` asks for the bounce
    /// where a backend would otherwise suppress it.
    ///
    /// Bounce is a good default for a PAGE — it signals "you are at the
    /// end" and it is what a native app does. It reads as a glitch on a
    /// bounded pane inside a page: a table that springs away from its
    /// own header has no end to signal, because the thing that scrolls
    /// is not the thing the gesture appears to grab.
    pub bounces: Option<Value<bool>>,
    /// Whether the scroller bounces even when there is NOTHING to
    /// scroll — content shorter than the scrollport.
    ///
    /// Distinct from [`Self::bounces`], which asks whether the spring
    /// exists at all. This asks whether it fires against an edge that
    /// is also the other edge. UIKit splits the same way
    /// (`bounces` / `alwaysBounceVertical`), and iOS is the backend
    /// that needs the distinction: the framework turns
    /// `alwaysBounce*` ON for every scroller so short content does not
    /// feel dead, which is right for a PAGE and wrong for a bounded
    /// pane whose content usually fits.
    ///
    /// A bottom sheet is the case that named it: sized to its content,
    /// it has nothing to scroll almost always, and a sheet that
    /// rubber-bands under the finger reads as "this scrolls" when it
    /// does not — and as a failed drag-to-dismiss when it might.
    /// `Some(false)` leaves the spring intact for the sheet that IS
    /// long enough to scroll.
    ///
    /// Three-state like its neighbours: `None` is silence and the
    /// backend's default stands.
    pub always_bounce: Option<Value<bool>>,
    /// The band at the top of this scroller that a scroll to an anchor
    /// inside it keeps clear, in logical px (CSS `scroll-padding-top`):
    /// the height of a sticky header drawn over it. Adds to the anchor's
    /// own `scroll_margin_top`. `None`: no band.
    pub scroll_padding_top: Option<Value<f32>>,
    pub style: Option<StyleProp>,
    pub a11y: A11yProp,
    pub ref_fill: Option<Box<dyn FnOnce(ScrollViewHandle)>>,
}
