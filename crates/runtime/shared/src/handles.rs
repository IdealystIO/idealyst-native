//! Element handles + backend ops + state bitflags + `RefFill`.
//!
//! Each primitive kind has a corresponding handle type that the parent
//! reaches via a `Ref<Handle>`. A handle is a thin record:
//!   - `node`: an `Rc<dyn Any>` holding the backend's concrete node value
//!     (`web_sys::HtmlButtonElement` on web, `View` on Android, …).
//!   - `ops`: a `&'static dyn …Ops` trait object providing the kind's
//!     methods. Backends ship a single ZST `Ops` impl per kind.
//!
//! This shape keeps `Ref<Handle>` backend-agnostic in user code while
//! letting the backend implement methods against its native node type
//! via a single downcast inside each op.
//!
//! Also home to `StateBits` (the interaction-state bitmask) and
//! `RefFill` (the type-erased enum of mount-time ref-fill closures
//! `Element` variants carry).

use crate::primitives;
use std::any::Any;
use std::rc::Rc;

// =============================================================================
// StateBits
// =============================================================================

/// Bitflags for interaction states the framework recognizes. Backends
/// flip these bits when corresponding native events fire (hover,
/// press, focus, disabled state). Each bit corresponds to one of the
/// `__state_*` axes a `stylesheet!` may declare as `state hovered`
/// etc. — when the bit is on, the framework adds the axis to the
/// node's `StyleApplication` so the overlay applies.
///
/// Only the listed states are supported, matching the cross-platform
/// contract enforced by the `stylesheet!` macro. Adding more would
/// need backend + macro updates in lockstep.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct StateBits(pub u8);

impl StateBits {
    pub const HOVERED: StateBits = StateBits(1 << 0);
    pub const PRESSED: StateBits = StateBits(1 << 1);
    /// Focus that should SHOW — the CSS `:focus-visible` rule, on every
    /// backend: keyboard focus (Tab) sets it, and so does focus on a text
    /// field however it arrived; a mouse click or tap on a pressable does
    /// not, though the control may still take focus. A focus ring that
    /// lit on every click read as a stuck "selected" state on buttons and
    /// switches. Web lowers it to `:focus-visible`; macOS skips a
    /// first-responder change made by a click; GTK follows the window's
    /// own focus-visible flag.
    pub const FOCUSED: StateBits = StateBits(1 << 2);
    pub const DISABLED: StateBits = StateBits(1 << 3);

    pub const NONE: StateBits = StateBits(0);

    /// The pointer/keyboard INTERACTION states — the ones [`Self::DISABLED`]
    /// suppresses (see [`Self::PRECEDENCE`]).
    pub const INTERACTION: StateBits =
        StateBits(Self::HOVERED.0 | Self::PRESSED.0 | Self::FOCUSED.0);

    /// THE state-overlay precedence, lowest to highest: when two active
    /// state overlays set the same property, the later one in this list
    /// wins. Single source of truth for every resolution path —
    /// `StyleSheet::resolve`'s state pass (native / event-driven backends),
    /// the overlay order handed to CSS backends (web + SSR rule source
    /// order) and the premint dump's state-rule order all read it, through
    /// `StyleSheet::state_axes()` which is kept sorted by it.
    ///
    /// Why this order — it is the CSS "LVHFA" convention the idea-ui sheets
    /// were written against (`:hover` < `:focus` < `:active`):
    /// - `focused` over `hovered`: the focus indicator is an accessibility
    ///   affordance and must not vanish while the pointer rests on the
    ///   control (SelectTrigger's focus ring vs its hover border).
    /// - `pressed` over both: press feedback is the transient response to
    ///   the input happening right now (Button's 0.85 press dim beats its
    ///   0.92 hover dim; it is always hovered while pressed).
    /// - `disabled` last, AND it suppresses the other three outright: a
    ///   disabled control gives no interaction feedback at all. Ordering
    ///   alone could not express that — a `state disabled` block that only
    ///   dims (`opacity`) leaves a `state hovered { border_color }` free to
    ///   paint, because the two never touch the same property. So while
    ///   `DISABLED` is on, resolution ignores the interaction bits (see
    ///   [`Self::for_style`]); the bits themselves stay truthful, so a
    ///   control re-enabled under a resting pointer shows its hover at once.
    ///
    /// This replaced an accidental order: the native resolver merged states
    /// in `BTreeMap` (alphabetical) order — disabled < focused < hovered <
    /// pressed — while CSS backends emitted them in sheet DECLARATION order
    /// (and SSR in alphabetical selector order), so the same sheet resolved
    /// differently per backend and a hovered disabled control showed its
    /// hover everywhere.
    pub const PRECEDENCE: [StateBits; 4] =
        [Self::HOVERED, Self::FOCUSED, Self::PRESSED, Self::DISABLED];

    /// This single state's index in [`Self::PRECEDENCE`] (higher wins), or
    /// `None` for an empty/combined/unknown value.
    pub fn precedence_rank(self) -> Option<usize> {
        Self::PRECEDENCE.iter().position(|&b| b == self)
    }

    /// The bits that take part in STYLE resolution: `self` with the
    /// [`Self::INTERACTION`] bits dropped while [`Self::DISABLED`] is set
    /// (the suppression rule documented on [`Self::PRECEDENCE`]).
    pub fn for_style(self) -> StateBits {
        if self.contains(Self::DISABLED) {
            self.without(Self::INTERACTION)
        } else {
            self
        }
    }

    pub fn contains(self, other: StateBits) -> bool {
        (self.0 & other.0) == other.0
    }

    pub fn with(self, other: StateBits) -> StateBits {
        StateBits(self.0 | other.0)
    }

    pub fn without(self, other: StateBits) -> StateBits {
        StateBits(self.0 & !other.0)
    }

    /// The CSS-axis name for this bit, used in `StyleApplication`
    /// variant lookups. Returns `None` for empty (zero) bits.
    pub fn axis_name(self) -> Option<&'static str> {
        match self {
            Self::HOVERED => Some("__state_hovered"),
            Self::PRESSED => Some("__state_pressed"),
            Self::FOCUSED => Some("__state_focused"),
            Self::DISABLED => Some("__state_disabled"),
            _ => None,
        }
    }

    /// Iterate the set bits in this bitmask, in [`Self::PRECEDENCE`]
    /// order, yielding their `__state_*` axis names. Used by the framework
    /// to build a `VariantSet` for resolution from the current active
    /// states. Yields the RAW bits — the disabled-suppresses-interaction
    /// rule is applied by `StyleSheet` resolution itself, so it holds for
    /// every caller that hands a variant set to the resolver.
    pub fn active_axes(self) -> impl Iterator<Item = &'static str> {
        Self::PRECEDENCE
            .into_iter()
            .filter(move |&bit| self.contains(bit))
            .filter_map(|bit| bit.axis_name())
    }
}

// =============================================================================
// ButtonHandle / ViewHandle / TextHandle + their Ops traits
// =============================================================================

/// A handle to a mounted `Button` primitive.
///
/// `Clone` is cheap: an `Rc` bump plus copying a `'static` pointer.
/// Cloning is what lets `Ref::get()` hand back an owned handle rather
/// than forcing callers through a `.with(|h| ...)` closure.
#[derive(Clone)]
pub struct ButtonHandle {
    node: Rc<dyn Any>,
    ops: &'static dyn ButtonOps,
}

impl ButtonHandle {
    /// Backend constructor. Called by `ButtonOps::make_button_handle`
    /// impls. The `node` is type-erased here so user code can hold
    /// `Ref<ButtonHandle>` without naming the backend's node type.
    pub fn new(node: Rc<dyn Any>, ops: &'static dyn ButtonOps) -> Self {
        Self { node, ops }
    }

    /// Programmatically triggers the button's click handler (and on
    /// platforms with native click semantics, dispatches the native
    /// event).
    pub fn click(&self) {
        self.ops.click(&*self.node);
    }
}

pub trait ButtonOps {
    fn click(&self, node: &dyn Any);
    /// Viewport-relative rect, used when a `Button` is the anchor
    /// target of an `Overlay`. Default returns the zero rect, which
    /// causes overlays to fall back to viewport-centered placement.
    /// Backends that can measure (web `getBoundingClientRect`,
    /// iOS `UIView.frame`, Android `View.getLocationOnScreen`)
    /// override to return real values.
    #[allow(unused_variables)]
    fn rect(&self, node: &dyn Any) -> primitives::portal::ViewportRect {
        primitives::portal::ViewportRect { x: 0.0, y: 0.0, width: 0.0, height: 0.0 }
    }
}

impl primitives::portal::AnchorableHandle for ButtonHandle {
    fn rect(&self) -> primitives::portal::ViewportRect {
        self.ops.rect(&*self.node)
    }
}

/// A handle to a mounted `Pressable` primitive.
///
/// Same shape as [`ButtonHandle`] — the two diverge only in the
/// underlying primitive's children-vs-label contract. Authors that
/// want a clickable container with custom children (icon + label,
/// row of children, etc.) use `Pressable`; authors that want a bare
/// label button use `Button`.
///
/// Like `ButtonHandle`, it carries an `AnchorableHandle` impl so a
/// `Pressable` can be the anchor target of an `Overlay`.
#[derive(Clone)]
pub struct PressableHandle {
    node: Rc<dyn Any>,
    ops: &'static dyn PressableOps,
}

impl PressableHandle {
    pub fn new(node: Rc<dyn Any>, ops: &'static dyn PressableOps) -> Self {
        Self { node, ops }
    }

    /// Fire the press callback. On platforms with native press
    /// semantics this also dispatches a native event so any UA
    /// hooks (analytics, focus shifts) run.
    pub fn click(&self) {
        self.ops.click(&*self.node);
    }
}

pub trait PressableOps {
    fn click(&self, node: &dyn Any);
    /// Viewport-relative rect, mirroring [`ButtonOps::rect`]. Used
    /// when a `Pressable` is the anchor target of an `Overlay`.
    #[allow(unused_variables)]
    fn rect(&self, node: &dyn Any) -> primitives::portal::ViewportRect {
        primitives::portal::ViewportRect { x: 0.0, y: 0.0, width: 0.0, height: 0.0 }
    }
}

impl primitives::portal::AnchorableHandle for PressableHandle {
    fn rect(&self) -> primitives::portal::ViewportRect {
        self.ops.rect(&*self.node)
    }
}

/// A handle to a mounted `View` primitive.
#[derive(Clone)]
pub struct ViewHandle {
    node: Rc<dyn Any>,
    ops: &'static dyn ViewOps,
}

impl ViewHandle {
    pub fn new(node: Rc<dyn Any>, ops: &'static dyn ViewOps) -> Self {
        Self { node, ops }
    }

    /// Type-erased access to the backend's native node. Each
    /// backend stores its own `Node` type behind an `Rc<dyn Any>`
    /// here; framework helpers downcast it back to the concrete type.
    pub fn as_any(&self) -> &dyn Any {
        &*self.node
    }
}

/// RAII handle returned by [`ViewOps::subscribe_layout`]. Drop it to
/// unsubscribe. Backends without layout-callback support return
/// [`LayoutSubscription::noop`] — the closure simply never fires.
///
/// The cleanup closure runs on `Drop`; for web that's
/// `ResizeObserver.disconnect()`, for iOS removing the bounds-KVO
/// observer, etc. The canonical lifetime is "as long as the component
/// scope that registered it" — anchor it to that scope so it
/// unsubscribes on teardown, *before* the scope's signals are freed:
/// store it in a `Ref<>` slot, or drop it from an
/// [`on_cleanup`](crate::on_cleanup) callback
/// (`on_cleanup(move || drop(sub))`).
///
/// Do **not** `std::mem::forget` the subscription to keep it alive: that
/// leaks the observer, so it outlives the scope and a later layout
/// callback reads a freed signal ("signal used after its scope was
/// dropped"). `mem::forget` for scope-bound RAII guards is a bug outside
/// framework core.
pub struct LayoutSubscription {
    drop_fn: Option<Box<dyn FnOnce()>>,
}

impl LayoutSubscription {
    pub fn new(drop_fn: impl FnOnce() + 'static) -> Self {
        Self { drop_fn: Some(Box::new(drop_fn)) }
    }

    /// Subscription that does nothing on drop. Returned by backends
    /// that don't expose a layout-callback primitive; the registered
    /// closure never fires.
    pub fn noop() -> Self {
        Self { drop_fn: None }
    }
}

impl Drop for LayoutSubscription {
    fn drop(&mut self) {
        if let Some(f) = self.drop_fn.take() {
            f();
        }
    }
}

pub trait ViewOps {
    /// Viewport-relative rect for overlay anchoring. Returns the zero
    /// rect as a sentinel meaning "centered fallback" — overlays rely
    /// on this contract, so it stays non-`Option`. Public callers
    /// should prefer [`ViewOps::absolute_frame`] which distinguishes
    /// "not yet mounted" from "at origin".
    #[allow(unused_variables)]
    fn rect(&self, node: &dyn Any) -> primitives::portal::ViewportRect {
        primitives::portal::ViewportRect { x: 0.0, y: 0.0, width: 0.0, height: 0.0 }
    }

    /// Parent-relative rect. `None` when the view isn't laid out yet
    /// or the backend doesn't expose it.
    #[allow(unused_variables)]
    fn frame(&self, node: &dyn Any) -> Option<primitives::portal::ViewportRect> {
        None
    }

    /// Viewport/window-relative rect. `None` when the view isn't
    /// mounted in a window yet or the backend doesn't expose it.
    /// Symmetric with `frame` — neither method invents a zero rect
    /// to paper over the unmounted case.
    #[allow(unused_variables)]
    fn absolute_frame(&self, node: &dyn Any) -> Option<primitives::portal::ViewportRect> {
        None
    }

    /// Give a `focusable` view keyboard focus ([`ViewHandle::focus`]).
    /// **Attach-safe**, with the same contract as
    /// [`TextInputOps::focus`](crate::TextInputOps::focus): a view that
    /// can't take focus yet because it isn't attached records the request
    /// and is focused once it is, and a [`blur`](Self::blur) before then
    /// cancels it. A no-op on a view that isn't focusable. Default: no-op,
    /// for a backend with no keyboard focus.
    #[allow(unused_variables)]
    fn focus(&self, node: &dyn Any) {}

    /// Drop keyboard focus from a view ([`ViewHandle::blur`]), and cancel a
    /// pending pre-attach [`focus`](Self::focus). Default: no-op.
    #[allow(unused_variables)]
    fn blur(&self, node: &dyn Any) {}

    /// Write a per-frame scalar animation property (opacity, scale,
    /// translateX/Y, rotateZ) onto the backend's native node. This is
    /// what `AnimatedValue::bind` dispatches through — author code
    /// holds an `AnimatedValue<f32>` and a `Ref<ViewHandle>`, the
    /// framework routes per-frame writes through here so no
    /// per-platform plumbing leaks into app code.
    ///
    /// Backends downcast `node` to their concrete `Node` type and
    /// call their existing `set_animated_f32` writer. Default is a
    /// silent no-op so backends without animated-prop support don't
    /// have to override.
    #[allow(unused_variables)]
    fn set_animated_f32(
        &self,
        node: &dyn Any,
        prop: crate::animation::AnimProp,
        value: f32,
    ) {
    }

    /// Color-family counterpart of [`ViewOps::set_animated_f32`].
    /// Handles `BackgroundColor`, `ForegroundColor`, and per-stop
    /// `GradientStopColor(idx)`. `value` is sRGB `[r, g, b, a]` with
    /// all channels in `0..=1`.
    #[allow(unused_variables)]
    fn set_animated_color(
        &self,
        node: &dyn Any,
        prop: crate::animation::AnimProp,
        value: [f32; 4],
    ) {
    }

    /// Install a **render-server keyframe animation** on a transform/opacity
    /// property, running OFF the main-thread reactive clock — no per-frame
    /// [`set_animated_f32`](ViewOps::set_animated_f32) write, and therefore no
    /// per-frame layer-tree commit. For a forever loop (a spinner / progress
    /// pulse / shimmer) this is the difference between taxing every frame and
    /// taxing none: the platform compositor interpolates it.
    ///
    /// `keyframes` are `(time_fraction 0..=1, value)` samples of one cycle;
    /// `duration_ms` is that cycle's length. Returns `true` if the backend ran
    /// it natively — the caller then SKIPS the per-frame clock path. Returns
    /// `false` (the default) when the backend has no render-server animation for
    /// this property, so the caller must fall back to driving an
    /// `AnimatedValue` per frame. Output converges either way (§7): macOS
    /// hands it to Core Animation, web to CSS `@keyframes`, and the GPU
    /// backend steps it itself, drawing only as often as the value visibly
    /// changes; the others stay per-frame.
    #[allow(unused_variables)]
    fn install_keyframe_animation(
        &self,
        node: &dyn Any,
        prop: crate::animation::AnimProp,
        keyframes: &[(f32, f32)],
        duration_ms: u32,
        repeat_forever: bool,
        autoreverse: bool,
    ) -> bool {
        false
    }

    /// Register a callback that fires when the view's laid-out frame
    /// changes (post-layout). The callback receives `(width, height)`
    /// in DIPs. Re-fires whenever the framework's layout engine
    /// recomputes the view's frame — typically because of content
    /// changes, parent reflow, or window resize.
    ///
    /// Backends that don't expose a layout-callback primitive return
    /// [`LayoutSubscription::noop`]; the callback never fires. The
    /// reference impl is web's `ResizeObserver`; iOS / Android wire
    /// to their respective `layoutSubviews` / `OnLayoutChangeListener`
    /// hooks.
    ///
    /// Authors use this through [`ViewHandle::on_layout`] — the
    /// canonical pattern is to measure a not-yet-displayed view to
    /// drive animations that need a known target size (the
    /// Collapsible's `Measured` transition is the reference
    /// consumer).
    #[allow(unused_variables)]
    fn subscribe_layout(
        &self,
        node: &dyn Any,
        callback: Box<dyn Fn(f32, f32)>,
    ) -> LayoutSubscription {
        LayoutSubscription::noop()
    }
}

impl ViewHandle {
    /// Move keyboard focus to this view. It must be `focusable`; on any
    /// other view this does nothing. Safe to call right after mount, before
    /// the view is attached: the focus waits for attach, and a
    /// [`blur`](Self::blur) before then cancels it (see [`ViewOps::focus`]).
    pub fn focus(&self) {
        self.ops.focus(&*self.node);
    }

    /// Drop keyboard focus from this view, if it has it.
    pub fn blur(&self) {
        self.ops.blur(&*self.node);
    }

    /// Rect in the parent's coordinate system. `None` if the view
    /// isn't laid out yet or the backend doesn't expose it.
    pub fn frame(&self) -> Option<primitives::portal::ViewportRect> {
        self.ops.frame(&*self.node)
    }

    /// Rect in viewport (window) coordinates. `None` if the view
    /// isn't mounted in a window yet.
    pub fn absolute_frame(&self) -> Option<primitives::portal::ViewportRect> {
        self.ops.absolute_frame(&*self.node)
    }

    /// Write a scalar animation property onto the underlying node.
    /// Thin wrapper around [`ViewOps::set_animated_f32`]; the framework's
    /// [`AnimatedValue::bind`](crate::animation::AnimatedValue::bind)
    /// helper calls this from inside its subscriber so authors don't
    /// have to write per-platform downcast code.
    pub fn set_animated_f32(&self, prop: crate::animation::AnimProp, value: f32) {
        self.ops.set_animated_f32(&*self.node, prop, value);
    }

    /// Try to run a looping/finite animation on the render server instead of
    /// the per-frame reactive clock. Thin wrapper around
    /// [`ViewOps::install_keyframe_animation`]; returns `true` if the backend
    /// took it natively (caller skips the per-frame path), `false` to fall back.
    /// See the trait method for semantics.
    pub fn install_keyframe_animation(
        &self,
        prop: crate::animation::AnimProp,
        keyframes: &[(f32, f32)],
        duration_ms: u32,
        repeat_forever: bool,
        autoreverse: bool,
    ) -> bool {
        self.ops.install_keyframe_animation(
            &*self.node,
            prop,
            keyframes,
            duration_ms,
            repeat_forever,
            autoreverse,
        )
    }

    /// Write a color animation property onto the underlying node.
    /// Mirror of [`Self::set_animated_f32`]; called from
    /// [`AnimatedValue::bind_color`](crate::animation::AnimatedValue::bind_color)
    /// and [`AnimatedValue::bind_gradient_stop`](crate::animation::AnimatedValue::bind_gradient_stop).
    pub fn set_animated_color(&self, prop: crate::animation::AnimProp, value: [f32; 4]) {
        self.ops.set_animated_color(&*self.node, prop, value);
    }

    /// Register a callback fired post-layout with the view's
    /// `(width, height)` in DIPs. Returns a [`LayoutSubscription`] —
    /// drop it to unsubscribe.
    ///
    /// ```ignore
    /// let body_ref: Ref<ViewHandle> = Ref::new();
    /// // ... mount view with `.bind(body_ref)` ...
    /// let natural_height = signal(0.0_f32);
    /// let _sub = body_ref.with(|h| h.on_layout(move |_w, h| natural_height.set(h)));
    /// ```
    ///
    /// Anchor the returned `LayoutSubscription` to a stable scope
    /// (a `Ref` slot or `mem::forget` inside a component scope) so
    /// it survives long enough for the callback to fire on every
    /// subsequent layout.
    pub fn on_layout<F: Fn(f32, f32) + 'static>(&self, f: F) -> LayoutSubscription {
        self.ops.subscribe_layout(&*self.node, Box::new(f))
    }
}

impl primitives::portal::AnchorableHandle for ViewHandle {
    fn rect(&self) -> primitives::portal::ViewportRect {
        self.ops.rect(&*self.node)
    }
}

/// A handle to a mounted `Text` primitive.
#[derive(Clone)]
pub struct TextHandle {
    #[allow(dead_code)]
    node: Rc<dyn Any>,
    #[allow(dead_code)]
    ops: &'static dyn TextOps,
}

impl TextHandle {
    pub fn new(node: Rc<dyn Any>, ops: &'static dyn TextOps) -> Self {
        Self { node, ops }
    }

    /// Backend-erased view of the mounted node. Downcast to the
    /// backend's concrete node type (e.g. `IosNode`, `web_sys::Node`)
    /// to perform backend-specific work — same shape as
    /// [`ViewHandle::as_any`].
    pub fn as_any(&self) -> &dyn Any {
        &*self.node
    }
}

pub trait TextOps {
    /// Write a color animation property onto the text node — almost
    /// always `AnimProp::ForegroundColor`, which maps to
    /// `UILabel.textColor` on iOS, the label's `setTextColor` on Android,
    /// and inline `style.color` on web. Bound from author code via
    /// [`AnimatedValue::bind_text_color`](crate::animation::AnimatedValue::bind_text_color).
    /// Default is a silent no-op.
    #[allow(unused_variables)]
    fn set_animated_color(
        &self,
        node: &dyn Any,
        prop: crate::animation::AnimProp,
        value: [f32; 4],
    ) {
    }
}

impl TextHandle {
    /// Write a color animation property onto the underlying text
    /// node. Thin wrapper around [`TextOps::set_animated_color`].
    pub fn set_animated_color(&self, prop: crate::animation::AnimProp, value: [f32; 4]) {
        self.ops.set_animated_color(&*self.node, prop, value);
    }
}

// =============================================================================
// RefOps + RefFill
// =============================================================================

/// Per-backend bundle of `Ops` trait objects for constructing primitive
/// handles at mount time. (No framework code builds or consumes one
/// today: the vocabulary's caps traits mint handles directly via
/// `make_*_handle`.)
pub struct RefOps {
    pub button: &'static dyn ButtonOps,
    pub view: &'static dyn ViewOps,
    pub text: &'static dyn TextOps,
}

/// The mount-time closure that populates a `Ref<H>` slot. One variant
/// per primitive kind so the framework can build the correctly-typed
/// handle without runtime kind-matching on the closure itself. The
/// closure is monomorphic to `H`, so type-checking against the
/// call-site `Ref<H>` happens at `.bind()`. User code never constructs
/// this directly. (No framework code constructs or consumes it today.)
pub enum RefFill {
    Button(Box<dyn FnOnce(ButtonHandle)>),
    Pressable(Box<dyn FnOnce(PressableHandle)>),
    View(Box<dyn FnOnce(ViewHandle)>),
    Text(Box<dyn FnOnce(TextHandle)>),
    Icon(Box<dyn FnOnce(primitives::icon::IconHandle)>),
    Image(Box<dyn FnOnce(primitives::image::ImageHandle)>),
    TextInput(Box<dyn FnOnce(primitives::text_input::TextInputHandle)>),
    TextArea(Box<dyn FnOnce(primitives::text_area::TextAreaHandle)>),
    Toggle(Box<dyn FnOnce(primitives::toggle::ToggleHandle)>),
    ScrollView(Box<dyn FnOnce(primitives::scroll_view::ScrollViewHandle)>),
    Slider(Box<dyn FnOnce(primitives::slider::SliderHandle)>),
    ActivityIndicator(Box<dyn FnOnce(primitives::activity_indicator::ActivityIndicatorHandle)>),
    Virtualizer(Box<dyn FnOnce(primitives::virtualizer::VirtualizerHandle)>),
    Graphics(Box<dyn FnOnce(primitives::graphics::GraphicsHandle)>),
    Link(Box<dyn FnOnce(primitives::link::LinkHandle)>),
    Portal(Box<dyn FnOnce(primitives::portal::PortalHandle)>),
    /// Fill closure for third-party primitives. The framework hands the closure an `Rc<dyn Any>` wrapping the
    /// backend's native node; the third-party facade downcasts to
    /// build the user-facing `ExternalHandle<T>` before filling the
    /// `Ref`.
    External(Box<dyn FnOnce(Rc<dyn Any>)>),
    /// Fill closure for a navigator. Hands the SDK a
    /// pre-built `NavigatorHandle` wired to the navigator's control
    /// plane; the SDK wraps it in its own kind-specific handle type
    /// (`StackHandle` / `TabsHandle` / `DrawerHandle` / custom) before
    /// filling the user's `Ref`.
    Navigator(Box<dyn FnOnce(primitives::navigator::NavigatorHandle)>),
    Presence(Box<dyn FnOnce(primitives::presence::PresenceHandle)>),
}

#[cfg(test)]
mod tests {
    //! Tests for the handle layer:
    //!
    //! - `StateBits` bitset arithmetic + axis-name mapping
    //! - Type-erased `Rc<dyn Any>` round-trips through `as_any` /
    //!   downcast (matches what backends do at handle construction)
    //! - `click()` / `rect()` route through the `&'static dyn …Ops`
    //!   trait object — verifies the dispatch pipe between user code
    //!   and backend ops
    //! - Cloning a handle is cheap (Rc bump, same underlying node)

    use super::*;
    use std::cell::Cell;

    // -----------------------------------------------------------------------
    // StateBits
    // -----------------------------------------------------------------------

    #[test]
    fn statebits_constants_have_disjoint_bits() {
        let bits = [
            StateBits::HOVERED,
            StateBits::PRESSED,
            StateBits::FOCUSED,
            StateBits::DISABLED,
        ];
        for (i, &a) in bits.iter().enumerate() {
            for &b in &bits[i + 1..] {
                assert_eq!(a.0 & b.0, 0, "{:?} and {:?} overlap", a, b);
            }
        }
    }

    #[test]
    fn statebits_none_contains_nothing_and_with_or_combines() {
        assert_eq!(StateBits::NONE.0, 0);
        let combined = StateBits::HOVERED.with(StateBits::FOCUSED);
        assert!(combined.contains(StateBits::HOVERED));
        assert!(combined.contains(StateBits::FOCUSED));
        assert!(!combined.contains(StateBits::PRESSED));
    }

    #[test]
    fn statebits_without_clears_listed_bits_only() {
        let combined = StateBits::HOVERED
            .with(StateBits::FOCUSED)
            .with(StateBits::PRESSED);
        let cleared = combined.without(StateBits::HOVERED);
        assert!(!cleared.contains(StateBits::HOVERED));
        assert!(cleared.contains(StateBits::FOCUSED));
        assert!(cleared.contains(StateBits::PRESSED));
    }

    #[test]
    fn statebits_axis_name_maps_to_known_names() {
        assert_eq!(StateBits::HOVERED.axis_name(), Some("__state_hovered"));
        assert_eq!(StateBits::PRESSED.axis_name(), Some("__state_pressed"));
        assert_eq!(StateBits::FOCUSED.axis_name(), Some("__state_focused"));
        assert_eq!(StateBits::DISABLED.axis_name(), Some("__state_disabled"));
        assert_eq!(StateBits::NONE.axis_name(), None);
        // Combined bits aren't a single named axis.
        let combined = StateBits::HOVERED.with(StateBits::FOCUSED);
        assert_eq!(combined.axis_name(), None);
    }

    #[test]
    fn statebits_active_axes_yields_set_bits_in_canonical_order() {
        let combined = StateBits::HOVERED
            .with(StateBits::FOCUSED)
            .with(StateBits::DISABLED);
        let axes: Vec<&'static str> = combined.active_axes().collect();
        // Iteration order is `PRECEDENCE`: HOVERED, FOCUSED, PRESSED,
        // DISABLED. PRESSED isn't set so it's skipped.
        assert_eq!(
            axes,
            vec!["__state_hovered", "__state_focused", "__state_disabled"],
        );
    }

    #[test]
    fn statebits_precedence_is_hover_focus_press_disabled() {
        assert_eq!(
            StateBits::PRECEDENCE,
            [StateBits::HOVERED, StateBits::FOCUSED, StateBits::PRESSED, StateBits::DISABLED],
        );
        assert!(StateBits::FOCUSED.precedence_rank() > StateBits::HOVERED.precedence_rank());
        assert!(StateBits::PRESSED.precedence_rank() > StateBits::FOCUSED.precedence_rank());
        assert!(StateBits::DISABLED.precedence_rank() > StateBits::PRESSED.precedence_rank());
        assert_eq!(StateBits::HOVERED.with(StateBits::PRESSED).precedence_rank(), None);
    }

    #[test]
    fn statebits_for_style_drops_interaction_states_while_disabled() {
        let all = StateBits::HOVERED
            .with(StateBits::PRESSED)
            .with(StateBits::FOCUSED)
            .with(StateBits::DISABLED);
        assert_eq!(all.for_style(), StateBits::DISABLED);
        let enabled = StateBits::HOVERED.with(StateBits::PRESSED);
        assert_eq!(enabled.for_style(), enabled, "no suppression without DISABLED");
    }

    #[test]
    fn statebits_active_axes_empty_when_none() {
        let axes: Vec<&'static str> = StateBits::NONE.active_axes().collect();
        assert!(axes.is_empty());
    }

    // -----------------------------------------------------------------------
    // Test-only Ops impls
    // -----------------------------------------------------------------------

    /// Records that `click` was called and the `node` payload it
    /// received (downcast to `u32`).
    struct RecordingButtonOps {
        last_node: Cell<u32>,
        click_count: Cell<u32>,
    }

    // Make the struct shareable via static references in tests. We
    // need `&'static dyn ButtonOps` for `ButtonHandle::new`; a
    // `Box::leak` gives us that without unsafe.
    impl ButtonOps for RecordingButtonOps {
        fn click(&self, node: &dyn Any) {
            self.click_count.set(self.click_count.get() + 1);
            if let Some(&id) = node.downcast_ref::<u32>() {
                self.last_node.set(id);
            }
        }

        fn rect(&self, _node: &dyn Any) -> primitives::portal::ViewportRect {
            primitives::portal::ViewportRect {
                x: 10.0,
                y: 20.0,
                width: 100.0,
                height: 50.0,
            }
        }
    }

    fn make_recording_button_ops() -> &'static RecordingButtonOps {
        Box::leak(Box::new(RecordingButtonOps {
            last_node: Cell::new(0),
            click_count: Cell::new(0),
        }))
    }

    /// View ops that return non-default rects so we can confirm
    /// the handle's rect/frame methods route through.
    struct RecordingViewOps;
    impl ViewOps for RecordingViewOps {
        fn rect(&self, _node: &dyn Any) -> primitives::portal::ViewportRect {
            primitives::portal::ViewportRect {
                x: 1.0,
                y: 2.0,
                width: 3.0,
                height: 4.0,
            }
        }

        fn frame(&self, _node: &dyn Any) -> Option<primitives::portal::ViewportRect> {
            Some(primitives::portal::ViewportRect {
                x: 5.0,
                y: 6.0,
                width: 7.0,
                height: 8.0,
            })
        }

        fn absolute_frame(
            &self,
            _node: &dyn Any,
        ) -> Option<primitives::portal::ViewportRect> {
            Some(primitives::portal::ViewportRect {
                x: 9.0,
                y: 10.0,
                width: 11.0,
                height: 12.0,
            })
        }
    }

    struct StubTextOps;
    impl TextOps for StubTextOps {}

    // -----------------------------------------------------------------------
    // ButtonHandle
    // -----------------------------------------------------------------------

    #[test]
    fn button_handle_click_routes_to_ops_with_node_payload() {
        let ops = make_recording_button_ops();
        let handle = ButtonHandle::new(Rc::new(42u32), ops);

        assert_eq!(ops.click_count.get(), 0);
        handle.click();
        assert_eq!(ops.click_count.get(), 1);
        assert_eq!(ops.last_node.get(), 42, "ops.click received node payload");

        handle.click();
        assert_eq!(ops.click_count.get(), 2);
    }

    #[test]
    fn button_handle_anchorable_rect_returns_ops_rect() {
        use primitives::portal::AnchorableHandle;
        let ops = make_recording_button_ops();
        let handle = ButtonHandle::new(Rc::new(0u32), ops);
        let rect = handle.rect();
        assert_eq!(rect.x, 10.0);
        assert_eq!(rect.y, 20.0);
        assert_eq!(rect.width, 100.0);
        assert_eq!(rect.height, 50.0);
    }

    #[test]
    fn button_handle_clone_is_cheap_and_shares_node() {
        let ops = make_recording_button_ops();
        let payload: Rc<u32> = Rc::new(7u32);
        // 1 strong ref before wrapping
        assert_eq!(Rc::strong_count(&payload), 1);

        let handle: ButtonHandle = ButtonHandle::new(payload.clone() as Rc<dyn Any>, ops);
        // 2: original + the Rc<dyn Any> coercion
        assert_eq!(Rc::strong_count(&payload), 2);

        let h2 = handle.clone();
        // 3: the clone bumps the inner Rc<dyn Any>'s count
        assert_eq!(Rc::strong_count(&payload), 3);

        // Both clones invoke the same ops with the same payload.
        h2.click();
        assert_eq!(ops.click_count.get(), 1);
        assert_eq!(ops.last_node.get(), 7);

        drop(h2);
        // Back to 2 after the clone drops.
        assert_eq!(Rc::strong_count(&payload), 2);
    }

    // -----------------------------------------------------------------------
    // ViewHandle
    // -----------------------------------------------------------------------

    #[test]
    fn view_handle_as_any_round_trips_to_concrete_node() {
        static OPS: RecordingViewOps = RecordingViewOps;
        // Pretend the backend's Node is `String`.
        let handle = ViewHandle::new(Rc::new("v1".to_string()), &OPS);
        let any: &dyn Any = handle.as_any();
        let s: &String = any.downcast_ref().expect("downcast to backend node type");
        assert_eq!(s, "v1");
    }

    #[test]
    fn view_handle_frame_and_absolute_frame_delegate_to_ops() {
        static OPS: RecordingViewOps = RecordingViewOps;
        let handle = ViewHandle::new(Rc::new(0u32), &OPS);

        let frame = handle.frame().expect("ops returns Some");
        assert_eq!(frame.x, 5.0);
        assert_eq!(frame.y, 6.0);

        let abs = handle.absolute_frame().expect("ops returns Some");
        assert_eq!(abs.x, 9.0);
        assert_eq!(abs.y, 10.0);
    }

    #[test]
    fn view_handle_anchorable_rect_returns_ops_rect() {
        use primitives::portal::AnchorableHandle;
        static OPS: RecordingViewOps = RecordingViewOps;
        let handle = ViewHandle::new(Rc::new(0u32), &OPS);
        let rect = handle.rect();
        assert_eq!(rect.x, 1.0);
        assert_eq!(rect.y, 2.0);
        assert_eq!(rect.width, 3.0);
        assert_eq!(rect.height, 4.0);
    }

    // -----------------------------------------------------------------------
    // TextHandle
    // -----------------------------------------------------------------------

    #[test]
    fn text_handle_as_any_round_trips_to_concrete_node() {
        static OPS: StubTextOps = StubTextOps;
        let handle = TextHandle::new(Rc::new(123_i64), &OPS);
        let any = handle.as_any();
        let v: &i64 = any.downcast_ref().expect("downcast to text node payload");
        assert_eq!(*v, 123);
    }

    #[test]
    fn text_handle_clone_shares_payload_rc() {
        static OPS: StubTextOps = StubTextOps;
        let payload: Rc<u32> = Rc::new(5);
        assert_eq!(Rc::strong_count(&payload), 1);
        let handle = TextHandle::new(payload.clone() as Rc<dyn Any>, &OPS);
        assert_eq!(Rc::strong_count(&payload), 2);
        let _h2 = handle.clone();
        assert_eq!(Rc::strong_count(&payload), 3);
    }
}
