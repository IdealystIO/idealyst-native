//! Container builders: `view()`, `pressable()`, `scroll_view()`.

use std::rc::Rc;

use runtime_shared::accessibility::AccessibilityTraits;
use runtime_shared::primitives::scroll_view::{ScrollAxis, ScrollViewHandle};
use runtime_shared::{
    FileDropHandler, KeyEvent, KeyOutcome, PressableHandle, SafeAreaSides, TextEvent, TouchHandler, ViewHandle,
    WheelHandler,
};
use runtime_scene::{item, Element};
use runtime_world::{IntoValue, Value};

use crate::prims::{PressablePrim, PrimCell, ScrollViewPrim, ViewPrim};
use crate::style_attach::IntoStyleProp;

use super::SceneChild;

/// Start a `view` — the plain container primitive.
pub fn view() -> ViewBuilder {
    ViewBuilder {
        prim: ViewPrim {
            test_id: None,
            style: None,
            safe_area: None,
            on_touch: None,
            on_wheel: None,
            on_hover: None,
            on_focus: None,
            focusable: None,
            on_key_down: None,
            on_key_up: None,
            on_text: None,
            on_focus_change: None,
            on_file_drop: None,
            preserves_focus: None,
            keeps_keyboard: false,
            is_container: false,
            keyboard_avoid: None,
            a11y: Default::default(),
            ref_fill: None,
            on_mount: None,
            anchor: None,
        },
        children: Vec::new(),
    }
}

/// Start a `keyboard_avoiding_view` — a `view` whose content the backend
/// keeps clear of the soft keyboard, moving in step with the platform's own
/// keyboard animation (see `docs/keyboard.md`). Defaults to
/// [`KeyboardAvoidBehavior::Padding`](runtime_shared::KeyboardAvoidBehavior),
/// animated; [`ViewBuilder::behavior`] / [`ViewBuilder::animated`] change it.
pub fn keyboard_avoiding_view() -> ViewBuilder {
    let mut b = view();
    b.prim.keyboard_avoid = Some(Default::default());
    b
}

pub struct ViewBuilder {
    prim: ViewPrim,
    children: Vec<Element>,
}

impl ViewBuilder {
    pub fn child(mut self, child: impl SceneChild) -> Self {
        self.children.push(child.into_child());
        self
    }

    /// Append many pre-built children (e.g. from a `.map().collect()`).
    pub fn children(mut self, children: Vec<Element>) -> Self {
        self.children.extend(children);
        self
    }

    pub fn style(mut self, style: impl IntoStyleProp) -> Self {
        self.prim.style = Some(style.into_style_prop());
        self
    }

    pub fn safe_area(mut self, sides: impl IntoValue<SafeAreaSides>) -> Self {
        self.prim.safe_area = Some(Box::new(sides.into_value()));
        self
    }

    pub fn on_touch(mut self, handler: TouchHandler) -> Self {
        self.prim.on_touch = Some(handler);
        self
    }

    pub fn on_wheel(mut self, handler: WheelHandler) -> Self {
        self.prim.on_wheel = Some(Box::new(handler));
        self
    }

    /// Pointer-enter/leave notifications (`true` on enter).
    pub fn on_hover(mut self, handler: impl Fn(bool) + 'static) -> Self {
        self.prim.on_hover = Some(Rc::new(handler));
        self
    }

    /// Keyboard focus entered (`true`) / left (`false`) this view or any
    /// descendant. See [`runtime_shared::focus`].
    pub fn on_focus(mut self, handler: impl Fn(bool) + 'static) -> Self {
        self.prim.on_focus = Some(Rc::new(handler));
        self
    }

    pub fn on_file_drop(mut self, handler: FileDropHandler) -> Self {
        self.prim.on_file_drop = Some(Box::new(handler));
        self
    }

    /// Make this view a keyboard focus target: a tab stop that a press
    /// focuses. Its `on_key_down` / `on_key_up` / `on_text` /
    /// `on_focus_change` fire only while it is.
    pub fn focusable(mut self, focusable: impl IntoValue<bool>) -> Self {
        self.prim.focusable = Some(Box::new(focusable.into_value()));
        self
    }

    /// Key presses while this (focusable) view holds focus.
    pub fn on_key_down(mut self, handler: impl Fn(&KeyEvent) -> KeyOutcome + 'static) -> Self {
        self.prim.on_key_down = Some(Rc::new(handler));
        self
    }

    /// Key releases while this (focusable) view holds focus.
    pub fn on_key_up(mut self, handler: impl Fn(&KeyEvent) -> KeyOutcome + 'static) -> Self {
        self.prim.on_key_up = Some(Rc::new(handler));
        self
    }

    /// Text put into this (focusable) view: typed, from an input method,
    /// dictated or pasted.
    pub fn on_text(mut self, handler: impl Fn(&TextEvent) + 'static) -> Self {
        self.prim.on_text = Some(Rc::new(handler));
        self
    }

    /// This (focusable) view's own focus: `true` when it takes focus,
    /// `false` when it loses it.
    pub fn on_focus_change(mut self, handler: impl Fn(bool) + 'static) -> Self {
        self.prim.on_focus_change = Some(Rc::new(handler));
        self
    }

    /// A press inside this view keeps keyboard focus where it was. Live.
    pub fn preserves_focus(mut self, preserve: impl IntoValue<bool>) -> Self {
        self.prim.preserves_focus = Some(Box::new(preserve.into_value()));
        self
    }

    /// This view acts as a control for the soft keyboard: on iOS and
    /// Android a tap on it or anything in it leaves the keyboard up, as a
    /// tap on a button does, where a tap on blank space dismisses it. Web
    /// and desktop ignore it, so a press there moves focus as usual.
    ///
    /// For a view that handles a press itself (`on_touch`), such as a row
    /// whose label toggles a checkbox. `button` and `pressable` are
    /// controls already. [`preserves_focus`](Self::preserves_focus) also
    /// keeps focus on web and desktop. Fixed at mount. See
    /// `docs/keyboard.md`.
    pub fn keeps_keyboard(mut self, keeps: bool) -> Self {
        self.prim.keeps_keyboard = keeps;
        self
    }

    /// Name this view as an in-page anchor: a link or `navigate()` to
    /// `path#name` scrolls the nearest vertical scroller so this view sits
    /// at its top. Web and SSR also write it as the element's `id`. Set
    /// once at mount. See `docs/primitives.md` ("In-page anchors").
    pub fn anchor(mut self, name: impl Into<String>) -> Self {
        self.prim.anchor.get_or_insert_with(Default::default).name = Some(name.into());
        self
    }

    /// Gap kept above this view when it is scrolled to as an anchor, in
    /// logical px (CSS `scroll-margin-top`). Adds to the scroller's
    /// `scroll_padding_top`. Live: a closure or signal is read when the
    /// scroll happens.
    pub fn scroll_margin_top(mut self, px: impl IntoValue<f32>) -> Self {
        self.prim.anchor.get_or_insert_with(Default::default).scroll_margin_top = Some(px.into_value());
        self
    }

    /// `keyboard_avoiding_view` only: how the content avoids the keyboard.
    pub fn behavior(mut self, behavior: impl IntoValue<runtime_shared::KeyboardAvoidBehavior>) -> Self {
        self.prim.keyboard_avoid.get_or_insert_with(Default::default).behavior = behavior.into_value();
        self
    }

    /// `keyboard_avoiding_view` only: `false` jumps straight to the final
    /// position instead of moving with the keyboard's animation.
    pub fn animated(mut self, animated: impl IntoValue<bool>) -> Self {
        self.prim.keyboard_avoid.get_or_insert_with(Default::default).animated = animated.into_value();
        self
    }

    /// Mark this view a container-query containment context. Set once at
    /// mount.
    pub fn container(mut self) -> Self {
        self.prim.is_container = true;
        self
    }

    pub fn a11y(mut self, a11y: impl Into<crate::a11y_prop::A11yProp>) -> Self {
        self.prim.a11y = a11y.into();
        self
    }

    /// Robot/automation anchor (`test_id = …`): the mount handler
    /// registers this node under `id` in the vocabulary robot registry
    /// (`robot` feature; the slot is inert otherwise).
    pub fn test_id<M>(mut self, id: impl crate::IntoTestId<M>) -> Self {
        crate::set_test_id(&mut self.prim.test_id, id);
        self
    }

    /// Receive the imperative-ref handle at mount — synchronously, inside
    /// the mount handler, so before the node's first paint. Each call adds
    /// a receiver: a `bind(ref)` and an `on_handle` on the same view both
    /// get the handle, in the order they were chained.
    pub fn on_handle(mut self, fill: impl FnOnce(ViewHandle) + 'static) -> Self {
        self.prim.ref_fill = Some(match self.prim.ref_fill.take() {
            None => Box::new(fill),
            Some(first) => Box::new(move |h: ViewHandle| {
                first(h.clone());
                fill(h);
            }),
        });
        self
    }

    /// Run `fill` with the handle when the view mounts on a live host —
    /// synchronously in the mount handler, after the
    /// [`on_handle`](Self::on_handle) receivers, and never on a host that
    /// only serializes the tree (`caps::HostOutput::Document`: SSR, static
    /// email). Each call adds a hook, run in chain order.
    pub fn on_mount(mut self, fill: impl FnOnce(ViewHandle) + 'static) -> Self {
        self.prim.on_mount = Some(match self.prim.on_mount.take() {
            None => Box::new(fill),
            Some(first) => Box::new(move |h: ViewHandle| {
                first(h.clone());
                fill(h);
            }),
        });
        self
    }

    pub fn build(self) -> Element {
        item(PrimCell::new(self.prim), self.children)
    }
}

/// Start a `pressable` — a tappable container (no UA chrome).
pub fn pressable(on_press: impl Fn() + 'static) -> PressableBuilder {
    PressableBuilder {
        prim: PressablePrim {
            test_id: None,
            on_press: Rc::new(on_press),
            activation: Value::Const(runtime_shared::PressActivation::Release),
            on_hover: None,
            on_focus: None,
            disabled: None,
            a11y_state: None,
            preserves_focus: Value::Const(false),
            style: None,
            a11y: Default::default(),
            ref_fill: None,
        },
        children: Vec::new(),
    }
}

pub struct PressableBuilder {
    prim: PressablePrim,
    children: Vec<Element>,
}

impl PressableBuilder {
    pub fn child(mut self, child: impl SceneChild) -> Self {
        self.children.push(child.into_child());
        self
    }

    pub fn children(mut self, children: Vec<Element>) -> Self {
        self.children.extend(children);
        self
    }

    pub fn style(mut self, style: impl IntoStyleProp) -> Self {
        self.prim.style = Some(style.into_style_prop());
        self
    }

    pub fn disabled(mut self, disabled: impl IntoValue<bool>) -> Self {
        self.prim.disabled = Some(disabled.into_value());
        self
    }

    /// Live accessibility state, ORed onto the static `a11y` traits. See
    /// [`PressablePrim::a11y_state`].
    pub fn a11y_state(mut self, state: impl IntoValue<AccessibilityTraits>) -> Self {
        self.prim.a11y_state = Some(state.into_value());
        self
    }

    /// As on a view: a press keeps keyboard focus where it was. Live.
    pub fn preserves_focus(mut self, preserve: impl IntoValue<bool>) -> Self {
        self.prim.preserves_focus = preserve.into_value();
        self
    }

    /// Which moment of a pointer press fires the action — the release
    /// (default) or the down. See [`runtime_shared::PressActivation`].
    pub fn activation(mut self, activation: impl IntoValue<runtime_shared::PressActivation>) -> Self {
        self.prim.activation = activation.into_value();
        self
    }

    /// Pointer-enter/leave notifications (`true` on enter), as on a view.
    pub fn on_hover(mut self, handler: impl Fn(bool) + 'static) -> Self {
        self.prim.on_hover = Some(Rc::new(handler));
        self
    }

    /// Keyboard focus entered (`true`) / left (`false`) this pressable
    /// (or a descendant), as on a view. See [`runtime_shared::focus`].
    pub fn on_focus(mut self, handler: impl Fn(bool) + 'static) -> Self {
        self.prim.on_focus = Some(Rc::new(handler));
        self
    }

    pub fn a11y(mut self, a11y: impl Into<crate::a11y_prop::A11yProp>) -> Self {
        self.prim.a11y = a11y.into();
        self
    }

    /// Robot/automation anchor (`test_id = …`): the mount handler
    /// registers this node under `id` in the vocabulary robot registry
    /// (`robot` feature; the slot is inert otherwise).
    pub fn test_id<M>(mut self, id: impl crate::IntoTestId<M>) -> Self {
        crate::set_test_id(&mut self.prim.test_id, id);
        self
    }

    pub fn on_handle(mut self, fill: impl FnOnce(PressableHandle) + 'static) -> Self {
        self.prim.ref_fill = Some(Box::new(fill));
        self
    }

    pub fn build(self) -> Element {
        item(PrimCell::new(self.prim), self.children)
    }
}

/// Start a `scroll_view` — a scrolling container (vertical by default).
pub fn scroll_view() -> ScrollViewBuilder {
    ScrollViewBuilder {
        prim: ScrollViewPrim {
            test_id: None,
            axis: ScrollAxis::Vertical,
            on_scroll: None,
            on_end_reached: None,
            end_reached_threshold: Value::Const(0.0),
            safe_area: None,
            bounces: None,
            always_bounce: None,
            scroll_padding_top: None,
            style: None,
            a11y: Default::default(),
            ref_fill: None,
        },
        children: Vec::new(),
    }
}

pub struct ScrollViewBuilder {
    prim: ScrollViewPrim,
    children: Vec<Element>,
}

impl ScrollViewBuilder {
    pub fn child(mut self, child: impl SceneChild) -> Self {
        self.children.push(child.into_child());
        self
    }

    pub fn children(mut self, children: Vec<Element>) -> Self {
        self.children.extend(children);
        self
    }

    /// `true` scrolls left-right, `false` top-to-bottom (the default). Set
    /// once at mount.
    pub fn horizontal(mut self, horizontal: bool) -> Self {
        self.prim.axis = ScrollAxis::from_horizontal(horizontal);
        self
    }

    /// Which axes scroll. `ScrollAxis::Both` lets content overflow in
    /// both directions; sticky children pin on both. Set once at mount.
    pub fn axis(mut self, axis: ScrollAxis) -> Self {
        self.prim.axis = axis;
        self
    }

    /// Per-offset-change scroll notifications (CSS px / native points).
    pub fn on_scroll(mut self, handler: impl Fn(f32, f32) + 'static) -> Self {
        self.prim.on_scroll = Some(Rc::new(handler));
        self
    }

    /// Fire `handler` when the reader arrives at the end of the scroll
    /// axis — once per arrival. See `ScrollViewPrim::on_end_reached`
    /// for which backends answer it.
    pub fn on_end_reached(mut self, handler: impl Fn() + 'static) -> Self {
        self.prim.on_end_reached = Some(Rc::new(handler));
        self
    }

    /// How close to the end counts as arriving, in logical px.
    /// Defaults to 0 — the very end. Live.
    pub fn end_reached_threshold(mut self, px: impl IntoValue<f32>) -> Self {
        self.prim.end_reached_threshold = px.into_value();
        self
    }

    /// Opt this scroller into — or explicitly OUT of — safe-area inset
    /// adjustment.
    ///
    /// `SafeAreaSides::NONE` is a real opt-out, not a no-op: it tells
    /// the backend to stop adjusting, so the scroller bleeds edge to
    /// edge. Saying nothing at all leaves the platform default, which
    /// on iOS insets a window-spanning scrollport for the status bar.
    pub fn safe_area(mut self, sides: impl IntoValue<SafeAreaSides>) -> Self {
        self.prim.safe_area = Some(sides.into_value());
        self
    }

    /// Clamp the scroll to its content (`false`), or ask for the
    /// platform's overscroll spring (`true`). Saying nothing leaves the
    /// platform default — see `ScrollViewPrim::bounces`.
    /// Whether the scroller bounces with nothing to scroll. `false`
    /// keeps the spring for content that overflows and removes it for
    /// content that fits — see `ScrollViewPrim::always_bounce`.
    pub fn always_bounce(mut self, always: impl IntoValue<bool>) -> Self {
        self.prim.always_bounce = Some(always.into_value());
        self
    }

    /// The band at the top of this scroller that a scroll to an anchor
    /// keeps clear, in logical px (CSS `scroll-padding-top`): the height
    /// of a sticky header drawn over it. Live: a closure or signal is read
    /// when the scroll happens, so a header that changes height at a
    /// breakpoint can pass its height straight through.
    pub fn scroll_padding_top(mut self, px: impl IntoValue<f32>) -> Self {
        self.prim.scroll_padding_top = Some(px.into_value());
        self
    }

    pub fn bounces(mut self, bounces: impl IntoValue<bool>) -> Self {
        self.prim.bounces = Some(bounces.into_value());
        self
    }

    pub fn style(mut self, style: impl IntoStyleProp) -> Self {
        self.prim.style = Some(style.into_style_prop());
        self
    }

    pub fn a11y(mut self, a11y: impl Into<crate::a11y_prop::A11yProp>) -> Self {
        self.prim.a11y = a11y.into();
        self
    }

    /// Robot/automation anchor (`test_id = …`): the mount handler
    /// registers this node under `id` in the vocabulary robot registry
    /// (`robot` feature; the slot is inert otherwise).
    pub fn test_id<M>(mut self, id: impl crate::IntoTestId<M>) -> Self {
        crate::set_test_id(&mut self.prim.test_id, id);
        self
    }

    pub fn on_handle(mut self, fill: impl FnOnce(ScrollViewHandle) + 'static) -> Self {
        self.prim.ref_fill = Some(Box::new(fill));
        self
    }

    pub fn build(self) -> Element {
        item(PrimCell::new(self.prim), self.children)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The distinction the `Option` exists for. Before it, a
    /// `scroll_view` had no way to say "do not adjust me": an empty
    /// `SafeAreaSides` was indistinguishable from the author saying
    /// nothing, so `mount_scroll_view` skipped the backend call and the
    /// platform default (UIKit's `.automatic`) survived. The backends
    /// implemented the opt-out the whole time and it was unreachable.
    #[test]
    fn scroll_view_distinguishes_silence_from_an_explicit_opt_out() {
        // Said nothing — the backend must not be called at all, so the
        // platform default stands.
        assert!(scroll_view().prim.safe_area.is_none());

        // Said NONE — an opt-out, and it has to reach the backend.
        assert_eq!(
            scroll_view().safe_area(SafeAreaSides::NONE).prim.safe_area.map(|v| v.get()),
            Some(SafeAreaSides::NONE)
        );

        // Said something — opted in for those sides.
        assert_eq!(
            scroll_view().safe_area(SafeAreaSides::TOP).prim.safe_area.map(|v| v.get()),
            Some(SafeAreaSides::TOP)
        );
    }

    /// Overscroll is three-state for the same reason the safe area is:
    /// a backend's own default must survive an author who said nothing.
    /// `false` here is a real instruction — "clamp this scroller to its
    /// content" — and it has to be distinguishable from silence, or
    /// every scroll_view in every app would quietly assert the default
    /// and no backend could ever choose differently.
    #[test]
    fn bounces_distinguishes_silence_from_a_stated_preference() {
        assert!(scroll_view().prim.bounces.is_none());
        assert_eq!(scroll_view().bounces(false).prim.bounces.map(|v| v.get()), Some(false));
        assert_eq!(scroll_view().bounces(true).prim.bounces.map(|v| v.get()), Some(true));

        // `always_bounce` is the same three-state contract on a
        // SEPARATE question — whether the spring fires with nothing to
        // scroll — so the two must not collapse into each other. A
        // scroller that states one says nothing about the other.
        assert!(scroll_view().prim.always_bounce.is_none());
        assert_eq!(scroll_view().always_bounce(false).prim.always_bounce.map(|v| v.get()), Some(false));
        assert_eq!(scroll_view().always_bounce(true).prim.always_bounce.map(|v| v.get()), Some(true));
        let only_always = scroll_view().always_bounce(false);
        assert_eq!(
            only_always.prim.bounces.map(|v| v.get()), None,
            "asking for no bounce against fitting content must not also \
             claim the spring itself is unwanted"
        );
        let only_bounces = scroll_view().bounces(false);
        assert!(only_bounces.prim.always_bounce.is_none());
    }

    /// A plain `view`'s safe area is a bare set on purpose: it lowers to
    /// PADDING, where "no sides" and "said nothing" both mean "add
    /// nothing" and there is no third state to express.
    #[test]
    fn plain_view_safe_area_stays_a_bare_set() {
        assert!(view().prim.safe_area.is_none());
        assert_eq!(
            view().safe_area(SafeAreaSides::ALL).prim.safe_area.map(|v| v.get()),
            Some(SafeAreaSides::ALL)
        );
    }
}
