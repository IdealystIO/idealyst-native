//! Text-family payloads: `text`, `button`.

use std::rc::Rc;

use runtime_shared::accessibility::AccessibilityProps;
use runtime_shared::primitives::icon::IconData;
use runtime_shared::styled_text::TextRun;
use runtime_shared::{Action, ButtonHandle, TextHandle};
use runtime_world::Value;

use crate::style_attach::StyleProp;

/// A pre-decomposed reactive text binding — the f-string fast path:
/// signal ids + template parts, so a JS-binding-capable backend fans out
/// per fire WITHOUT running a Rust effect per leaf.
///
/// Field contract follows `runtime_shared::JsBindingSpec`
/// (`template_parts` has exactly `signal_ids.len() + 1` entries; captured
/// non-signal values are pre-formatted into the adjacent parts), plus
/// one more column: `tracked_reads`. World signals have no write hook to
/// hang delivery on, so the text
/// handler leases ONE notifier effect per signal, shared by every binding
/// and freed with the last of them (the signal-class pattern — see
/// `style_attach::SignalNotifiers`), and that effect needs a TRACKED
/// per-signal read to subscribe with.
pub struct JsTextBinding {
    pub signal_ids: Vec<u64>,
    pub template_parts: Vec<String>,
    pub initial_values: Vec<String>,
    /// Whole-text recompute, TRACKED — the Bound-shape effect body on
    /// backends without JS bindings.
    pub compute_fallback: Rc<dyn Fn() -> String>,
    /// Per-signal UNTRACKED read+format (the backend registration
    /// contract — parallel to `signal_ids`).
    pub stringifiers: Vec<Rc<dyn Fn() -> String>>,
    /// Per-signal TRACKED read+format (parallel to `signal_ids`) — each
    /// notifier effect's body.
    pub tracked_reads: Vec<Rc<dyn Fn() -> String>>,
}

/// A text node's content source:
///
/// - `Value(Const)` — static content, one `create_text`, no effects;
/// - `Value(Dyn)` — reactive content: `create_text_with_id("")` when the
///   backend offers the batched-id fast path (updates via
///   `update_text_by_id`, released on teardown), else `create_text("")` +
///   per-fire `update_text`;
/// - `JsBinding` — the f-string fast path: handed to
///   `register_reactive_text_binding` on JS-binding backends (one
///   per-signal notifier effect, zero per-leaf effects), Bound-shape
///   fallback (via `compute_fallback`) elsewhere;
/// - `Runs` — inline-styled runs via `create_styled_text`. A `Const`
///   list is created once; a `Dyn` list is created at its initial value
///   and re-realized through `update_styled_text` on every change. Both
///   re-realize on a theme swap (theme cohort) so per-run token colors
///   follow the theme on backends whose token updates don't cascade.
pub enum TextSourceProp {
    Value(Value<String>),
    /// Boxed: the binding spec carries six Vec/Rc columns (~136 bytes),
    /// and an unboxed variant sets the size of EVERY text payload —
    /// each builder-chain move memcpys it (part of the create-rows
    /// bench residual; see `StyleProp::Sheet`'s note).
    JsBinding(Box<JsTextBinding>),
    Runs(Value<Vec<TextRun>>),
}

/// The `text` primitive.
///
/// Lines break where Unicode line breaking allows (spaces, after a hyphen,
/// between CJK ideographs) and nowhere else, on every backend: a word wider
/// than the box stays whole and overflows its end edge, as CSS's default
/// `overflow-wrap: normal` does on web. A text with `max_lines` truncates in
/// its box instead. Whether an overflow shows past the parent is the
/// parent's `overflow`, as for any overhang.
pub struct TextPrim {
    /// Robot/automation anchor (`test_id = …`). Always present so the
    /// builder setter compiles in every build; read only by the
    /// `robot`-feature registration in the mount handler.
    pub test_id: Option<crate::TestId>,
    pub content: TextSourceProp,
    pub style: Option<StyleProp>,
    pub a11y: AccessibilityProps,
    pub ref_fill: Option<Box<dyn FnOnce(TextHandle)>>,
    /// The reader can select and copy the text (`selectable = true`).
    /// Fixed at mount: a backend may realize a selectable text as a
    /// different native widget (Android: a `TextView` rather than its
    /// self-drawing label), chosen when the node is created.
    pub selectable: bool,
    /// The app's handler for this text's link runs
    /// ([`TextRun::link`](runtime_shared::TextRun::link)); `None` opens
    /// every link with the platform default. Only a `Runs` source has
    /// links, so the other sources ignore it.
    pub on_link: Option<runtime_shared::styled_text::LinkHandler>,
}

/// The `button` primitive. A `Dyn` label creates
/// the button at the closure's initial value and installs an
/// `update_button_label` binding effect; a `Const` label installs no
/// effect. `on_press` is a full [`Action`] so generator backends keep
/// the structured metadata.
pub struct ButtonPrim {
    /// Robot/automation anchor (`test_id = …`). Always present so the
    /// builder setter compiles in every build; read only by the
    /// `robot`-feature registration in the mount handler.
    pub test_id: Option<crate::TestId>,
    pub label: Value<String>,
    pub on_press: Action,
    pub leading_icon: Option<IconData>,
    pub trailing_icon: Option<IconData>,
    pub disabled: Option<Value<bool>>,
    pub style: Option<StyleProp>,
    pub a11y: AccessibilityProps,
    pub ref_fill: Option<Box<dyn FnOnce(ButtonHandle)>>,
}
