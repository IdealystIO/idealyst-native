//! Form-control builders: `toggle()`, `slider()`,
//! `activity_indicator()`, `text_input()`, `text_area()`.

use std::rc::Rc;

use runtime_shared::primitives::activity_indicator::{
    ActivityIndicatorHandle, ActivityIndicatorSize,
};
use runtime_shared::primitives::key::{KeyEvent, KeyOutcome};
use runtime_shared::primitives::slider::SliderHandle;
use runtime_shared::primitives::text_area::TextAreaHandle;
use runtime_shared::primitives::text_input::{ContentSensitivity, KeyboardKind, ReturnKey, TextInputHandle};
use runtime_shared::primitives::toggle::ToggleHandle;
use runtime_shared::Color;
use runtime_scene::{item, Element};
use runtime_world::{IntoValue, Value};

use crate::prims::{
    ActivityIndicatorPrim, PrimCell, SliderPrim, TextAreaPrim, TextInputPrim, TogglePrim,
};
use crate::style_attach::IntoStyleProp;

/// A `Value<T>` for an `Option<T>` slot that is set.
fn some_value<T: 'static>(v: Value<T>) -> Value<Option<T>> {
    match v {
        Value::Const(v) => Value::Const(Some(v)),
        Value::Dyn(f) => Value::Dyn(Box::new(move || Some(f()))),
    }
}

/// Start a `toggle` (controlled): `value` is the source of truth,
/// `on_change` reports native flips.
pub fn toggle() -> ToggleBuilder {
    ToggleBuilder {
        prim: TogglePrim {
            test_id: None,
            value: Value::Const(false),
            on_change: Rc::new(|_| {}),
            disabled: None,
            style: None,
            a11y: Default::default(),
            ref_fill: None,
        },
    }
}

pub struct ToggleBuilder {
    prim: TogglePrim,
}

impl ToggleBuilder {
    pub fn value(mut self, value: impl IntoValue<bool>) -> Self {
        self.prim.value = value.into_value();
        self
    }

    pub fn on_change(mut self, f: impl Fn(bool) + 'static) -> Self {
        self.prim.on_change = Rc::new(f);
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
    pub fn test_id(mut self, id: impl Into<std::borrow::Cow<'static, str>>) -> Self {
        self.prim.test_id = crate::automation_id(id);
        self
    }

    /// Inert switch — static or live. Not flippable, not
    /// keyboard-focusable, `on_change` never fires, and the `DISABLED`
    /// state bit is set. See
    /// [`TogglePrim::disabled`](crate::prims::TogglePrim::disabled).
    pub fn disabled(mut self, disabled: impl IntoValue<bool>) -> Self {
        self.prim.disabled = Some(disabled.into_value());
        self
    }

    pub fn on_handle(mut self, fill: impl FnOnce(ToggleHandle) + 'static) -> Self {
        self.prim.ref_fill = Some(Box::new(fill));
        self
    }

    pub fn build(self) -> Element {
        item(PrimCell::new(self.prim), Vec::new())
    }
}

/// Start a `slider` (controlled), default range `0.0..=1.0`, no step.
pub fn slider() -> SliderBuilder {
    SliderBuilder {
        prim: SliderPrim {
            test_id: None,
            value: Value::Const(0.0),
            on_change: Rc::new(|_| {}),
            min: Value::Const(0.0),
            max: Value::Const(1.0),
            step: None,
            disabled: None,
            style: None,
            a11y: Default::default(),
            ref_fill: None,
        },
    }
}

pub struct SliderBuilder {
    prim: SliderPrim,
}

impl SliderBuilder {
    pub fn value(mut self, value: impl IntoValue<f32>) -> Self {
        self.prim.value = value.into_value();
        self
    }

    pub fn on_change(mut self, f: impl Fn(f32) + 'static) -> Self {
        self.prim.on_change = Rc::new(f);
        self
    }

    /// Inclusive min/max. Live.
    pub fn range(mut self, min: impl IntoValue<f32>, max: impl IntoValue<f32>) -> Self {
        self.prim.min = min.into_value();
        self.prim.max = max.into_value();
        self
    }

    /// Discrete step (values snap before dispatch, uniformly across
    /// backends). Live.
    pub fn step(mut self, step: impl IntoValue<f32>) -> Self {
        self.prim.step = Some(step.into_value());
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
    pub fn test_id(mut self, id: impl Into<std::borrow::Cow<'static, str>>) -> Self {
        self.prim.test_id = crate::automation_id(id);
        self
    }

    /// Inert slider — static or live. Same contract as
    /// [`ToggleBuilder::disabled`].
    pub fn disabled(mut self, disabled: impl IntoValue<bool>) -> Self {
        self.prim.disabled = Some(disabled.into_value());
        self
    }

    pub fn on_handle(mut self, fill: impl FnOnce(SliderHandle) + 'static) -> Self {
        self.prim.ref_fill = Some(Box::new(fill));
        self
    }

    pub fn build(self) -> Element {
        item(PrimCell::new(self.prim), Vec::new())
    }
}

/// Start an `activity_indicator` (loading spinner), default `Small`.
pub fn activity_indicator() -> ActivityIndicatorBuilder {
    ActivityIndicatorBuilder {
        prim: ActivityIndicatorPrim {
            test_id: None,
            size: Value::Const(ActivityIndicatorSize::default()),
            color: None,
            style: None,
            a11y: Default::default(),
            ref_fill: None,
        },
    }
}

pub struct ActivityIndicatorBuilder {
    prim: ActivityIndicatorPrim,
}

impl ActivityIndicatorBuilder {
    /// The spinner's size. Live.
    pub fn size(mut self, size: impl IntoValue<ActivityIndicatorSize>) -> Self {
        self.prim.size = size.into_value();
        self
    }

    /// Live size — the spinner resizes in place.
    pub fn size_dyn(mut self, f: impl Fn() -> ActivityIndicatorSize + 'static) -> Self {
        self.prim.size = Value::Dyn(Box::new(f));
        self
    }

    /// The spinner's colour. Live.
    pub fn color(mut self, color: impl IntoValue<Color>) -> Self {
        self.prim.color = Some(color.into_value());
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
    pub fn test_id(mut self, id: impl Into<std::borrow::Cow<'static, str>>) -> Self {
        self.prim.test_id = crate::automation_id(id);
        self
    }

    pub fn on_handle(mut self, fill: impl FnOnce(ActivityIndicatorHandle) + 'static) -> Self {
        self.prim.ref_fill = Some(Box::new(fill));
        self
    }

    pub fn build(self) -> Element {
        item(PrimCell::new(self.prim), Vec::new())
    }
}

/// Start a `text_input` (controlled single-line editor).
pub fn text_input() -> TextInputBuilder {
    TextInputBuilder {
        prim: TextInputPrim {
            test_id: None,
            value: Value::Const(String::new()),
            on_change: Rc::new(|_| {}),
            on_key_down: None,
            on_blur: None,
            on_focus: None,
            on_paste: None,
            placeholder: Value::Const(None),
            secure: Value::Const(false),
            keyboard: Value::Const(KeyboardKind::Default),
            content_sensitivity: Value::Const(ContentSensitivity::Auto),
            return_key: Value::Const(ReturnKey::Default),
            placeholder_color: Value::Const(None),
            autofocus: false,
            disabled: None,
            style: None,
            a11y: Default::default(),
            ref_fill: None,
        },
    }
}

pub struct TextInputBuilder {
    prim: TextInputPrim,
}

impl TextInputBuilder {
    pub fn value(mut self, value: impl IntoValue<String>) -> Self {
        self.prim.value = value.into_value();
        self
    }

    pub fn on_change(mut self, f: impl Fn(String) + 'static) -> Self {
        self.prim.on_change = Rc::new(f);
        self
    }

    pub fn on_key_down(mut self, f: impl Fn(&KeyEvent) -> KeyOutcome + 'static) -> Self {
        self.prim.on_key_down = Some(Rc::new(f));
        self
    }

    /// Blur notifier; the returned
    /// [`BlurOutcome`](runtime_shared::primitives::text_input::BlurOutcome)
    /// lets the handler veto/redirect the blur.
    pub fn on_blur(
        mut self,
        f: impl Fn() -> runtime_shared::primitives::text_input::BlurOutcome + 'static,
    ) -> Self {
        self.prim.on_blur = Some(Rc::new(f));
        self
    }

    /// Focus-change notifier (`true` on focus gain).
    pub fn on_focus(mut self, f: impl Fn(bool) + 'static) -> Self {
        self.prim.on_focus = Some(Rc::new(f));
        self
    }

    /// Images and files pasted into the field. Runs only for a paste that
    /// carries at least one; its text still inserts unless the handler
    /// calls [`PasteEvent::skip_text`](runtime_shared::PasteEvent::skip_text).
    pub fn on_paste(mut self, f: impl Fn(&runtime_shared::PasteEvent) + 'static) -> Self {
        self.prim.on_paste = Some(Rc::new(f));
        self
    }

    /// The placeholder. Live.
    pub fn placeholder(mut self, text: impl IntoValue<String>) -> Self {
        self.prim.placeholder = some_value(text.into_value());
        self
    }

    /// Live placeholder (`None` clears).
    pub fn placeholder_dyn(mut self, f: impl Fn() -> Option<String> + 'static) -> Self {
        self.prim.placeholder = Value::Dyn(Box::new(f));
        self
    }

    /// Static placeholder ink ([`TextInputPrim::placeholder_color`]).
    pub fn placeholder_color(mut self, color: Color) -> Self {
        self.prim.placeholder_color = Value::Const(Some(color));
        self
    }

    /// Live placeholder ink, re-applied in place when it changes (a theme
    /// swap); `None` returns to the toolkit's own.
    pub fn placeholder_color_dyn(mut self, f: impl Fn() -> Option<Color> + 'static) -> Self {
        self.prim.placeholder_color = Value::Dyn(Box::new(f));
        self
    }

    /// Secure-entry (mask) mode — static or live (a `Dyn` source toggles
    /// the mask in place without rebuilding the input).
    pub fn secure(mut self, secure: impl IntoValue<bool>) -> Self {
        self.prim.secure = secure.into_value();
        self
    }

    /// Static soft-keyboard hint ([`KeyboardKind`]). Mobile backends pick
    /// the matching on-screen keyboard; backends without a soft keyboard
    /// ignore it. (A plain setter plus [`Self::keyboard_dyn`], like
    /// `activity_indicator`'s `size`: `IntoValue` can't be implemented for
    /// a `runtime-shared` type here — neither the trait nor the type is
    /// this crate's.)
    pub fn keyboard(mut self, keyboard: KeyboardKind) -> Self {
        self.prim.keyboard = Value::Const(keyboard);
        self
    }

    /// Live soft-keyboard hint: re-applied in place (no rebuild) whenever
    /// the closure's dependencies change.
    pub fn keyboard_dyn(mut self, f: impl Fn() -> KeyboardKind + 'static) -> Self {
        self.prim.keyboard = Value::Dyn(Box::new(f));
        self
    }

    /// Whether the field holds something a screen share must not show
    /// ([`ContentSensitivity`]).
    pub fn content_sensitivity(mut self, sensitivity: ContentSensitivity) -> Self {
        self.prim.content_sensitivity = Value::Const(sensitivity);
        self
    }

    /// Live [`Self::content_sensitivity`], re-applied in place.
    pub fn content_sensitivity_dyn(mut self, f: impl Fn() -> ContentSensitivity + 'static) -> Self {
        self.prim.content_sensitivity = Value::Dyn(Box::new(f));
        self
    }

    /// What the soft keyboard's return key says ([`ReturnKey`]).
    pub fn return_key(mut self, key: ReturnKey) -> Self {
        self.prim.return_key = Value::Const(key);
        self
    }

    /// Live [`Self::return_key`], re-applied in place.
    pub fn return_key_dyn(mut self, f: impl Fn() -> ReturnKey + 'static) -> Self {
        self.prim.return_key = Value::Dyn(Box::new(f));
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
    pub fn test_id(mut self, id: impl Into<std::borrow::Cow<'static, str>>) -> Self {
        self.prim.test_id = crate::automation_id(id);
        self
    }

    /// Focus the field once, right after it mounts (HTML `autofocus`).
    /// Mount-time only; the last autofocus field mounted wins. See
    /// [`TextInputPrim::autofocus`](crate::prims::TextInputPrim::autofocus).
    /// Set once at mount.
    pub fn autofocus(mut self, autofocus: bool) -> Self {
        self.prim.autofocus = autofocus;
        self
    }

    /// Inert field — static or live. Not editable, not keyboard-focusable,
    /// `on_change` never fires, and the `DISABLED` state bit is set. See
    /// [`TextInputPrim::disabled`](crate::prims::TextInputPrim::disabled).
    pub fn disabled(mut self, disabled: impl IntoValue<bool>) -> Self {
        self.prim.disabled = Some(disabled.into_value());
        self
    }

    pub fn on_handle(mut self, fill: impl FnOnce(TextInputHandle) + 'static) -> Self {
        self.prim.ref_fill = Some(Box::new(fill));
        self
    }

    pub fn build(self) -> Element {
        item(PrimCell::new(self.prim), Vec::new())
    }
}

/// Start a `text_area` (controlled multi-line editor; soft-wrap on,
/// unbounded autogrow by default).
pub fn text_area() -> TextAreaBuilder {
    TextAreaBuilder {
        prim: TextAreaPrim {
            test_id: None,
            value: Value::Const(String::new()),
            on_change: Rc::new(|_| {}),
            on_key_down: None,
            on_selection_change: None,
            on_paste: None,
            placeholder: Value::Const(None),
            placeholder_color: Value::Const(None),
            wrap: Value::Const(true),
            min_rows: None,
            max_rows: None,
            return_key: Value::Const(ReturnKey::Default),
            autofocus: false,
            disabled: None,
            style: None,
            a11y: Default::default(),
            ref_fill: None,
        },
    }
}

pub struct TextAreaBuilder {
    prim: TextAreaPrim,
}

impl TextAreaBuilder {
    pub fn value(mut self, value: impl IntoValue<String>) -> Self {
        self.prim.value = value.into_value();
        self
    }

    pub fn on_change(mut self, f: impl Fn(String) + 'static) -> Self {
        self.prim.on_change = Rc::new(f);
        self
    }

    pub fn on_key_down(mut self, f: impl Fn(&KeyEvent) -> KeyOutcome + 'static) -> Self {
        self.prim.on_key_down = Some(Rc::new(f));
        self
    }

    /// Called with the selection as a byte range into the value whenever
    /// the caret moves or the selection changes, including moves that
    /// change no text (arrow keys, a click).
    pub fn on_selection_change(mut self, f: impl Fn(std::ops::Range<usize>) + 'static) -> Self {
        self.prim.on_selection_change = Some(Rc::new(f));
        self
    }

    /// Images and files pasted into the area — same contract as
    /// [`TextInputBuilder::on_paste`].
    pub fn on_paste(mut self, f: impl Fn(&runtime_shared::PasteEvent) + 'static) -> Self {
        self.prim.on_paste = Some(Rc::new(f));
        self
    }

    /// The placeholder. Live.
    pub fn placeholder(mut self, text: impl IntoValue<String>) -> Self {
        self.prim.placeholder = some_value(text.into_value());
        self
    }

    /// Static placeholder ink ([`TextAreaPrim::placeholder_color`]).
    pub fn placeholder_color(mut self, color: Color) -> Self {
        self.prim.placeholder_color = Value::Const(Some(color));
        self
    }

    /// Live placeholder ink — see [`TextInputBuilder::placeholder_color_dyn`].
    pub fn placeholder_color_dyn(mut self, f: impl Fn() -> Option<Color> + 'static) -> Self {
        self.prim.placeholder_color = Value::Dyn(Box::new(f));
        self
    }

    /// Soft-wrap long lines (the default). Live.
    pub fn wrap(mut self, wrap: impl IntoValue<bool>) -> Self {
        self.prim.wrap = wrap.into_value();
        self
    }

    /// The autogrow floor, in rows. Live.
    pub fn min_rows(mut self, rows: impl IntoValue<u32>) -> Self {
        self.prim.min_rows = Some(rows.into_value());
        self
    }

    /// The autogrow ceiling, in rows. Live.
    pub fn max_rows(mut self, rows: impl IntoValue<u32>) -> Self {
        self.prim.max_rows = Some(rows.into_value());
        self
    }

    /// What the soft keyboard's return key says ([`ReturnKey`]):
    /// `Default` keeps the newline key; any other value labels it and
    /// makes it report `Enter` to `on_key_down`, so a chat box can send.
    pub fn return_key(mut self, key: ReturnKey) -> Self {
        self.prim.return_key = Value::Const(key);
        self
    }

    /// Live [`Self::return_key`], re-applied in place.
    pub fn return_key_dyn(mut self, f: impl Fn() -> ReturnKey + 'static) -> Self {
        self.prim.return_key = Value::Dyn(Box::new(f));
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
    pub fn test_id(mut self, id: impl Into<std::borrow::Cow<'static, str>>) -> Self {
        self.prim.test_id = crate::automation_id(id);
        self
    }

    /// Focus the field once, right after it mounts (HTML `autofocus`).
    /// Mount-time only; the last autofocus field mounted wins. See
    /// [`TextInputPrim::autofocus`](crate::prims::TextInputPrim::autofocus).
    /// Set once at mount.
    pub fn autofocus(mut self, autofocus: bool) -> Self {
        self.prim.autofocus = autofocus;
        self
    }

    /// Inert text area — static or live. Same contract as
    /// [`TextInputBuilder::disabled`].
    pub fn disabled(mut self, disabled: impl IntoValue<bool>) -> Self {
        self.prim.disabled = Some(disabled.into_value());
        self
    }

    pub fn on_handle(mut self, fill: impl FnOnce(TextAreaHandle) + 'static) -> Self {
        self.prim.ref_fill = Some(Box::new(fill));
        self
    }

    pub fn build(self) -> Element {
        item(PrimCell::new(self.prim), Vec::new())
    }
}
