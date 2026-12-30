//! View creation, raw input channels, and the pressable container.

use std::rc::Rc;

use runtime_shared::accessibility::AccessibilityProps;
use runtime_shared::{
    FileDropHandler, FocusWithinHandler, HoverHandler, TouchHandler, TouchId, ViewHandle,
    WheelHandler,
};
use runtime_scene::Host;

use super::noop;

/// The `view` primitive — the container every other default lowers to
/// (via supertrait bounds, every default that degrades to a plain
/// container). Mounted by `handlers/view.rs`.
pub trait ViewOps: Host {
    /// Create a plain container node.
    fn create_view(&mut self, a11y: &AccessibilityProps) -> Self::Node;

    /// Imperative-ref handle for a view. Default: type-correct no-op.
    #[allow(unused_variables)]
    fn make_view_handle(&self, node: &Self::Node) -> ViewHandle {
        ViewHandle::new(Rc::new(()), &noop::NoopViewOps)
    }

    /// Name `node` as an in-page anchor (`view(anchor = "…")`), once, at
    /// mount. A document host writes it as the element's `id`, so a
    /// `#name` URL reaches it before the app runs (SSR) and the browser's
    /// own fragment handling agrees with the framework's.
    ///
    /// Default: no-op. Scrolling to an anchor never depends on this: the
    /// vocabulary keeps the name → node lookup on every backend
    /// (`handlers::nav_anchor`).
    #[allow(unused_variables)]
    fn set_anchor(&mut self, node: &Self::Node, name: &str) {}

    /// The gap kept above `node` when it is scrolled to as an anchor, in
    /// logical px (CSS `scroll-margin-top`). Called at mount and again when
    /// a live value changes.
    ///
    /// Default: no-op, for the same reason as [`Self::set_anchor`]: the
    /// vocabulary applies the gap itself. A document host writes it as
    /// CSS so the browser's own jump to `#name` stops at the same place.
    #[allow(unused_variables)]
    fn set_scroll_margin_top(&mut self, node: &Self::Node, px: f32) {}
}

/// Raw input channels installed on already-created nodes: touch, wheel,
/// hover, keyboard focus-within, OS file drag-and-drop, and the
/// focus-preservation mark.
/// Third-party nodes get `on_touch`/`on_hover` too — which is why these
/// live apart from [`ViewOps`].
pub trait InputOps: Host {
    /// A live `preserves_focus`: turn the mark from
    /// [`mark_preserves_focus`](Self::mark_preserves_focus) on or off after
    /// mount. Called only when the value changes.
    #[allow(unused_variables)]
    fn set_preserves_focus(&mut self, node: &Self::Node, preserve: bool) {
        unimplemented!("set_preserves_focus not implemented for this backend")
    }

    /// Wire `handler` to the platform's raw touch delivery for `node`.
    #[allow(unused_variables)]
    fn install_touch_handler(&mut self, node: &Self::Node, handler: TouchHandler) {
        // default: no-op
    }

    /// A handler claimed this touch; suppress competing native
    /// consumers (scroll containers, system gestures).
    #[allow(unused_variables)]
    fn claim_touch(&mut self, node: &Self::Node, touch_id: TouchId) {
        // default: no-op
    }

    /// Wire `handler` to the desktop wheel / magnify source.
    #[allow(unused_variables)]
    fn install_wheel_handler(&mut self, node: &Self::Node, handler: WheelHandler) {
        // default: no-op
    }

    /// Wire `handler` to pointer-enter/leave (`true` on enter).
    #[allow(unused_variables)]
    fn install_hover_handler(&mut self, node: &Self::Node, handler: HoverHandler) {
        // default: no-op
    }

    /// Wire `handler` to keyboard focus entering (`true`) / leaving
    /// (`false`) `node` or any descendant — focus-within, gated on
    /// keyboard focus (`:focus-visible`), see
    /// [`runtime_shared::focus`]. Called for a `view` / `pressable` with
    /// an `on_focus`. A backend may report raw transitions (repeats,
    /// a `false` while nothing was focused): the vocabulary dedups.
    ///
    /// Default: no-op, for a backend with no keyboard-focus model.
    #[allow(unused_variables)]
    fn install_focus_handler(&mut self, node: &Self::Node, handler: FocusWithinHandler) {
        // default: no-op
    }

    /// Make `node` a keyboard focus target (`view(focusable = …)`), or stop
    /// it being one. While focusable it is a tab stop in the platform's
    /// order and a pointer press on it takes focus; turning it off while it
    /// holds focus blurs it. Called once at mount and again when a reactive
    /// `focusable` changes. A view never made focusable can't be focused,
    /// so its key and text handlers never fire.
    ///
    /// Default: no-op, for a backend with no keyboard focus.
    #[allow(unused_variables)]
    fn set_focusable(&mut self, node: &Self::Node, focusable: bool) {
        // default: no-op
    }

    /// Wire a focusable view's key handlers: `down` for every key press
    /// (and auto-repeat) while `node` holds focus, `up` for each release.
    /// Either may be `None`. They run before the app-level keyboard sink
    /// (`on_key` listeners), which still hears a key the view prevented.
    /// `PreventDefault` from `down` stops the platform's default for the
    /// key: focus traversal for Tab, scrolling for Space and the arrows on
    /// web, the overlay Escape dismissal, and the key becoming `on_text`.
    /// Events carry `selection_start`/`selection_end` of `0`.
    ///
    /// Default: no-op.
    #[allow(unused_variables)]
    fn install_key_handlers(
        &mut self,
        node: &Self::Node,
        down: Option<runtime_shared::primitives::key::KeyDownHandler>,
        up: Option<runtime_shared::KeyUpHandler>,
    ) {
        // default: no-op
    }

    /// Make a focusable view a text client (`view(on_text = …)`): while it
    /// holds focus, the platform's input method, soft keyboard, dictation
    /// and paste deliver their text to `handler`, and a key down that was
    /// not prevented and makes a character arrives as
    /// [`TextEventSource::Typed`](runtime_shared::TextEventSource::Typed).
    /// Commit-only: an input method's composition is not shown inline, and
    /// its result arrives as one [`Ime`](runtime_shared::TextEventSource::Ime)
    /// event. No text is kept in any native field between events.
    ///
    /// Default: no-op.
    #[allow(unused_variables)]
    fn install_text_handler(&mut self, node: &Self::Node, handler: runtime_shared::TextHandler) {
        // default: no-op
    }

    /// Wire `handler` to `node`'s OWN focus (`view(on_focus_change = …)`):
    /// `true` when it takes focus, by a press, Tab or `ViewHandle::focus`,
    /// and `false` when it loses it. Unlike
    /// [`install_focus_handler`](Self::install_focus_handler) this is not
    /// focus-within and counts pointer focus too. A backend may report
    /// repeats; the vocabulary dedups. Installed only on a focusable view.
    ///
    /// Default: no-op.
    #[allow(unused_variables)]
    fn install_own_focus_handler(&mut self, node: &Self::Node, handler: runtime_shared::FocusWithinHandler) {
        // default: no-op
    }

    /// Mark `node`'s subtree as focus-preserving: a press inside it
    /// must not blur the focused text input (combobox capability).
    #[allow(unused_variables)]
    fn mark_preserves_focus(&mut self, node: &Self::Node) {
        // default: no-op
    }

    /// `view(keeps_keyboard = true)`: on a phone, a tap on `node` or
    /// anything in it leaves the soft keyboard up, as a tap on a button
    /// does. Called once at mount.
    ///
    /// Only the backends with a tap-outside keyboard dismissal (iOS and
    /// Android) read it. It says nothing about focus, so a backend where a
    /// press moves focus keeps the default no-op and the press moves focus
    /// as usual.
    #[allow(unused_variables)]
    fn mark_keeps_keyboard(&mut self, node: &Self::Node) {
        // default: no-op
    }

    /// Wire `handler` to the OS file drag-and-drop machinery.
    #[allow(unused_variables)]
    fn install_file_drop_handler(&mut self, node: &Self::Node, handler: FileDropHandler) {
        // default: no-op
    }
}

/// The `pressable` primitive — a tappable container. `: ViewOps` because
/// the default degrades to a plain (non-tappable) view.
pub trait PressableOps: ViewOps {
    /// A live `pressable(activation = …)`: change which moment of a press
    /// fires the action. Called only when the value changes.
    #[allow(unused_variables)]
    fn set_pressable_activation(
        &mut self,
        node: &Self::Node,
        on_press: Rc<dyn Fn()>,
        activation: runtime_shared::PressActivation,
    ) {
        unimplemented!("set_pressable_activation not implemented for this backend")
    }

    /// Tappable container with a click handler attached.
    #[allow(unused_variables)]
    fn create_pressable(&mut self, on_click: Rc<dyn Fn()>, a11y: &AccessibilityProps) -> Self::Node {
        self.create_view(a11y)
    }

    /// Tappable container whose `on_press` fires as the primary pointer
    /// goes DOWN on it ([`PressActivation::Down`](runtime_shared::PressActivation)),
    /// not on release. Everything else matches [`create_pressable`]: the
    /// same node kind, focusability, a11y and keyboard activation.
    ///
    /// The contract every implementation keeps:
    /// - a primary press fires `on_press` once, at the down;
    /// - the rest of that press (moves, the release, wherever it lands)
    ///   fires nothing more and does not reach ancestors;
    /// - a secondary press fires nothing;
    /// - keyboard / assistive-tech activation and
    ///   [`PressableOps::click`](runtime_shared::PressableOps::click) fire
    ///   `on_press` once, as for a release-mode pressable.
    ///
    /// A touch backend also reports the held FINGER's travel after the down
    /// (`runtime_shared::held_press::report`: each move, then the lift or
    /// cancel), so something the press opened can follow it. Mouse presses
    /// need nothing extra; `pointer_input` already carries them app-wide.
    ///
    /// No default fallback to release: a backend that silently fired on
    /// release would render the same tree with different behaviour, so a
    /// backend without support panics at mount instead.
    ///
    /// [`create_pressable`]: PressableOps::create_pressable
    #[allow(unused_variables)]
    fn create_pressable_on_down(&mut self, on_press: Rc<dyn Fn()>, a11y: &AccessibilityProps) -> Self::Node {
        panic!(
            "this backend does not implement `PressableOps::create_pressable_on_down`, \
             so a pressable with `PressActivation::Down` cannot mount on it"
        )
    }

    /// Imperative-ref handle for a pressable. Default: no-op.
    #[allow(unused_variables)]
    fn make_pressable_handle(&self, node: &Self::Node) -> runtime_shared::PressableHandle {
        runtime_shared::PressableHandle::new(Rc::new(()), &noop::NoopPressableOps)
    }
}
