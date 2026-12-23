//! Component implementations. Each module exports a plain `fn`
//! plus the variant enums its stylesheet uses. Invocation macros
//! live in `crate::invocations` so all of them are `#[macro_export]`
//! at the crate root.
//!
//! # Reactive branches: `if` / `match` inside `ui!`
//!
//! A subtree that exists only in some states (a checkmark while checked,
//! a popup while open, one grid per zoom level) is written as `if` /
//! `match` INSIDE `ui!`. The macro lowers a condition that reads a signal
//! to the scene's reactive branch glue (`when` for `if`, `switch` for
//! `match`), keeps a provably static condition a plain Rust branch, and
//! gives a missing `else` an out-of-flow placeholder so a toggle never
//! shifts layout. Hand-calling `runtime_core::when` / `switch` bypasses all
//! of that, and the `prefer-ui-control-flow` lint flags it.
//!
//! Two shapes genuinely need the direct call. Each such site carries
//! `// idealyst-lint-disable-next-line prefer-ui-control-flow -- <reason>`
//! naming one of them:
//!
//! - **static-prop fast path** — the branch is picked by a value DERIVED
//!   from a `Reactive<T>` prop (`src.is_some()`, `indicator == Dot`,
//!   `mode`), and a `Reactive::Static` prop must build its branch directly
//!   with no reactive hole. `ui!` can't express that: any condition with a
//!   call in it lowers reactively, and the type-driven static/reactive
//!   dispatch only covers a bare `Reactive<bool>` / `Signal<bool>` path
//!   (`if props.open { … }`). Closing this gap in the macro — e.g. a
//!   `Reactive::map` that keeps a static prop static, so `if has_src { … }`
//!   dispatches by type — would retire these sites.
//! - **keyed rebuild of one shape** — the subtree has ONE shape, rebuilt
//!   whenever a derived key changes (Pagination on `(page, total)`,
//!   Button on its structural props, SubMenu rows on their labels). The
//!   macro has no keyed-rebuild form; the `ui!` spelling would be a
//!   single-arm `match key { k => … }`, which is the same call in disguise.
//!
//! A multi-way choice between DIFFERENT shapes is always a `ui!` `match`,
//! even when the key is a tuple (Calendar's per-zoom grid).

use std::rc::Rc;

use runtime_core::{text, when, Element, IdealystSchema, IntoElement, IntoStyleSource, Reactive, LiveValue};
use runtime_vocabulary::StyleProp;

/// Render an optional, possibly-reactive text prop
/// (`Reactive<Option<String>>`) as an optional styled text node:
///
/// - `Static(None)` → `None` (no node — no layout slot for an absent
///   label).
/// - `Static(Some(s))` → a static text node.
/// - `Dynamic(f)` → a GUARDED hole: the styled text node mounts only
///   while `f()` is `Some` (the reactive mirror of the `Static(None)`
///   arm) and re-paints on content changes while mounted. It must NOT
///   render `""` while `None`: a mounted empty text is not invisible —
///   it keeps its line box and a slot in the parent's gap, which held
///   every typed input (their parse-error channel is always `Dynamic`)
///   visibly taller than a plain `Field`.
///
/// Shared by the components with an optional text prop (Switch/Field
/// `label`, Alert `body`). Coercion is uniform: a call-site
/// `label = Some("x".to_string())` or `label = None` lands here via the
/// `ui!`/`jsx!` dispatch's per-field `.into()` (blanket
/// `From<Option<String>>`), and a `Signal<Option<String>>` /
/// `rx!(Some(...))` arrives `Dynamic`.
/// A form field's label line: the label alone, or — when `hint` is set —
/// the label followed by its muted `label_hint` ("Full name  Optional").
/// Shared by `Field` and `Textarea`. `None` when neither is set.
pub(crate) fn field_label_line(
    label: Reactive<Option<String>>,
    hint: Reactive<Option<String>>,
    styles: &crate::components::field::FieldSlotStyles,
) -> Option<Element> {
    use crate::components::field::FieldStyles;
    let label = optional_reactive_text(label, FieldStyles::label().overridden(styles.label.as_ref()));
    let Some(hint) =
        optional_reactive_text(hint, FieldStyles::label_hint().overridden(styles.label_hint.as_ref()))
    else {
        return label;
    };
    let row_style = FieldStyles::label_row().overridden(styles.label_row.as_ref());
    // `label` is an `Option<Element>` — an absent one splats to nothing.
    Some(runtime_core::ui! {
        view(style = row_style) {
            label
            hint
        }
    })
}

/// Re-anchor a commit handler to the calling component's own scope.
///
/// A picker (Select, Autocomplete, the date pickers) fires its commit from
/// a row or calendar inside its popup, and the commit closes that popup. A
/// `spawn_then` reached from the handler anchors, via
/// `ScopeAlive::current`, to the node that mounted the handler — the popup
/// the commit itself tears down — so its callback was silently dropped
/// (the request lands, the answer is discarded, a `busy` flag stays set).
/// Call this in the component body: handler-reached spawns then live as
/// long as the picker and die when it unmounts. `Button` does the same
/// for its `on_click`. Regression: `tests/picker_commit_spawn.rs`.
pub(crate) fn anchor_to_component<A: 'static>(f: Rc<dyn Fn(A)>) -> Rc<dyn Fn(A)> {
    let anchor = runtime_core::ScopeAlive::current();
    Rc::new(move |a| anchor.run_within(|| f(a)))
}

/// The placeholder ink every idea-ui editor sets: the theme's muted text,
/// live so a theme swap re-tints it. Set explicitly because a native
/// toolkit's own placeholder color follows the OS appearance, not the
/// app's theme (a dark-themed app on a light-mode phone drew it dark).
pub(crate) fn placeholder_ink() -> Reactive<Option<runtime_core::Color>> {
    Reactive::Dynamic(Rc::new(|| Some(idea_theme::tokens().color.text_muted().resolve())))
}

pub(crate) fn optional_reactive_text(
    content: Reactive<Option<String>>,
    style: impl IntoStyleSource,
) -> Option<Element> {
    match content.live() {
        LiveValue::Static(None) => None,
        LiveValue::Static(Some(s)) => Some(text(s).with_style(style).into_element()),
        LiveValue::Dynamic(f) => {
            // The branch builder re-fires on every remount, so the one-shot
            // style is normalized to a `StyleProp` up front and re-applied
            // per mount via `reapply_style_prop` — the value shapes clone
            // (a static/preminted attach stays static, no engine dragged
            // in); the closure shapes re-wrap around the shared source.
            let src = Rc::new(style.into_style_prop());
            let cond = {
                let f = f.clone();
                move || f().is_some()
            };
            // idealyst-lint-disable-next-line prefer-ui-control-flow -- static-prop fast path (see `components/mod.rs`)
            Some(when(
                cond,
                move || {
                    let content = f.clone();
                    text(move || content().unwrap_or_default())
                        .with_style(reapply_style_prop(&src))
                        .into_element()
                },
                runtime_core::empty_absolute_view,
            ))
        }
    }
}

/// Re-issue a shared [`StyleProp`] for another mount of the same node
/// shape (the guarded arm of [`optional_reactive_text`], whose branch
/// builder runs once per remount but received its style exactly once).
/// Value shapes clone; closure shapes get a fresh closure delegating to
/// the shared original, preserving each shape's attach path (a
/// `Preminted` stamp must NOT degrade to a `Dynamic` re-resolve).
fn reapply_style_prop(src: &Rc<StyleProp>) -> StyleProp {
    match &**src {
        StyleProp::Static(rules) => StyleProp::Static(rules.clone()),
        StyleProp::Sheet(app) => StyleProp::Sheet(app.clone()),
        StyleProp::Dynamic(_) => {
            let src = src.clone();
            StyleProp::Dynamic(Box::new(move || match &*src {
                StyleProp::Dynamic(g) => g(),
                _ => unreachable!("shape checked by reapply_style_prop"),
            }))
        }
        StyleProp::SheetDynamic(_) => {
            let src = src.clone();
            StyleProp::SheetDynamic(Box::new(move || match &*src {
                StyleProp::SheetDynamic(g) => g(),
                _ => unreachable!("shape checked by reapply_style_prop"),
            }))
        }
        StyleProp::Preminted { class, overrides, inline } => StyleProp::Preminted {
            class: class.clone(),
            overrides: overrides.clone(),
            inline: inline.clone(),
        },
        StyleProp::PremintedDynamic { overrides, .. } => {
            let overrides = overrides.clone();
            let src = src.clone();
            StyleProp::PremintedDynamic {
                class_of: Box::new(move || match &*src {
                    StyleProp::PremintedDynamic { class_of, .. } => class_of(),
                    _ => unreachable!("shape checked by reapply_style_prop"),
                }),
                overrides,
            }
        }
        // No optional-text caller hands a `signal_class` (or any future
        // shape) here; fail loudly rather than silently dropping styling.
        _ => panic!("optional_reactive_text: unsupported style prop shape"),
    }
}

/// Size scale shared by the selection controls (Switch, Checkbox,
/// Radio) and the linear Progress bar. These have intrinsic
/// dimensions rather than the Button family's padding/font scale, so
/// they use this closed enum instead of the `ButtonSize` trait. The
/// string keys match the `size` arms generated by the matching
/// idea-theme sheet builders.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Default, IdealystSchema, runtime_core::Remote)]
pub enum ControlSize {
    /// Small.
    Sm,
    /// Medium (default).
    #[default]
    Md,
    /// Large.
    Lg,
}

impl ControlSize {
    /// The `size` variant-axis key for this scale.
    pub fn as_variant_str(self) -> &'static str {
        match self {
            ControlSize::Sm => "sm",
            ControlSize::Md => "md",
            ControlSize::Lg => "lg",
        }
    }
}

// `VariantEnum` gives `idealyst docs` previews a size picker (the
// `runtime_core::previews` fallback for axis enums); the inherent
// `as_variant_str` above is what components call.
impl runtime_core::VariantEnum for ControlSize {
    fn as_variant_str(self) -> &'static str {
        match self {
            ControlSize::Sm => "sm",
            ControlSize::Md => "md",
            ControlSize::Lg => "lg",
        }
    }
    fn all_variants() -> &'static [Self] {
        &[ControlSize::Sm, ControlSize::Md, ControlSize::Lg]
    }
}

/// Opacity of a control the author marked `disabled` (the `dimmed` axis
/// on the Button, Switch, Checkbox and Radio slots) — one value so every
/// disabled control reads equally "off".
pub const DISABLED_CONTROL_OPACITY: f32 = 0.45;

/// Forward a component's `test_id: Option<&'static str>` prop onto a
/// primitive builder: `with_test_id!(builder, props.test_id)` is
/// `builder.test_id(id)` when `Some`, the builder unchanged when `None`.
///
/// Unconditional on purpose — no `#[cfg(feature = "robot")]`. Every
/// primitive builder carries the `.test_id` slot in every build and the
/// vocabulary registers it only when ITS `robot` feature is on (inert
/// otherwise). `idealyst dev` / `idealyst test` turn on the framework's
/// robot features, never this crate's, so a gate here dropped every
/// idea-ui test id in exactly the builds that look them up
/// (`tests/test_id_forwarding.rs`).
macro_rules! with_test_id {
    ($builder:expr, $test_id:expr) => {
        match $test_id {
            Some(id) => $builder.test_id(id),
            None => $builder,
        }
    };
}

#[cfg(test)]
mod control_size_tests {
    use super::ControlSize;

    #[test]
    fn variant_keys_match_sheet_builder_size_arms() {
        // These strings MUST equal the `size` arm keys the controls'
        // `component_styles!` declare (a `ControlSize` converts into each
        // control's own size axis through `define(as_variant_str())`), or
        // the control would select a nonexistent arm and fall back to the
        // default size.
        assert_eq!(ControlSize::Sm.as_variant_str(), "sm");
        assert_eq!(ControlSize::Md.as_variant_str(), "md");
        assert_eq!(ControlSize::Lg.as_variant_str(), "lg");
        assert_eq!(ControlSize::default(), ControlSize::Md);
    }
}

// The catalog scope every component in this module tree belongs to (by
// ambient module proximity — `idea_ui::components` is an ancestor of
// `idea_ui::components::*`). No-op without the `catalog` feature.
runtime_core::doc_scope!(
    Components = "Components",
    slug = "components",
    docs = "idea-ui's component library — buttons, inputs, layout, overlays, feedback, and data-display widgets, all cross-platform."
);

pub(crate) mod tone_slots;
pub mod alert;
pub mod autocomplete;
pub mod avatar;
pub mod breadcrumbs;
pub mod checkbox;
pub mod grid;
pub mod hover_card;
pub mod image;
pub mod link;
pub mod list;
pub mod menu;
/// Shared scrolling panel for the anchored-menu family (Select/Menu/SubMenu/
/// Autocomplete). Internal — not a component; see `menu_panel::scrolling_menu_panel`.
pub(crate) mod menu_keys;
pub(crate) mod menu_panel;
/// Press-drag-release picking for menu rows. Internal — see the module docs.
pub(crate) mod press_drag;
/// A picker's bottom sheet below `Sm`. Internal — see the module docs.
pub(crate) mod picker_sheet;
/// The shared open animation of anchored surfaces. Internal — see the module docs.
pub(crate) mod pop_in;
pub mod pagination;
pub mod progress;
pub mod radio;
pub mod textarea;
pub mod toast;
pub mod tooltip;
pub mod button;
pub mod calendar;
pub mod date_input;
pub mod date_picker;
pub mod time_input;
/// Shared parse/commit/normalize wiring for the typed value inputs
/// (TimeInput/DateInput/DateTimeInput). Internal — not a component.
pub(crate) mod typed_field;
pub mod card;
pub mod center;
pub mod chip;
pub mod collapsible;
pub mod divider;
// Hosts the Field component AND the shared input/help stylesheets
// Textarea renders with.
pub mod field;
pub mod icon;
pub mod icon_button;
pub mod modal;
pub mod popover;
pub mod segmented_control;
// Hosts the Select component AND the `SelectOption` / `SelectSize`
// data/style types Autocomplete reuses.
pub mod select;
pub mod skeleton;
pub mod slider;
pub mod spacer;
pub mod spinner;
pub mod stack;
pub mod surface;
pub mod switch;
#[cfg(feature = "table")]
pub mod table;
pub mod tabs;
pub mod tag;
pub mod typography;

// `Icon` is re-exported here (rather than only at the crate root in
// lib.rs) so it's reachable as `crate::components::Icon`. The crate-root
// `idea_ui::Icon` alias lives in lib.rs alongside the other components.
pub use icon::{Icon, IconProps};
