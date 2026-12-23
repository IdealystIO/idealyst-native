//! Form-control widgets: text input / text area, toggle, slider, and
//! the activity indicator.

use std::rc::Rc;

use runtime_shared::accessibility::AccessibilityProps;
use runtime_shared::primitives;
use runtime_shared::Color;

use super::noop;
use super::ExternalOps;

/// The `text_input` + `text_area` primitives (single- and multi-line
/// editors share a handler and a controlled-value pattern).
pub trait TextInputOps: ExternalOps {
    /// A live `text_area` placeholder.
    #[allow(unused_variables)]
    fn update_text_area_placeholder(&mut self, node: &Self::Node, placeholder: Option<&str>) {
        unimplemented!("update_text_area_placeholder not implemented for this backend")
    }

    /// A live `text_area` `wrap`, `min_rows` or `max_rows`.
    #[allow(unused_variables)]
    fn update_text_area_layout(&mut self, node: &Self::Node, wrap: bool, min_rows: Option<u32>, max_rows: Option<u32>) {
        unimplemented!("update_text_area_layout not implemented for this backend")
    }

    /// Create a single-line text input (controlled `value` pattern).
    #[allow(unused_variables)]
    fn create_text_input(
        &mut self,
        initial_value: &str,
        placeholder: Option<&str>,
        on_change: Rc<dyn Fn(String)>,
        on_key_down: Option<primitives::key::KeyDownHandler>,
        on_blur: Option<primitives::text_input::BlurHandler>,
        secure: bool,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        self.missing_primitive_placeholder("text_input (backend compiled without `prim-text-input`)")
    }

    /// Controlled-value write-back.
    #[allow(unused_variables)]
    fn update_text_input_value(&mut self, node: &Self::Node, value: &str) {}

    /// Toggle secure-entry (mask) mode in place.
    #[allow(unused_variables)]
    fn update_text_input_secure(&mut self, node: &Self::Node, secure: bool) {}

    /// Set the soft-keyboard hint ([`KeyboardKind`]) on a text input.
    /// Called once right after `create_text_input` when the author set a
    /// non-`Default` static kind, and again per change of a live source.
    /// Must compose with `secure` in either call order (a backend whose
    /// keyboard and mask share one native setting — Android's `InputType`
    /// — keeps both and recomputes). Default: no-op, the right answer for
    /// every backend without a soft keyboard (desktop, drawn, SSR-less).
    ///
    /// A separate op rather than a `create_text_input` argument so that
    /// the many backends with nothing to do inherit the no-op instead of
    /// each growing an ignored parameter, and so a live kind and a static
    /// one reach the backend through the same call.
    ///
    /// [`KeyboardKind`]: runtime_shared::primitives::text_input::KeyboardKind
    #[allow(unused_variables)]
    fn update_text_input_keyboard(
        &mut self,
        node: &Self::Node,
        keyboard: primitives::text_input::KeyboardKind,
    ) {
    }

    /// Set whether a text input holds something a screen share must not
    /// show ([`ContentSensitivity`]). Called right after
    /// `create_text_input` (before the node is in a window, so a capture
    /// never sees the default) for a static value other than `Auto`, and
    /// per change of a live one. Default: no-op, for every platform without
    /// the setting.
    ///
    /// [`ContentSensitivity`]: runtime_shared::primitives::text_input::ContentSensitivity
    #[allow(unused_variables)]
    fn update_text_input_content_sensitivity(
        &mut self,
        node: &Self::Node,
        sensitivity: primitives::text_input::ContentSensitivity,
    ) {
    }

    /// Set what a text input's or text area's soft-keyboard return key
    /// says ([`ReturnKey`]). Called right after `create_text_input` /
    /// `create_text_area` (before anything can focus it: iOS reads
    /// `returnKeyType` as the keyboard comes up) for a static value other
    /// than `Default`, and per change of a live one. On a text input it is
    /// a label only; the key's press still reports `Enter`. On a text area
    /// `Default` keeps the keyboard's newline key, and any other value
    /// makes the key an action key that reports `Enter` to `on_key_down`
    /// (Android has to drop the IME's multi-line flag for that).
    /// Default: no-op, for every backend without a soft keyboard.
    ///
    /// [`ReturnKey`]: runtime_shared::primitives::text_input::ReturnKey
    #[allow(unused_variables)]
    fn update_text_input_return_key(&mut self, node: &Self::Node, key: primitives::text_input::ReturnKey) {}

    /// Hand pasted images and files on a text input or text area to
    /// `handler` ([`PasteEvent`](runtime_shared::PasteEvent)). Called once
    /// after `create_text_input` / `create_text_area`, only when the author
    /// set `on_paste`. The backend calls the handler synchronously for each
    /// paste that carries at least one image or file, BEFORE the paste's
    /// text lands, and inserts that text unless the handler skipped it
    /// (`runtime_shared::paste::deliver` keeps the rule). A text-only paste
    /// never reaches it. Default: no-op, for a backend whose field can't
    /// see a paste's non-text items.
    #[allow(unused_variables)]
    fn set_text_input_paste_handler(&mut self, node: &Self::Node, handler: runtime_shared::PasteHandler) {}

    /// Install a focus-change notifier (`handler(true)` on focus gain).
    #[allow(unused_variables)]
    fn set_text_input_focus_handler(&mut self, node: &Self::Node, handler: Rc<dyn Fn(bool)>) {}

    /// Update the placeholder in place (`None` clears).
    #[allow(unused_variables)]
    fn update_text_input_placeholder(&mut self, node: &Self::Node, placeholder: Option<&str>) {}

    /// Set the placeholder's ink (`None`: the toolkit's own). Called once
    /// after `create_text_input` for a static `Some`, and per change of a
    /// live source. Default: no-op, for a backend that draws no placeholder.
    #[allow(unused_variables)]
    fn update_text_input_placeholder_color(&mut self, node: &Self::Node, color: Option<&Color>) {}

    /// Create a multi-line text editor (row-bounded intrinsic growth).
    #[allow(unused_variables)]
    fn create_text_area(
        &mut self,
        initial_value: &str,
        placeholder: Option<&str>,
        wrap: bool,
        min_rows: Option<u32>,
        max_rows: Option<u32>,
        on_change: Rc<dyn Fn(String)>,
        on_key_down: Option<primitives::key::KeyDownHandler>,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        self.missing_primitive_placeholder("text_area (backend compiled without `prim-text-input`)")
    }

    /// Report caret and selection moves on a text area to `listener`,
    /// as `(start, end)` in UTF-16 code units (the mount handler turns
    /// them into byte ranges). Called once after `create_text_area`, only
    /// when the author set `on_selection_change`. The listener must fire
    /// for every change of the native selection — a typed character, an
    /// arrow key, a click, a programmatic `set_selection` — and may fire
    /// again with an unchanged range (the handler drops repeats).
    /// Default: no-op, for a backend with no native selection.
    #[allow(unused_variables)]
    fn set_text_area_selection_listener(&mut self, node: &Self::Node, listener: Rc<dyn Fn(usize, usize)>) {}

    /// Controlled-value write-back for the text area.
    #[allow(unused_variables)]
    fn update_text_area_value(&mut self, node: &Self::Node, value: &str) {}

    /// The text area's placeholder ink — same contract as
    /// [`update_text_input_placeholder_color`](Self::update_text_input_placeholder_color).
    #[allow(unused_variables)]
    fn update_text_area_placeholder_color(&mut self, node: &Self::Node, color: Option<&Color>) {}

    /// Imperative-ref handle for a text input. Default: no-op.
    #[allow(unused_variables)]
    fn make_text_input_handle(&self, node: &Self::Node) -> primitives::text_input::TextInputHandle {
        primitives::text_input::TextInputHandle::new(Rc::new(()), &noop::NoopTextInputOps)
    }

    /// Imperative-ref handle for a text area. Default: no-op.
    #[allow(unused_variables)]
    fn make_text_area_handle(&self, node: &Self::Node) -> primitives::text_area::TextAreaHandle {
        primitives::text_area::TextAreaHandle::new(Rc::new(()), &noop::NoopTextAreaOps)
    }
}

/// The `toggle` primitive (switch / checkbox).
pub trait ToggleOps: ExternalOps {
    /// Create a toggle with initial value + change callback.
    #[allow(unused_variables)]
    fn create_toggle(
        &mut self,
        initial_value: bool,
        on_change: Rc<dyn Fn(bool)>,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        self.missing_primitive_placeholder("toggle (backend compiled without `prim-toggle`)")
    }

    /// Controlled-value write-back.
    #[allow(unused_variables)]
    fn update_toggle_value(&mut self, node: &Self::Node, value: bool) {}

    /// Imperative-ref handle for a toggle. Default: no-op.
    #[allow(unused_variables)]
    fn make_toggle_handle(&self, node: &Self::Node) -> primitives::toggle::ToggleHandle {
        primitives::toggle::ToggleHandle::new(Rc::new(()), &noop::NoopToggleOps)
    }
}

/// The `slider` primitive.
pub trait SliderOps: ExternalOps {
    /// A live slider `min`, `max` or `step`. The handler re-sends the value
    /// after it, so a value the old range clamped comes back.
    #[allow(unused_variables)]
    fn update_slider_range(&mut self, node: &Self::Node, min: f32, max: f32, step: Option<f32>) {
        unimplemented!("update_slider_range not implemented for this backend")
    }

    /// Create a slider (min/max/step static after creation).
    #[allow(unused_variables)]
    fn create_slider(
        &mut self,
        initial_value: f32,
        min: f32,
        max: f32,
        step: Option<f32>,
        on_change: Rc<dyn Fn(f32)>,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        self.missing_primitive_placeholder("slider (backend compiled without `prim-slider`)")
    }

    /// Controlled-value write-back.
    #[allow(unused_variables)]
    fn update_slider_value(&mut self, node: &Self::Node, value: f32) {}

    /// Imperative-ref handle for a slider. Default: no-op.
    #[allow(unused_variables)]
    fn make_slider_handle(&self, node: &Self::Node) -> primitives::slider::SliderHandle {
        primitives::slider::SliderHandle::new(Rc::new(()), &noop::NoopSliderOps)
    }
}

/// The `activity_indicator` primitive (loading spinner).
pub trait ActivityIndicatorOps: ExternalOps {
    /// A live spinner colour.
    #[allow(unused_variables)]
    fn update_activity_indicator_color(&mut self, node: &Self::Node, color: Option<&Color>) {
        unimplemented!("update_activity_indicator_color not implemented for this backend")
    }

    /// Create a loading spinner. `color` is static; a live `size` reaches
    /// [`update_activity_indicator_size`](Self::update_activity_indicator_size).
    #[allow(unused_variables)]
    fn create_activity_indicator(
        &mut self,
        size: primitives::activity_indicator::ActivityIndicatorSize,
        color: Option<&runtime_shared::Color>,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        self.missing_primitive_placeholder(
            "activity_indicator (backend compiled without `prim-activity`)",
        )
    }

    /// Re-apply a live `size` source in place. The widget takes the new size
    /// and the layout follows: a backend whose node has a measurer marks it
    /// dirty and schedules a pass, as it does for changed text.
    #[allow(unused_variables)]
    fn update_activity_indicator_size(
        &mut self,
        node: &Self::Node,
        size: primitives::activity_indicator::ActivityIndicatorSize,
    ) {
        // default: no-op
    }

    /// Imperative-ref handle for an activity indicator. Default: no-op.
    #[allow(unused_variables)]
    fn make_activity_indicator_handle(
        &self,
        node: &Self::Node,
    ) -> primitives::activity_indicator::ActivityIndicatorHandle {
        primitives::activity_indicator::ActivityIndicatorHandle::new(
            Rc::new(()),
            &noop::NoopActivityIndicatorOps,
        )
    }
}
