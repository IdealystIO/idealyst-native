//! Form-control payloads: `toggle`, `slider`, `activity_indicator`,
//! `text_input`, `text_area`.

use std::rc::Rc;

use runtime_shared::accessibility::AccessibilityProps;
use runtime_shared::primitives::activity_indicator::{
    ActivityIndicatorHandle, ActivityIndicatorSize,
};
use runtime_shared::primitives::key::KeyDownHandler;
use runtime_shared::primitives::slider::SliderHandle;
use runtime_shared::primitives::text_area::TextAreaHandle;
use runtime_shared::primitives::text_input::{
    BlurHandler, ContentSensitivity, FocusHandler, KeyboardKind, ReturnKey, TextInputHandle,
};
use runtime_shared::primitives::toggle::ToggleHandle;
use runtime_shared::Color;
use runtime_world::Value;

use crate::style_attach::StyleProp;

/// The `toggle` primitive — controlled pattern:
/// `value` is the source of truth, written back into the widget by the
/// binding (one `update_toggle_value` at mount, then per change);
/// `on_change` reports native flips upward.
pub struct TogglePrim {
    /// Robot/automation anchor (`test_id = …`). Always present so the
    /// builder setter compiles in every build; read only by the
    /// `robot`-feature registration in the mount handler.
    pub test_id: Option<crate::TestId>,
    pub value: Value<bool>,
    pub on_change: Rc<dyn Fn(bool)>,
    /// Make the switch inert: `None` (the default) attaches nothing.
    /// `Some` binds the disabled state — static or live — the way
    /// [`TextInputPrim::disabled`] does: the backend's `set_disabled`
    /// (native: not flippable and not keyboard-focusable —
    /// `<input type=checkbox disabled>`, `NSSwitch.enabled`,
    /// `UISwitch.enabled`, `Switch.setEnabled`, GTK `set_sensitive`,
    /// Win32 `EnableWindow`; the wgpu / terminal / CPU backends refuse
    /// the node in their own focus + hit-test dispatch), the `DISABLED`
    /// state bit, and a gate that drops `on_change` while disabled on
    /// every backend.
    pub disabled: Option<Value<bool>>,
    pub style: Option<StyleProp>,
    pub a11y: AccessibilityProps,
    pub ref_fill: Option<Box<dyn FnOnce(ToggleHandle)>>,
}

/// The `slider` primitive. The handler wraps `on_change` to snap to
/// `step` before dispatch so every backend produces identical values.
pub struct SliderPrim {
    /// Robot/automation anchor (`test_id = …`). Always present so the
    /// builder setter compiles in every build; read only by the
    /// `robot`-feature registration in the mount handler.
    pub test_id: Option<crate::TestId>,
    pub value: Value<f32>,
    pub on_change: Rc<dyn Fn(f32)>,
    pub min: f32,
    pub max: f32,
    pub step: Option<f32>,
    /// Inert (not draggable, not keyboard-adjustable, `on_change` never
    /// fires) while `true` — same contract as [`TogglePrim::disabled`]
    /// (`<input type=range disabled>`, `NSSlider` / `UISlider.enabled`,
    /// `SeekBar.setEnabled`, GTK `set_sensitive`, Win32 `EnableWindow`).
    pub disabled: Option<Value<bool>>,
    pub style: Option<StyleProp>,
    pub a11y: AccessibilityProps,
    pub ref_fill: Option<Box<dyn FnOnce(SliderHandle)>>,
}

/// The `activity_indicator` primitive.
/// A `Dyn` size creates at the closure's initial value and resizes in
/// place (`update_activity_indicator_size`).
pub struct ActivityIndicatorPrim {
    /// Robot/automation anchor (`test_id = …`). Always present so the
    /// builder setter compiles in every build; read only by the
    /// `robot`-feature registration in the mount handler.
    pub test_id: Option<crate::TestId>,
    pub size: Value<ActivityIndicatorSize>,
    pub color: Option<Color>,
    pub style: Option<StyleProp>,
    pub a11y: AccessibilityProps,
    pub ref_fill: Option<Box<dyn FnOnce(ActivityIndicatorHandle)>>,
}

/// The `text_input` primitive — controlled `value` (written back per
/// change, first write at mount), in-place `secure`/`placeholder`
/// updates for `Dyn` sources only, and the focus notifier installed
/// after style.
pub struct TextInputPrim {
    /// Robot/automation anchor (`test_id = …`). Always present so the
    /// builder setter compiles in every build; read only by the
    /// `robot`-feature registration in the mount handler.
    pub test_id: Option<crate::TestId>,
    /// The controlled text. A value the app writes (the first one, or a
    /// later one) leaves the caret at the END of it on every backend, as
    /// the web's `value` setter does; the person's own edits keep theirs.
    pub value: Value<String>,
    pub on_change: Rc<dyn Fn(String)>,
    pub on_key_down: Option<KeyDownHandler>,
    pub on_blur: Option<BlurHandler>,
    pub on_focus: Option<FocusHandler>,
    /// Images and files pasted into the field — see
    /// [`PasteEvent`](runtime_shared::PasteEvent). `None` (the default)
    /// makes no backend call, and the field pastes text exactly as before.
    pub on_paste: Option<runtime_shared::PasteHandler>,
    pub placeholder: Value<Option<String>>,
    pub secure: Value<bool>,
    /// Soft-keyboard hint ([`KeyboardKind`]): which on-screen keyboard
    /// layout a mobile backend shows (email, phone pad, digits, …).
    /// Static or live like `secure` — a `Dyn` source re-applies in place
    /// through `update_text_input_keyboard`; a `Const(Default)` makes no
    /// backend call at all. Backends without a soft keyboard ignore it.
    pub keyboard: Value<KeyboardKind>,
    /// Whether the field holds something a screen share must not show
    /// ([`ContentSensitivity`]). Static or live like `keyboard`, through
    /// `update_text_input_content_sensitivity`; a `Const(Auto)` makes no
    /// backend call. Only Android acts on it.
    pub content_sensitivity: Value<ContentSensitivity>,
    /// What the soft keyboard's return key says ([`ReturnKey`]). Static or
    /// live like `keyboard`, through `update_text_input_return_key`; a
    /// `Const(Default)` makes no backend call.
    pub return_key: Value<ReturnKey>,
    /// The placeholder's ink. `None` (the default) leaves the toolkit's
    /// own placeholder color, which on a native toolkit follows the OS
    /// appearance rather than the app's theme — a component library sets
    /// it from its theme. Static or live: a `Dyn` source re-applies in
    /// place (a theme swap). A `Const(None)` makes no backend call.
    pub placeholder_color: Value<Option<Color>>,
    /// Focus this field once, right after it mounts (HTML `autofocus`).
    /// Mount-time only: flipping it later does nothing. Runs through the
    /// same `focus()` a `Ref` handle calls, which is attach-safe — a node
    /// not yet in a window/document focuses when it gets there. When
    /// several autofocus fields mount in one pass, the last one mounted
    /// wins (each `focus()` moves focus). The caret is at the end of the
    /// field's text, as after any value the app writes (see `value`).
    pub autofocus: bool,
    /// Make the field inert: `None` (the default) attaches nothing.
    /// `Some` binds the field's disabled state — static or live — the way
    /// [`PressablePrim::disabled`](crate::prims::PressablePrim) does:
    /// the backend's `set_disabled` (native: not editable and not
    /// keyboard-focusable — `<input disabled>`, `NSTextField.enabled`,
    /// `UITextField.enabled`, `View.setEnabled`, GTK `set_sensitive`,
    /// Win32 `EnableWindow`; the wgpu / terminal / CPU backends refuse
    /// the node in their own focus + hit-test dispatch), the `DISABLED` state
    /// bit (so a `state disabled { … }` overlay applies), and a gate that
    /// drops `on_change` while disabled on every backend, including one
    /// with no native inert state. `autofocus` is skipped when the field
    /// mounts disabled.
    pub disabled: Option<Value<bool>>,
    pub style: Option<StyleProp>,
    pub a11y: AccessibilityProps,
    pub ref_fill: Option<Box<dyn FnOnce(TextInputHandle)>>,
}

/// The `text_area` primitive. Placeholder/wrap/rows are create-time
/// config; `value` is the controlled signal.
pub struct TextAreaPrim {
    /// Robot/automation anchor (`test_id = …`). Always present so the
    /// builder setter compiles in every build; read only by the
    /// `robot`-feature registration in the mount handler.
    pub test_id: Option<crate::TestId>,
    /// The controlled text. A value the app writes (the first one, or a
    /// later one) leaves the caret at the END of it on every backend, as
    /// the web's `value` setter does; the person's own edits keep theirs.
    pub value: Value<String>,
    pub on_change: Rc<dyn Fn(String)>,
    pub on_key_down: Option<KeyDownHandler>,
    /// Caret and selection moves, as byte ranges into the value — see
    /// [`SelectionChangeHandler`](runtime_shared::SelectionChangeHandler).
    pub on_selection_change: Option<runtime_shared::SelectionChangeHandler>,
    /// Images and files pasted into the area — same contract as
    /// [`TextInputPrim::on_paste`].
    pub on_paste: Option<runtime_shared::PasteHandler>,
    pub placeholder: Option<String>,
    /// The placeholder's ink — same contract as
    /// [`TextInputPrim::placeholder_color`].
    pub placeholder_color: Value<Option<Color>>,
    pub wrap: bool,
    pub min_rows: Option<u32>,
    pub max_rows: Option<u32>,
    /// What the soft keyboard's return key says ([`ReturnKey`]), through
    /// `update_text_input_return_key` like [`TextInputPrim::return_key`].
    /// `Default` keeps the keyboard's newline key; any other value makes
    /// it an action key that reports `Enter` to `on_key_down`.
    pub return_key: Value<ReturnKey>,
    /// Focus once, right after mount — same contract as
    /// [`TextInputPrim::autofocus`].
    pub autofocus: bool,
    /// Inert (not editable, not keyboard-focusable) while `true` — same
    /// contract as [`TextInputPrim::disabled`].
    pub disabled: Option<Value<bool>>,
    pub style: Option<StyleProp>,
    pub a11y: AccessibilityProps,
    pub ref_fill: Option<Box<dyn FnOnce(TextAreaHandle)>>,
}
