//! `Field` — labeled text input with optional helper/error text.
//!
//! ```ignore
//! ui! {
//!     Field(
//!         label = "Email",
//!         value = email,
//!         on_change = handle(move |v: String| email.set(v)),
//!         placeholder = "you@example.com",
//!         help = "We'll never share your email.",
//!         keyboard = KeyboardKind::Email,
//!     )
//! }
//! ```
//!
//! `tone` (optional) drives the input border + help-text color. When
//! `error` is `Some(...)`, `tone::Danger` is applied automatically if
//! no explicit tone is given. `size` ([`FieldSize`]) and `variant`
//! ([`FieldAppearance`]) are open axes of [`FieldStyles`]: the built-in
//! values are associated consts, and an app adds its own with
//! `FieldAppearance::define("pill")` plus a restyle arm.
//!
//! `FieldAppearance::Inline` is text that can be typed into, for renaming
//! a title in place: no padding, border or focus ring, Typography's line
//! for the size's font (`Md` is `body`'s), and the control fill behind the
//! text while focused, so swapping the text for the field moves nothing.
//! A title in another type matches through `styles`:
//!
//! ```ignore
//! ui! {
//!     Field(
//!         value = name,
//!         on_change = handle(move |v: String| name.set(v)),
//!         variant = FieldAppearance::Inline,
//!         styles = FieldSlotStyles::default().input(StyleRules {
//!             font_weight: Some(FontWeight::SemiBold),
//!             ..Default::default()
//!         }),
//!         on_key_down = Some(Rc::new(save_on_enter_cancel_on_escape)),
//!         on_focus_change = Some(Rc::new(save_on_blur)),
//!     )
//! }
//! ```
//!
//! ## Styling
//! Every styled section is a slot of [`FieldStyles`] — `group` (the
//! column), `label` / `label_row` / `label_hint` (the label line, shared
//! by every form control that draws one), `input` (the box: size ×
//! appearance × tone arms, the focus `ring`, the adorned shell), `help`
//! (the help / error line) and `adornment` (a tappable adornment). Restyle
//! any slot app-wide at boot with `FieldStyles::restyle`, or one field
//! through its `styles` prop. `Textarea` draws the same slots.
//!
//! ## Clearing
//! `clearable` shows a clear ✕ while the field holds text. Pressing it calls
//! `on_change` with an empty string, keeps the input focused, and is off while
//! the field is disabled. It sits before any `trailing` adornment and is named
//! by `idea_ui::UiLabels::clear`. A search or filter field wants it; a field
//! for a title or a name usually does not.
//!
//! ## Adornment buttons on a phone
//! An [`Adornment::Button`]'s box is its icon, so it sits where an
//! [`Adornment::Icon`] sits. Its tap area reaches past that box to at least
//! [`MIN_TOUCH_TARGET_PX`](crate::touch::MIN_TOUCH_TARGET_PX) square, as hit
//! slop (web, iOS and Android; see `docs/styling.md`) released from
//! `touch::touch_target_release()` up. The input's own box beats the slop, so
//! the tap area never covers the text, and on that side it stops at the gap
//! while it reaches further out past the field's edge. Two buttons in a row
//! are spaced apart on phones so their tap areas don't overlap. Opt one
//! field out with `styles = FieldSlotStyles::default().adornment(touch::no_tap_area())`;
//! app-wide, restyle the `adornment` slot's `size` arms
//! (`s.adornment().arm(FieldSize::Md, |_| no_tap_area())`, one per size),
//! which outrank its base.
//!
//! On phones the input box is at least
//! [`MIN_TOUCH_TARGET_PX`](crate::touch::MIN_TOUCH_TARGET_PX) tall (the
//! kit's tap-target floor, [`crate::touch`]) and keeps its natural height
//! from `touch::touch_target_release()` up, `Md` by default. An adorned
//! field floors the input inside its row, so on a phone it is that input
//! plus the row's border, two border widths taller than a plain field.
//! `FieldAppearance::Inline` is not floored, since it stands in a line of
//! text. Opt one field out with
//! `styles = FieldSlotStyles::default().input(touch::no_touch_target_height())`.
//!
//! The input style is always reactive (it carries the focus ring and
//! reads `tone`/`error` live — see the `INVARIANT (D9)` note in
//! [`Field`]), so a live `error` turns the border Danger in place. The
//! help/error line follows the same tone, statically when `tone` and
//! `error` are both fixed at build.
//!
//! `disabled` (reactive) makes the field read-only and inert: the
//! `text_input` primitive's `disabled` makes the native input non-editable
//! and drops it from keyboard focus, `on_change` never fires, and the input
//! sheet's `state disabled` overlay dims it. An adorned field dims its row
//! shell instead (the `dimmed` axis) and disables its `Adornment::Button`s.
//!
//! `keyboard` (reactive) picks the on-screen keyboard on phones and tablets
//! (`KeyboardKind::Email` / `Phone` / `Number` / `Decimal` / `SignedDecimal` /
//! `Url`) through the `text_input` primitive's `keyboard`; desktop platforms
//! ignore it. A field that can go negative wants `SignedDecimal`: `Decimal` has
//! no minus key on iOS. `return_key` (reactive) labels the soft keyboard's
//! return key (`ReturnKey::Next` / `Go` / `Done` / `Send` / `Search`); its
//! press still reaches `on_key_down` as Enter.
//! `Textarea` has no `keyboard`: multi-line text is prose, and the
//! email / phone / digit layouts are single-line ones.

use std::rc::Rc;

use runtime_core::primitives::key::{KeyEvent, KeyOutcome};
use runtime_core::{
    component, component_styles, derived, pressable, recipe, ui, AlignItems, AlignSelf, Color, Cursor, Element, FlexDirection, Handler,
    FontWeight, IconData, IdealystSchema, IntoElement, JustifyContent, Length, Reactive, LiveValue, Signal, SlotRestyle, StyleRules, TextAlign, Tokenized, VariantEnum,
};

use crate::components::date_input::CLEAR_GLYPH;
use crate::components::icon::Icon;

/// Opacity of a disabled Field / Textarea (the input sheet's `state
/// disabled` overlay and the adorned shell's `dimmed` axis).
const FIELD_DISABLED_OPACITY: f32 = 0.55;

/// Horizontal inset on the BARE (adorned) input. Just enough that the glyph's
/// left/right bearing doesn't clip against the input edge (macOS draws the cell
/// text flush). The row gap is reduced by this so the icon↔text spacing stays
/// visually equal to the edge↔icon padding.
const FIELD_BARE_H_PAD: f32 = 2.0;

/// The gap between an adorned field's edge parts, per size: the shell's
/// edge padding (8 / 12 / 16) less the inner input's inset, so an adornment
/// sits as far from the text as from the box's edge.
const ADORNED_GAP_SM: f32 = 8.0 - FIELD_BARE_H_PAD;
const ADORNED_GAP_MD: f32 = 12.0 - FIELD_BARE_H_PAD;
const ADORNED_GAP_LG: f32 = 16.0 - FIELD_BARE_H_PAD;

/// The built-in sizes with their [`ADORNED_GAP_SM`]-style gap.
const ADORNED_GAPS: [(FieldSize, f32); 3] =
    [(FieldSize::Sm, ADORNED_GAP_SM), (FieldSize::Md, ADORNED_GAP_MD), (FieldSize::Lg, ADORNED_GAP_LG)];

/// The `adornment` slot's axis naming a button that directly follows
/// another one, and its one value.
const AFTER_AXIS: &str = "after";
const AFTER_BUTTON: &str = "button";

/// The `adornment` slot's axis naming a button that another one directly
/// follows: the `clearable` ✕ before a trailing button. Its margin is on that
/// button, so it leaves with the ✕.
const BEFORE_AXIS: &str = "before";
const BEFORE_BUTTON: &str = "button";
const BEFORE_NONE: &str = "none";

/// The appearance of an adorned field's inner input: flat (`bare`) inside
/// the row that draws the box, except an inline field's, which stays
/// inline so it is as unpadded as its row.
pub(crate) fn inner_input_appearance(outer: FieldAppearance) -> FieldAppearance {
    match outer == FieldAppearance::Inline {
        true => FieldAppearance::Inline,
        false => FieldAppearance::Bare,
    }
}

/// An inline field's line height at each size: Typography's `body_sm`,
/// `body` and `body_lg` lines, the kinds whose font sizes the field sizes
/// use.
const INLINE_LINE_SM_PX: f32 = 21.0;
const INLINE_LINE_MD_PX: f32 = 22.0;
const INLINE_LINE_LG_PX: f32 = 25.0;

use idea_theme::extensible::{semantic_tones, tone as tones, tone_arms, Tone, ToneRef};
use idea_theme::theme::IdeaThemeRef;
/// The soft-keyboard hint [`FieldProps::keyboard`] takes (re-exported so a
/// form can spell `field::KeyboardKind::Email`).
pub use runtime_core::KeyboardKind;
/// What [`FieldProps::content_sensitivity`] takes.
pub use runtime_core::ContentSensitivity;
/// What [`FieldProps::return_key`] takes.
pub use runtime_core::ReturnKey;
use idea_theme::tokens;

/// A leading/trailing adornment inside a [`Field`]'s box — an icon or a custom
/// element rendered beside the input (e.g. a search glyph, a unit suffix, a
/// clear button). The shapes:
///
/// - [`Adornment::None`] — nothing (the default).
/// - [`Adornment::Icon`] — a vector icon, rendered in the field's muted text
///   color at a size derived from the field `size` (it "inherits" the field's
///   styling so you just pass the icon).
/// - [`Adornment::Element`] — any element, rendered as-is, for full control
///   (a button, badge, spinner, …).
/// - [`Adornment::Button`] — a tappable icon-sized glyph (clear ✕,
///   visibility toggle, …), named for screen readers and the robot by its
///   `label` ([`Adornment::labeled_button`]). Its box is the icon; on phones
///   its tap area reaches at least
///   [`MIN_TOUCH_TARGET_PX`](crate::touch::MIN_TOUCH_TARGET_PX) square
///   without moving anything.
/// - [`Adornment::Group`] — several of the above side by side in one slot.
///
/// To clear the field, use `Field(clearable = true)` rather than a button of
/// your own.
///
/// To show an adornment only while a condition holds (a scan button while the
/// field is empty), pass `Field(trailing_when = …)` / `leading_when`.
///
/// Adornments compose into a flex row alongside the input, so any width works.
#[derive(Clone, runtime_core::Remote)]
pub enum Adornment {
    /// No adornment.
    None,
    /// An arbitrary element, built on demand. `Element` isn't `Clone`, so the
    /// variant holds a builder closure (the same shape as the modal's content)
    /// — use [`Adornment::element`] to construct it from a `move || ui! { … }`.
    Element(Rc<dyn Fn() -> Element>),
    /// A vector icon, auto-sized + muted to match the field.
    Icon(IconData),
    /// A TAPPABLE icon — same auto-sized, muted glyph as [`Adornment::Icon`]
    /// but wrapped in a `pressable` with a press handler and a subtle
    /// hover/press dim. Use this for a clear button, a password-visibility
    /// toggle, etc.: unlike dropping an `IconButton` into [`Adornment::Element`]
    /// (which stacks the button's own square padding on top of the field's),
    /// this stays icon-sized so it never inflates the field box.
    Button {
        /// The glyph.
        icon: IconData,
        /// The accessible name — what a screen reader announces and what a
        /// robot finds the button by. A glyph has no text to derive one
        /// from, so name every button ("Clear date", "Show password").
        label: Option<String>,
        /// Fired on press.
        on_press: Rc<dyn Fn()>,
    },
    /// Several adornments side by side in ONE slot (e.g. `DateInput`'s
    /// clear ✕ next to its calendar button). Members render as siblings
    /// directly in the field's shell row — the shell's size-derived gap
    /// spaces them like any other row children, so a group needs (and
    /// gets) no wrapper view of its own. A button right after another also
    /// takes a margin on phones, so their tap areas don't overlap. Nested
    /// groups flatten; an
    /// all-`None`/empty group counts as no adornment.
    Group(Vec<Adornment>),
}

impl Adornment {
    /// Build an [`Adornment::Element`] from a closure: `Adornment::element(move
    /// || ui! { Button(…) })`.
    pub fn element(builder: impl Fn() -> Element + 'static) -> Self {
        Adornment::Element(Rc::new(builder))
    }

    /// Build an unnamed icon-sized [`Adornment::Button`]. Prefer
    /// [`Adornment::labeled_button`]: a glyph-only button with no name is
    /// silent to a screen reader.
    pub fn button(icon: IconData, on_press: impl Fn() + 'static) -> Self {
        Adornment::Button { icon, label: None, on_press: Rc::new(on_press) }
    }

    /// Build an icon-sized [`Adornment::Button`] with an accessible name:
    /// `Adornment::labeled_button(EYE, "Show password", move ||
    /// visible.set(!visible.get()))`.
    pub fn labeled_button(icon: IconData, label: impl Into<String>, on_press: impl Fn() + 'static) -> Self {
        Adornment::Button { icon, label: Some(label.into()), on_press: Rc::new(on_press) }
    }
}

impl Adornment {
    /// Whether this renders nothing: `None`, or a group of only those.
    fn is_empty(&self) -> bool {
        match self {
            Adornment::None => true,
            Adornment::Group(items) => items.iter().all(Adornment::is_empty),
            _ => false,
        }
    }
}

impl Default for Adornment {
    fn default() -> Self {
        Adornment::None
    }
}

/// Icon point size for an adornment at a given field size (an app-defined
/// size takes `md`'s).
fn adornment_icon_px(size: FieldSize) -> f32 {
    adornment_icon_px_for(size.as_variant_str())
}

/// [`adornment_icon_px`] keyed by the `sm`/`md`/`lg` variant string, so
/// controls with their own size enum (Autocomplete's `SelectSize`) size
/// their trailing glyphs identically to a Field's.
pub(crate) fn adornment_icon_px_for(size_variant: &str) -> f32 {
    match size_variant {
        "sm" => 14.0,
        "lg" => 18.0,
        _ => 16.0,
    }
}

/// The muted glyph color shared by `Icon`/`Button` adornments.
pub(crate) fn adornment_icon_color() -> Color {
    tokens().color.text_muted().resolve()
}

/// Resolve an adornment to its renderable elements (empty for `None` /
/// an empty group; one element per leaf, groups flattened in order).
/// `Icon`/`Button` are sized from the field `size` and painted in the
/// theme's muted text color. A `Button` follows the field's `disabled`
/// (press blocked, out of the Tab order) — a read-only field must not be
/// clearable through its ✕. An `Element` adornment is the author's own
/// tree and is left as built.
pub(crate) fn render_adornment(
    adornment: &Adornment,
    size: FieldSize,
    disabled: &Reactive<bool>,
    styles: &FieldSlotStyles,
) -> Vec<Element> {
    render_leaves(adornment, size, disabled, styles, &mut false)
}

/// [`render_adornment`]'s walk. `after_button` says the leaf before this one
/// in the row is a button, whose tap area a following button must clear.
fn render_leaves(
    adornment: &Adornment,
    size: FieldSize,
    disabled: &Reactive<bool>,
    styles: &FieldSlotStyles,
    after_button: &mut bool,
) -> Vec<Element> {
    match adornment {
        Adornment::None => Vec::new(),
        Adornment::Element(build) => {
            *after_button = false;
            vec![build()]
        }
        Adornment::Icon(data) => {
            *after_button = false;
            let px = adornment_icon_px(size);
            let muted = adornment_icon_color();
            vec![ui! { Icon(data = data.clone(), size = px, color = Some(muted)) }]
        }
        Adornment::Button { icon: data, label, on_press } => {
            let mut style = FieldStyles::adornment().set(size);
            if std::mem::replace(after_button, true) {
                style = style.raw(AFTER_AXIS, AFTER_BUTTON);
            }
            let style = style.overridden(styles.adornment.as_ref());
            let on_press = on_press.clone();
            let button = button_adornment(data, size, label.clone(), disabled, style, move || on_press());
            vec![button.into_element()]
        }
        Adornment::Group(items) => {
            items.iter().flat_map(|a| render_leaves(a, size, disabled, styles, after_button)).collect()
        }
    }
}

/// The pressable an [`Adornment::Button`] draws: its box is the glyph, with no
/// button chrome or padding, so it never inflates the field box (the whole
/// point of `Button` over an `IconButton` in an [`Adornment::Element`]).
fn button_adornment(
    data: &IconData,
    size: FieldSize,
    label: Option<String>,
    disabled: &Reactive<bool>,
    style: impl runtime_core::IntoStyleProp,
    on_press: impl Fn() + 'static,
) -> runtime_core::GluePressable {
    let px = adornment_icon_px(size);
    let muted = adornment_icon_color();
    let glyph = ui! { Icon(data = data.clone(), size = px, color = Some(muted)) };
    // idealyst-lint-disable-next-line prefer-ui-macro -- the optional disabled and name bindings attach only when present
    let button = pressable(vec![glyph], on_press).with_style(style);
    // Bound only when the field can be disabled — an always-enabled
    // field's button carries no disabled source (Button parity).
    let button = match disabled.live() {
        LiveValue::Static(false) => button,
        LiveValue::Static(true) => button.disabled(true),
        live => button.disabled(move || live.get()),
    };
    match label {
        Some(name) => button.a11y_label(name),
        None => button,
    }
}

/// Whether the first thing `adornment` draws is a button.
fn leads_with_button(adornment: &Adornment) -> bool {
    match adornment {
        Adornment::Button { .. } => true,
        Adornment::Group(items) => items.iter().find(|a| !a.is_empty()).is_some_and(leads_with_button),
        Adornment::None | Adornment::Element(_) | Adornment::Icon(_) => false,
    }
}

/// The `clearable` ✕: one reactive region, mounted while the field holds text,
/// whose press reports an empty value through `on_change`. It keeps the input
/// focused, so the keyboard stays up and the next character types into the
/// emptied field.
fn clear_region(props: &FieldProps, size: FieldSize) -> Option<Element> {
    if matches!(props.clearable.live(), LiveValue::Static(false)) {
        return None;
    }
    let clearable = props.clearable.clone();
    let value = props.value;
    let on_change = props.on_change.clone();
    let disabled = props.disabled.clone();
    let styles = props.styles.clone();
    // A trailing button sits right after the ✕ while it is shown.
    let before_button = leads_with_button(&props.trailing);
    let trailing_when = props.trailing_when.clone();
    let clear = move || {
        let mut style = FieldStyles::adornment().set(size);
        if before_button {
            style = match trailing_when.clone() {
                None => style.raw(BEFORE_AXIS, BEFORE_BUTTON),
                Some(shown) => style.raw_with(BEFORE_AXIS, move || if shown() { BEFORE_BUTTON } else { BEFORE_NONE }),
            };
        }
        let on_change = on_change.clone();
        button_adornment(
            &CLEAR_GLYPH,
            size,
            Some(crate::labels::ui_labels().clear.clone()),
            &disabled,
            style.overridden(styles.adornment.as_ref()),
            move || (on_change)(String::new()),
        )
        .preserves_focus(true)
        .into_element()
    };
    Some(ui! {
        if clearable.get() && !value.get().is_empty() {
            clear()
        }
    })
}

/// [`render_adornment`], gated on `when` (`Field(leading_when / trailing_when)`).
/// A gated adornment that renders anything is one reactive region, so the
/// field takes its adorned layout whether or not it is showing — the
/// shell never swaps for the bare input as the condition flips.
fn shown_adornment(
    adornment: &Adornment,
    when: Option<Rc<dyn Fn() -> bool>>,
    size: FieldSize,
    disabled: &Reactive<bool>,
    styles: &FieldSlotStyles,
) -> Vec<Element> {
    let Some(show) = when else {
        return render_adornment(adornment, size, disabled, styles);
    };
    if adornment.is_empty() {
        return Vec::new();
    }
    let (adornment, disabled, styles) = (adornment.clone(), disabled.clone(), styles.clone());
    let shown = move || runtime_core::fragment(render_adornment(&adornment, size, &disabled, &styles));
    vec![ui! {
        if show() {
            shown()
        }
    }]
}

component_styles! {
    /// The styled sections of [`Field`] (and of `Textarea`, which draws the
    /// same slots, and of every form control's label line).
    pub Field<IdeaThemeRef> {
        /// Input density — padding and font size.
        axis size { sm, #[default] md, lg }
        /// The input shell: `outline` (bordered), `contained` (filled,
        /// borderless), `bare` (no chrome) or `inline` (no box at all).
        /// The first three keep a focus ring; `inline` shows focus as a
        /// fill behind the text instead.
        axis appearance { #[default] outline, contained, bare, inline }

        /// The field's column: label line, input box, help line.
        slot group {
            base(t) {
                flex_direction: FlexDirection::Column,
                gap: t.spacing.xs(),
                // A form field fills its container width by default (web
                // `<input>` is block-level; native matches — §7 parity).
                // Without it a centering parent (the docs `DemoSurface`,
                // `align_items: center`) collapsed the field to its content
                // width. Width stays auto so an explicit `width` prop still
                // constrains it.
                align_self: runtime_core::AlignSelf::Stretch,
            }
        }

        /// A form control's label text.
        slot label {
            base(t) {
                color: t.color.text(),
                font_size: t.typography.body_sm_size(),
                font_weight: FontWeight::Medium,
            }
        }

        /// The label with its `label_hint` beside it ("Full name  Optional").
        slot label_row {
            base(t) {
                flex_direction: FlexDirection::Row,
                align_items: runtime_core::AlignItems::Baseline,
                gap: t.spacing.xs(),
            }
        }

        /// The muted note beside a label — the help-text treatment, so it
        /// reads as a note on the label rather than part of it.
        slot label_hint {
            base(t) {
                color: t.color.text_muted(),
                font_size: t.typography.body_sm_size(),
            }
        }

        /// The input box. `tone` arms (one per registered tone, added by the
        /// `extend` hook) paint the border in the tone's stroke color;
        /// `default` is the neutral border. On phones the box is at least
        /// `MIN_TOUCH_TARGET_PX` tall (`input_touch_target`).
        slot input {
            extend(input_arms)
            base(t) {
                // The theme's control fill, not the surface it stands
                // on: a field reads as a control on any surface.
                background: t.color.control(),
                color: t.color.text(),
                border_radius: t.radius.md(),
                border_width: 1.0,
                border_color: t.color.border(),
            }
            /// How the typed text sits in the input (`Field(text_align = …)`). The
            /// default states nothing, so the platform's own natural alignment holds.
            variant align {
                #[default]
                natural(_t) {}
                left(_t) { text_align: TextAlign::Left }
                center(_t) { text_align: TextAlign::Center }
                right(_t) { text_align: TextAlign::Right }
            }
            variant size {
                sm(t) {
                    padding_vertical: t.spacing.xs(),
                    padding_horizontal: t.spacing.sm(),
                    font_size: t.typography.body_sm_size(),
                }
                md(t) {
                    padding_vertical: t.spacing.sm(),
                    padding_horizontal: t.spacing.md(),
                    font_size: t.typography.body_size(),
                }
                lg(t) {
                    padding_vertical: t.spacing.md(),
                    padding_horizontal: t.spacing.lg(),
                    font_size: t.typography.body_lg_size(),
                }
            }
            // Border WIDTH stays 1 (set on the base) in every appearance so
            // the focus ring renders; `contained` / `bare` clear its color.
            variant appearance {
                outline(_t) {}
                contained(t) {
                    background: t.color.surface_alt(),
                    border_color: Color("transparent".into()),
                }
                bare(_t) {
                    background: Color("transparent".into()),
                    border_color: Color("transparent".into()),
                }
                // Text that can be typed into, standing where the text was:
                // no border, so no ring (focus shows as the `ring` fill
                // below), and the padding and line height come from the
                // (appearance: inline, size) compounds.
                inline(t) {
                    background: Color("transparent".into()),
                    border_width: 0.0,
                    border_radius: t.radius.sm(),
                    // Not floored on phones: an inline field takes the
                    // place of a line of text and must stay that line's
                    // height (WCAG 2.5.8 exempts targets set inline in
                    // text). An arm, so it outranks the floor at every width.
                    min_height: Length::Auto,
                }
            }
            variant tone {
                #[default]
                default(_t) {}
            }
            // Where the input sits: `standalone` (the plain Field/Textarea),
            // or `shell` — nested inside an ADORNED field's row, which owns
            // the chrome, so the input goes flat and fills the row. An arm,
            // not a call-site layer: every rule is constant. It can't ride
            // `bare` either — that is an author-facing value, and these
            // rules would leak onto a standalone bare field.
            variant placement {
                #[default]
                standalone(_t) {}
                shell(_t) {
                    // NB: no `flex_basis: 0` / `min_width: 0` on the shell's
                    // content: the shell fills via `width: 100%`, which
                    // resolves through its CONTENT size on macOS — collapse
                    // the input's contribution to zero and the shell hugs a
                    // lone icon. `flex_grow: 1` then fills the row.
                    flex_grow: 1.0,
                    // KEEP the size-derived VERTICAL padding: it sets the
                    // field's height, so adornments center within it. The
                    // horizontal padding moves to the shell; a 2px inset
                    // stays so the glyph's bearing doesn't clip the edge.
                    // `placement` < `size` alphabetically, so the size arm's
                    // horizontal padding merges over this one: the
                    // (placement: shell, size) compounds below restate it
                    // for every built-in size. This copy covers an
                    // app-defined size whose arm sets no horizontal padding
                    // (one that does adds its own shell compound).
                    padding_horizontal: FIELD_BARE_H_PAD,
                    flex_shrink: 1.0,
                    min_width: Length::Px(0.0),
                    border_width: 0.0,
                    background: Color("transparent".into()),
                }
            }
            // `adorned=on` turns the node into the row shell: horizontal
            // flex, centered, full width, vertical padding zeroed (it lives
            // on the inner input, which drives the box height).
            variant adorned {
                #[default]
                off(_t) {}
                on(_t) {
                    flex_direction: FlexDirection::Row,
                    align_items: AlignItems::Center,
                    width: Length::Percent(100.0),
                    padding_vertical: Length::Px(0.0),
                    // The phone floor is on the input inside, the node a
                    // tap has to land on; the shell is that input plus its
                    // own border. An arm, so it outranks the floor at
                    // every width.
                    min_height: Length::Auto,
                }
            }
            // The adorned shell's focus ring: a plain view never receives
            // the inner input's FOCUSED state, so the component forwards the
            // input's `on_focus` into this axis. The plain input uses it too
            // — on macOS the state overlay does not repaint a native input's
            // border.
            variant ring {
                #[default]
                off(_t) {}
                on(t) { border_color: t.color.focus_ring() }
            }
            // The disabled look for a node that is NOT itself the disabled
            // input (an adorned field's row shell). Same opacity as the
            // state overlay.
            variant dimmed {
                #[default]
                off(_t) {}
                on(_t) { opacity: FIELD_DISABLED_OPACITY }
            }
            // The size-dependent shell GAP rides (adorned, size) compounds —
            // gap = edge pad − the input's 2px inset, so icon↔text spacing
            // matches edge↔icon spacing. They also re-zero the size axis's
            // vertical padding: `adorned` < `size` alphabetically, so the
            // lone `adorned=on` arm loses to it.
            compound (adorned: on, size: sm)(_t) { gap: ADORNED_GAP_SM, padding_vertical: Length::Px(0.0) }
            compound (adorned: on, size: md)(_t) { gap: ADORNED_GAP_MD, padding_vertical: Length::Px(0.0) }
            compound (adorned: on, size: lg)(_t) { gap: ADORNED_GAP_LG, padding_vertical: Length::Px(0.0) }
            // The input inside the shell keeps the 2px inset at every size:
            // the `size` arm's horizontal padding would otherwise win over
            // the `placement: shell` arm (see that arm).
            compound (placement: shell, size: sm)(_t) { padding_horizontal: FIELD_BARE_H_PAD }
            compound (placement: shell, size: md)(_t) { padding_horizontal: FIELD_BARE_H_PAD }
            compound (placement: shell, size: lg)(_t) { padding_horizontal: FIELD_BARE_H_PAD }
            // An inline field has no box to pad, and sets the line of the
            // Typography kind its size's font belongs to (body_sm, body,
            // body_lg), so swapping that text for the field moves nothing.
            // Compounds, because `size` merges over `appearance`. Declared
            // after the shell compounds so an adorned inline field's inner
            // input is unpadded too.
            compound (appearance: inline, size: sm)(_t) { padding: Length::Px(0.0), line_height: INLINE_LINE_SM_PX }
            compound (appearance: inline, size: md)(_t) { padding: Length::Px(0.0), line_height: INLINE_LINE_MD_PX }
            compound (appearance: inline, size: lg)(_t) { padding: Length::Px(0.0), line_height: INLINE_LINE_LG_PX }
            // Focus on an inline field: the control fill behind the text,
            // which changes no size (it has no border for the ring).
            compound (appearance: inline, ring: on)(t) { background: t.color.control() }
            state focused(t) { border_color: t.color.focus_ring() }
            state disabled(_t) { opacity: FIELD_DISABLED_OPACITY }
            transitions {
                background: 250ms EaseInOut,
                color: 250ms EaseInOut,
                border_color: 150ms EaseOut,
            }
        }

        /// The help / error line under the input: muted, or the tone's soft
        /// foreground (Danger on a validation error).
        slot help {
            extend(help_tone_arms)
            base(t) {
                font_size: t.typography.caption_size(),
            }
            variant tone {
                #[default]
                default(t) { color: t.color.text_muted() }
            }
            transitions {
                color: 250ms EaseInOut,
            }
        }

        /// A `Textarea`'s leading or trailing adornments: one column each
        /// side of the text. `leading` sits at the top edge and `trailing`
        /// at the bottom, so a growing box keeps a mic or send button
        /// beside the last line; the vertical padding is the input's, so a
        /// glyph lines up with the first (or last) line of text.
        slot edge_adornment {
            base(_t) {
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
            }
            variant edge {
                #[default]
                leading(_t) { align_self: AlignSelf::FlexStart }
                trailing(_t) { align_self: AlignSelf::FlexEnd }
            }
            variant size {
                sm(t) { padding_vertical: t.spacing.xs(), gap: ADORNED_GAP_SM }
                md(t) { padding_vertical: t.spacing.sm(), gap: ADORNED_GAP_MD }
                lg(t) { padding_vertical: t.spacing.md(), gap: ADORNED_GAP_LG }
            }
        }

        /// A tappable [`Adornment::Button`]: its box is the icon (no
        /// padding), so it sits where an [`Adornment::Icon`] would, with a
        /// pointer cursor and a hover/press dim. On phones its tap area
        /// (`adornment_tap_area`) is at least `MIN_TOUCH_TARGET_PX` square.
        slot adornment {
            extend(adornment_tap_area)
            base(_t) {
                cursor: Cursor::Pointer,
                align_items: AlignItems::Center,
                justify_content: JustifyContent::Center,
            }
            state hovered(_t) { opacity: 0.65 }
            state pressed(_t) { opacity: 0.4 }
        }
    }
}

/// The adornment button's phone tap area: hit slop, so the button's box
/// stays the size of its icon and sits where an [`Adornment::Icon`] sits
/// (a box grown to the floor would centre the glyph 14pt further in, #4390).
///
/// The slop toward the input is cut short at the input, whose own box wins
/// over a neighbour's slop, so the text is never under the button's tap area
/// and that side gives only the row's gap. `min_hit_size` is therefore sized
/// per field size so the gap, the icon and the outward side still make
/// [`MIN_TOUCH_TARGET_PX`](crate::touch::MIN_TOUCH_TARGET_PX). Two buttons in
/// a row split the space between them down the middle, so the second keeps a
/// margin that lets both reaches fit side by side.
///
/// Released from `touch::touch_target_release()` up. An app-defined size
/// gets the plain [`tap_area`](crate::touch::tap_area).
fn adornment_tap_area(s: &mut SlotRestyle<'_, FieldStyles>) {
    crate::touch::tap_area(s);
    let min = crate::touch::MIN_TOUCH_TARGET_PX;
    let px = |v: f32| Some(Tokenized::Literal(Length::Px(v)));
    // `Breakpoint::Xs` has no overlay: it is released everywhere already.
    let release = crate::touch::touch_target_release().axis_name();
    // The ✕'s axis while its trailing button is hidden.
    s.raw_arm(BEFORE_AXIS, BEFORE_NONE, StyleRules::default());
    for (size, gap) in ADORNED_GAPS {
        let key = size.as_variant_str();
        let icon = adornment_icon_px_for(key);
        let hit = (icon + 2.0 * (min - icon - gap)).max(min);
        s.raw_arm("size", key, StyleRules { min_hit_size: px(hit), ..Default::default() });
        // The space between two buttons is this margin plus the row's gap,
        // and must hold one outward reach from each.
        let margin = (hit - icon) - gap;
        s.raw_compound(
            &[("size", key), (AFTER_AXIS, AFTER_BUTTON)],
            StyleRules { margin_left: px(margin), ..Default::default() },
        );
        s.raw_compound(
            &[("size", key), (BEFORE_AXIS, BEFORE_BUTTON)],
            StyleRules { margin_right: px(margin), ..Default::default() },
        );
        if let Some(release) = release {
            s.raw_compound(&[("size", key), (release, "on")], crate::touch::no_tap_area());
            s.raw_compound(
                &[("size", key), (AFTER_AXIS, AFTER_BUTTON), (release, "on")],
                StyleRules { margin_left: px(0.0), ..Default::default() },
            );
            s.raw_compound(
                &[("size", key), (BEFORE_AXIS, BEFORE_BUTTON), (release, "on")],
                StyleRules { margin_right: px(0.0), ..Default::default() },
            );
        }
    }
}

/// The input slot's `extend` hook: the tone arms and the phone floor.
fn input_arms(s: &mut SlotRestyle<'_, FieldStyles>) {
    input_tone_arms(s);
    input_touch_target(s);
}

/// The input box's phone tap target: [`touch_target_height`]
/// (`MIN_TOUCH_TARGET_PX` tall through the `Sm` band, its natural height
/// from `touch::touch_target_release()` up). The height alone: a field's
/// width is its layout's, and the floor's `auto` width release would
/// replace the `min_width: 0` an adorned field's inner input carries.
///
/// It floors the node that takes the typing: the plain input, and the
/// input inside an adorned field's row shell. Two arms opt out, since an
/// arm outranks the floor at every width: `adorned: on` (the shell is the
/// floored input plus the shell's border, so an adorned field is two
/// border widths taller than a plain one on a phone) and `appearance:
/// inline` (text that can be typed into keeps its line's height).
///
/// The inner input carries the floor, not the shell, because a tap that
/// misses the input (on the shell's border or an icon) does nothing: a
/// floored shell would leave the input inside it two border widths short
/// of the floor.
///
/// [`touch_target_height`]: crate::touch::touch_target_height
fn input_touch_target(s: &mut SlotRestyle<'_, FieldStyles>) {
    crate::touch::touch_target_height(s);
}

/// The input's tone arms: each registered tone paints the border its stroke
/// color. Plus the shell's disabled fix-up: the input INSIDE a dimmed shell
/// still gets its own DISABLED state bit, and opacity multiplies down the
/// tree (0.55 × 0.55 ≈ 0.3, fainter than the border around it) — this
/// compound (compounds outrank states) cancels the input's own dim; the
/// shell's covers it.
fn input_tone_arms(s: &mut SlotRestyle<'_, FieldStyles>) {
    tone_arms(s, &semantic_tones(), |ctx| StyleRules {
        border_top_color: Some(ctx.tone.stroke_color(ctx.theme)),
        border_right_color: Some(ctx.tone.stroke_color(ctx.theme)),
        border_bottom_color: Some(ctx.tone.stroke_color(ctx.theme)),
        border_left_color: Some(ctx.tone.stroke_color(ctx.theme)),
        ..Default::default()
    });
    s.raw_compound(
        &[("placement", "shell"), ("__state_disabled", "on")],
        StyleRules { opacity: Some(Tokenized::Literal(1.0)), ..Default::default() },
    );
}

/// The help line's tone arms: each registered tone's soft foreground.
fn help_tone_arms(s: &mut SlotRestyle<'_, FieldStyles>) {
    tone_arms(s, &semantic_tones(), |ctx| StyleRules {
        color: Some(ctx.tone.soft_fg(ctx.theme)),
        ..Default::default()
    });
}

/// The `tone` key a field draws with: the explicit tone, else Danger while
/// an error shows, else the neutral `default` arm.
pub(crate) fn field_tone_key(tone: Option<ToneRef>, has_error: bool) -> &'static str {
    match tone {
        Some(t) => t.key(),
        None if has_error => tones::Danger.key(),
        None => "default",
    }
}

// Reactive-by-default: `#[props]` rewrites each scalar-DATA field `T` →
// `Reactive<T>` so a `ui!` call site can pass a `Signal`/`rx!` and have it
// carry through live (a bare value stays a zero-overhead `Static` snapshot).
// EVERY data prop here is reactive. The exclusions are a different category,
// NOT "static": `on_change` (a handler — invoked on events, never rendered to
// a sink), the controlled `value` `Signal` (already a reactive *source*), the
// already-`Reactive` text props, and the `Adornment` slots — which are
// ELEMENT-BUILDERS (`Rc<dyn Fn() -> Element>`), the *children* category, whose
// reactivity is structural/internal (reactive content inside
// `Adornment::element`, e.g. the password recipe), not data-reactive.
// `Reactive<Adornment>` can't even route: `switch` needs `PartialEq` and an
// element-builder isn't comparable — so a bare `Adornment` is the right type.
#[runtime_core::props(styles = FieldStyles)]
#[derive(IdealystSchema)]
pub struct FieldProps {
    /// Optional field label. `Reactive<Option<String>>` — static
    /// (`None`/`Some`) or live (signal/`rx!`).
    #[schema(constraint = "reactive: static Option<String> or Signal/rx!")]
    #[prop(example = "Email")]
    pub label: Reactive<Option<String>>,
    /// A short muted note beside the label — "Optional", "Required",
    /// "Max 20". `Reactive<Option<String>>` — static or live. Default
    /// `None`.
    // Left out of the docs controls: the derive compares its controls as
    // one tuple, and std implements `PartialEq` for tuples of at most 12.
    #[schema(constraint = "reactive: static Option<String> or Signal/rx!")]
    pub label_hint: Option<String>,
    /// The input's current text. The host owns this signal; the Field
    /// reads it to populate the input and writes via `on_change`.
    pub value: Signal<String>,
    /// Fires with the new text on each edit.
    pub on_change: Rc<dyn Fn(String)>,
    /// Placeholder shown when the input is empty.
    #[prop(example = Some(String::from("you@example.com")))]
    pub placeholder: Option<String>,
    /// Helper text below the input. `Reactive<Option<String>>` — static
    /// or live (signal/`rx!`).
    #[schema(constraint = "reactive: static Option<String> or Signal/rx!")]
    pub help: Reactive<Option<String>>,
    /// Error text below the input; takes precedence over `help` when
    /// present. `Reactive<Option<String>>` — typically the live one
    /// (validation result).
    #[schema(constraint = "reactive: static Option<String> or Signal/rx!")]
    pub error: Reactive<Option<String>>,
    /// Optional tone overlay (border + help-text color). A bare marker
    /// coerces (`tone = tone::Warning` in `ui!`, or `tone::Warning.into()`
    /// in a struct literal); `Some(tone::Warning.into())` also works.
    pub tone: Option<ToneRef>,
    /// Input density (`Sm`/`Md`/`Lg`, or an app-defined [`FieldSize`]) —
    /// drives padding + font size. Default `Md`.
    pub size: FieldSize,
    /// Visual shell: `Outline` (bordered, default), `Contained` (filled),
    /// `Bare` (no chrome), `Inline`, or an app-defined [`FieldAppearance`].
    /// `Inline` is text that can be typed into, for renaming in place: no
    /// padding, border or ring, Typography's line for the size's font
    /// (`Md` = `body`), and a quiet fill behind the text while focused, so
    /// swapping text for it moves nothing. Match a title's type through
    /// `styles` (`input`: font size, weight, line height). The others keep
    /// a focus ring.
    pub variant: FieldAppearance,
    /// Mask the entered text (password entry). Forwarded to the underlying
    /// `text_input` primitive's `secure` flag. `Reactive<bool>` — a static
    /// `bool` (the common case) or a live `Signal`/`rx!` so the mask can
    /// toggle at runtime (password show/hide) without rebuilding the input.
    #[schema(constraint = "reactive: static bool or Signal/rx!")]
    pub secure: Reactive<bool>,
    /// Which on-screen keyboard a phone or tablet shows for this field —
    /// `KeyboardKind::Email` (the `@` / `.com` layout, no auto-capitalize or
    /// auto-correct), `Phone` (a dial pad), `Number` (digits), `Decimal`
    /// (digits + separator), `Url`, or `Default`. Forwarded to the
    /// underlying `text_input` primitive's `keyboard`. A hint, not
    /// validation: the field still accepts any text (paste, a hardware
    /// keyboard). Composes with `secure` (a masked `Number` field is a PIN
    /// pad). Desktop platforms have no soft keyboard and ignore it.
    /// Reactive: a `Signal`/`rx!` re-applies in place without rebuilding the
    /// input. Default `KeyboardKind::Default`.
    #[schema(constraint = "reactive: static KeyboardKind or Signal/rx!")]
    pub keyboard: KeyboardKind,
    /// Whether the field holds something a screen share must not show.
    /// Android 15+ blanks the whole window in a capture while a `secure`
    /// field is on screen; `ContentSensitivity::NotSensitive` lets it show
    /// (a kiosk PIN, supported over live video). Forwarded to the
    /// `text_input` primitive's `content_sensitivity`; the other platforms
    /// ignore it. Reactive. Default `Auto`: the app's own setting, else
    /// Android's rule.
    #[schema(constraint = "reactive: static ContentSensitivity or Signal/rx!")]
    pub content_sensitivity: ContentSensitivity,
    /// What the soft keyboard's return key says on phones and tablets:
    /// `ReturnKey::Next` on a field that moves to the next one, `Go` on one
    /// that signs in, `Send`, `Search`, `Done`. A label only: pressing it
    /// still reaches `on_key_down` as Enter, and what it does is the app's.
    /// Forwarded to the `text_input` primitive's `return_key`; desktop
    /// platforms ignore it. Reactive. Default `ReturnKey::Default`.
    #[schema(constraint = "reactive: static ReturnKey or Signal/rx!")]
    pub return_key: ReturnKey,
    /// Leading adornment (icon/element) rendered before the input, inside the
    /// field box. Default [`Adornment::None`]. See [`Adornment`]. An
    /// element-builder (children category) — kept bare; reactivity is internal
    /// (`Adornment::element(move || …reactive content…)`), not `Reactive<_>`.
    #[prop(static)]
    pub leading: Adornment,
    /// Trailing adornment rendered after the input, inside the field box.
    /// Default [`Adornment::None`]. See [`Adornment`]. Element-builder
    /// (children category) — kept bare; reactivity is internal, not
    /// `Reactive<_>` (an element-builder isn't `PartialEq`, so it can't route).
    #[prop(static)]
    pub trailing: Adornment,
    /// Show `leading` only while this returns `true`. Read reactively: the
    /// adornment mounts and unmounts as the signals it reads change, and
    /// the field keeps its adorned layout throughout, so the input never
    /// rebuilds or jumps. `None` (default) always shows it.
    #[prop(static)]
    pub leading_when: Option<Rc<dyn Fn() -> bool>>,
    /// Show `trailing` only while this returns `true` — a scan button while
    /// the field is empty: `trailing_when = Some(Rc::new(move ||
    /// query.get().is_empty()))`. Same contract as `leading_when`. For a
    /// clear ✕ use `clearable`.
    #[prop(static)]
    pub trailing_when: Option<Rc<dyn Fn() -> bool>>,
    /// Pin an exact minimum input height in pixels. When set, it layers a
    /// `min-height` on top of the size-derived height so the input can't
    /// shrink below it — use this to match a design's exact px floor (e.g.
    /// `min_height = Some(48.0)`) instead of guessing a `size`. `None`
    /// (the default) leaves the height fully size-derived.
    #[schema(constraint = "pixels; None = size-derived height")]
    pub min_height: Option<f32>,
    /// Pin an exact input width in pixels. `None` (the default) lets the
    /// input fill its column as usual; `Some(px)` fixes the width.
    #[schema(constraint = "pixels; None = fill column")]
    pub width: Option<f32>,
    /// Bind the field's underlying input to a `Ref<TextInputHandle>` for
    /// imperative `focus()` / `blur()` / `select_all()`. `None` (default) binds
    /// nothing. Works for both plain and adorned layouts (the ref tracks the
    /// inner input either way).
    #[prop(static)]
    pub field_ref: Option<runtime_core::Ref<runtime_core::primitives::text_input::TextInputHandle>>,
    /// Observe the input's focus transitions (`true` = gained focus,
    /// `false` = blurred). The Field already bridges `on_focus` internally
    /// for its focus ring; this forwards the same transitions to the host —
    /// e.g. `DateInput` normalizes its text on blur. `None` (default)
    /// forwards nothing.
    pub on_focus_change: Option<Rc<dyn Fn(bool)>>,
    /// Show a clear ✕ inside the box while the field holds text, for search
    /// and filter fields and most free text. Pressing it calls `on_change`
    /// with an empty string (write it to `value` as for typing), and the
    /// input keeps focus. It sits where a trailing [`Adornment::Icon`] would,
    /// before any `trailing` adornment, with the tap area of an
    /// [`Adornment::Button`], and is disabled with the field. Its accessible
    /// name is `idea_ui::UiLabels::clear`. A clearable field keeps the
    /// adorned layout while empty. Default `false`. Reactive.
    #[schema(constraint = "reactive: static bool or Signal/rx!")]
    pub clearable: bool,
    /// Intercept key presses on the inner input before the platform's
    /// default handling (see [`runtime_core::primitives::key`]). Return
    /// [`KeyOutcome::PreventDefault`] to swallow a key — e.g.
    /// `DateInput` turns Tab into "complete the current date segment".
    /// `None` (default) attaches no handler.
    pub on_key_down: Option<Rc<dyn Fn(&KeyEvent) -> KeyOutcome>>,
    /// Images and files pasted into the field (a screenshot, a copied
    /// file), as the same `DroppedFile`s a file drop delivers —
    /// `file_picker::pasted_files(e)` turns them into `PickedFile`s for
    /// the upload path picking and dropping already use. Runs only for a
    /// paste that carries at least one image or file, before its text
    /// lands; that text still inserts unless the handler calls
    /// `e.skip_text()` (a Finder file copy carries its name as text). A
    /// text-only paste never calls it. `None` (the default) attaches
    /// nothing and pastes text exactly as before. Set it with
    /// `Some(Rc::new(move |e: &PasteEvent| …))`.
    #[prop(static)]
    pub on_paste: Option<Handler<dyn Fn(&runtime_core::PasteEvent)>>,
    /// Focus the input once, right after the Field mounts (HTML
    /// `autofocus`) — e.g. a command palette's search box. Mount-time only
    /// (a plain `bool`, not reactive); when several autofocus fields mount
    /// together the last one wins. Works inside a `Modal`/portal: the
    /// focus waits for the input to be attached, so no timer is needed.
    /// Default `false`.
    #[prop(static)]
    pub autofocus: bool,
    /// Make the field read-only and inert — e.g. a frozen, published
    /// version of a settings form. While `true` the input is not editable
    /// and not keyboard-focusable (it drops focus if it held it),
    /// `on_change` never fires, `autofocus` is skipped, the field dims (the
    /// input sheet's `state disabled` overlay; an adorned field dims its
    /// whole box) and `Adornment::Button`s are disabled with it. Default
    /// `false`. Reactive: pass a `Signal<bool>`/`rx!` and the field enables
    /// and disables in place, without rebuilding the input.
    #[schema(constraint = "reactive: static bool or Signal/rx!")]
    pub disabled: bool,
    /// How the typed text sits in the input: `FieldAlign::Right` for a figure
    /// typed in place under a right-aligned table header, so it ends on the same
    /// line as the read-only figures around it. Default `FieldAlign::Natural`.
    /// Reactive.
    // Left out of the docs controls for the same tuple limit as `label_hint`.
    pub text_align: FieldAlign,
    /// The input's accessible name — what screen readers announce and what
    /// the robot reports as the input's `label`. Defaults to `label`. Set
    /// it when the visible label is drawn OUTSIDE this component (a custom
    /// label row), so the input is still named. Snapshot at build, like
    /// every a11y name here.
    #[prop(static)]
    pub accessibility_label: Option<String>,
    /// Optional robot/E2E test id, forwarded to the `text_input` itself
    /// (not the label column or an adorned field's row shell), so
    /// `app.test_id(…).fill(…)` types into it. Inert outside a robot build.
    pub test_id: Option<&'static str>,
}

impl Default for FieldProps {
    fn default() -> Self {
        Self {
            accessibility_label: None,
            test_id: None,
            label: Reactive::Static(None),
            label_hint: Reactive::Static(None),
            value: runtime_core::signal(String::new()),
            on_change: Rc::new(|_| {}),
            placeholder: Reactive::Static(None),
            help: Reactive::Static(None),
            error: Reactive::Static(None),
            tone: Reactive::Static(None),
            size: Reactive::Static(FieldSize::default()),
            variant: Reactive::Static(FieldAppearance::default()),
            secure: Reactive::Static(false),
            keyboard: Reactive::Static(KeyboardKind::Default),
            content_sensitivity: Reactive::Static(ContentSensitivity::Auto),
            return_key: Reactive::Static(ReturnKey::Default),
            leading: Adornment::None,
            trailing: Adornment::None,
            leading_when: None,
            trailing_when: None,
            min_height: Reactive::Static(None),
            width: Reactive::Static(None),
            field_ref: None,
            on_focus_change: None,
            on_key_down: None,
            on_paste: None,
            autofocus: false,
            disabled: Reactive::Static(false),
            clearable: Reactive::Static(false),
            text_align: Reactive::Static(FieldAlign::default()),
            styles: Default::default(),
        }
    }
}

/// Renders a labeled text input with optional helper/error text. Composes
/// an optional label, a `text_input` styled by the size × appearance × tone
/// axes of [`FieldStyles::input`], and a helper/error line (error takes
/// precedence) into a column.
#[component]
pub fn Field(props: &FieldProps) -> Element {
    let value = props.value;
    let on_change = props.on_change.clone();
    let styles = props.styles.clone();

    // `size` snapshot, used only for the adornment SIZING below
    // (size-derived icon px). A live `size` re-styles the INPUT through its
    // reactive style.
    let size = props.size.get();

    let error = props.error.clone();

    // The effective tone key, reading `tone`/`error` LIVE: explicit tone
    // wins; otherwise Danger while an error shows. The tone matters
    // reactively only when it's a live prop, or absent-and-derived from a
    // live `error` (D9 — an explicit fixed tone makes `error`
    // style-irrelevant).
    let tone_key_for = {
        let tone = props.tone.clone();
        let error = error.clone();
        move || field_tone_key(tone.get(), error.get().is_some())
    };

    // Size and appearance, shared by the input and the adorned shell.
    let values = FieldStyles::values().set(props.size.clone()).set(props.variant.clone());

    // The input's slot style. The focus ring rides the `ring` AXIS and the
    // per-instance dims (`min_height` / `width`) the INLINE layer —
    // independent layers, so focusing a field with `min_height` keeps the
    // height, and BOTH focus states premint (a computed layer here made
    // the focused evaluation non-premintable: focusing any text input
    // panicked under `--premint-only`).
    let make_input_style = {
        let values = values.clone();
        let styles = styles.clone();
        let min_height = props.min_height.clone();
        let width = props.width.clone();
        let tone_key_for = tone_key_for.clone();
        let text_align = props.text_align.clone();
        move |focused: Signal<bool>| -> runtime_core::SlotStyle<FieldStyles> {
            let mut style = FieldStyles::input()
                .values(&values)
                .set(text_align.clone())
                .raw_with("tone", tone_key_for.clone())
                .set(derived(move || FieldRing::from(focused.get())));
            let dims = |mh: Option<f32>, w: Option<f32>| StyleRules {
                min_height: mh.map(|h| Tokenized::Literal(Length::Px(h))),
                width: w.map(|w| Tokenized::Literal(Length::Px(w))),
                ..Default::default()
            };
            if let (LiveValue::Static(mh), LiveValue::Static(w)) = (&min_height.live(), &width.live()) {
                if mh.is_some() || w.is_some() {
                    style = style.inline(dims(*mh, *w));
                }
            } else {
                // Live dims: an inline layer that tracks them.
                let (mh, w) = (min_height.clone(), width.clone());
                style = style.inline_with(move || dims(mh.get(), w.get()));
            }
            style.overridden(styles.input.as_ref())
        }
    };

    let label_node =
        crate::components::field_label_line(props.label.clone(), props.label_hint.clone(), &styles);

    // error wins over help. Combine into one `Reactive<Option<String>>`,
    // staying `Static` when both inputs are (no Effect, and no empty
    // help slot when both are absent).
    let help_combined = match (props.error.live(), props.help.live()) {
        (LiveValue::Static(e), LiveValue::Static(h)) => Reactive::Static(e.or(h)),
        (e, h) => Reactive::Dynamic(Rc::new(move || e.get().or_else(|| h.get()))),
    };

    // The help line's tone tracks the input tone. When `tone` or `error` is
    // LIVE the help style must be reactive: the tone derives from `error`,
    // so a build-time key snapshots `default` (muted grey) for a Field
    // whose error starts `None`, and the first validation error would then
    // paint grey instead of Danger. With both static it stays a one-shot
    // (premintable, Effect-free) application.
    let help_style = if props.tone.is_static() && error.is_static() {
        FieldStyles::help().values(&values).raw("tone", tone_key_for())
    } else {
        FieldStyles::help().values(&values).raw_with("tone", tone_key_for.clone())
    };
    let help_node = crate::components::optional_reactive_text(
        help_combined,
        help_style.overridden(styles.help.as_ref()),
    );

    let secure = props.secure.clone();
    let leading = shown_adornment(&props.leading, props.leading_when.clone(), size, &props.disabled, &styles);
    let trailing = shown_adornment(&props.trailing, props.trailing_when.clone(), size, &props.disabled, &styles);
    // The ✕ sits inward of the trailing adornment, as `DateInput`'s does.
    let clear = clear_region(props, size);
    // A clearable field takes its adorned layout before there is text, so
    // the input is not swapped for another as the ✕ comes and goes.
    let adorned = !leading.is_empty() || clear.is_some() || !trailing.is_empty();

    // `placeholder` is routed LIVE: a reactive source updates the native
    // placeholder in place (no rebuild); a `Static` one sets it once.
    // idealyst-lint-disable-next-line prefer-ui-macro -- the handlers, ref and names attach only when present
    let mut input = runtime_core::text_input(value, move |v: String| (on_change)(v))
        .secure(secure)
        .keyboard(props.keyboard.clone())
        .content_sensitivity(props.content_sensitivity.clone())
        .return_key(props.return_key.clone())
        .placeholder_reactive(props.placeholder.clone())
        .placeholder_color(crate::components::placeholder_ink())
        .autofocus(props.autofocus);
    // Accessible name: the explicit override, else the visible label. The
    // label is a sibling of the input, so the input can't derive it.
    // Snapshot — the a11y prop bag is plain data (Checkbox does the same).
    if let Some(name) = props.accessibility_label.clone().or_else(|| props.label.get()) {
        input = input.a11y_label(name);
    }
    if let Some(field_ref) = props.field_ref.clone() {
        input = input.bind(field_ref);
    }
    input = with_test_id!(input, props.test_id);
    // Attached only when present (a silent no-op handler would still
    // claim every key press on some backends).
    if let Some(on_key) = props.on_key_down.clone() {
        input = input.on_key_down(move |e| (on_key)(e));
    }
    if let Some(on_paste) = props.on_paste.clone() {
        input = input.on_paste(move |e| on_paste(e));
    }
    // `disabled` rides the primitive: native inert + out of keyboard focus,
    // the `on_change` gate, and the DISABLED state bit (the slot's `state
    // disabled` dim). Attached only when the field can be disabled — a
    // `Static(false)` field carries no binding (Switch / Button parity).
    let input = match props.disabled.live() {
        LiveValue::Static(false) => input,
        LiveValue::Static(true) => input.disabled(true),
        live => input.disabled(move || live.get()),
    };

    let focused = runtime_core::signal(false);
    let notify_focus = props.on_focus_change.clone();
    let input = input.on_focus(move |f| {
        focused.set(f);
        if let Some(cb) = &notify_focus {
            cb(f);
        }
    });

    // The "field box" — either the bare input (no adornments) or a flex-row
    // SHELL wrapping a bare input with leading/trailing adornments.
    //
    // FOCUS RING (both layouts): `on_focus` → `focused` → the `ring` axis —
    // NOT the slot's `__state_focused` overlay. A plain `view` shell can't
    // receive the inner input's FOCUSED state, and on macOS the state
    // overlay does not repaint a native text input's border; `on_focus`
    // fires reliably from the field-editor engage/resign. One mechanism for
    // both layouts keeps the rings identical. INVARIANT (D9): the input
    // style is therefore always reactive.
    let field_box: Element = if adorned {
        // ADORNED: the chrome lives on the row SHELL; the input goes flat
        // and fills the row (the `placement = shell` arm).
        // The instance's `input` override reaches the inner input without
        // what draws a box: the shell is the field's box, and a shadow or
        // fill given to both drew a second one inside it.
        let inner_override = styles.input.as_ref().map(|o| o.map_rules(without_box_paint));
        // An inline field's inner input stays inline, so it is unpadded
        // like the row around it.
        let inner_appearance = match props.variant.live() {
            LiveValue::Static(a) => Reactive::Static(inner_input_appearance(a)),
            live => Reactive::Dynamic(Rc::new(move || inner_input_appearance(live.get()))),
        };
        let bare_style = FieldStyles::input()
            .values(&values)
            .set(inner_appearance)
            .set(FieldPlacement::Shell)
            .set(props.text_align.clone())
            .overridden(inner_override.as_ref());
        let input_node = input.with_style(bare_style).into_element();
        // The shell: field chrome + tone border + row layout (`adorned`),
        // the `ring` while the inner input is focused, `dimmed` while
        // disabled — every arm build-time CSS, so a focus flip is a class
        // swap.
        let shell_disabled = props.disabled.clone();
        let shell_style = make_input_style(focused)
            .set(FieldAdorned::On)
            .set(derived(move || FieldDimmed::from(shell_disabled.get())));
        // The adornments are RECEIVED children (props), splatted around
        // the input.
        ui! {
            view(style = shell_style) {
                leading
                input_node
                clear
                trailing
            }
        }
    } else {
        input.with_style(make_input_style(focused)).into_element()
    };

    let group_style = FieldStyles::group().values(&values).overridden(styles.group.as_ref());
    // `label_node` / `help_node` are `Option<Element>` — an absent one
    // splats to nothing.
    ui! {
        view(style = group_style) {
            label_node
            field_box
            help_node
        }
    }
}

recipe!(
    Field,
    /// Password field with a show/hide toggle, built from a reactive `secure`
    /// plus a trailing adornment. `secure = rx!(!visible.get())` makes the mask
    /// itself reactive: the Field is NOT wrapped in a `switch`, the underlying
    /// `text_input` is never rebuilt, and the typed `value` is never disturbed
    /// when the mask toggles — the framework flips the native secure-entry mode
    /// in place (on macOS, an in-place `NSSecureTextFieldCell` swap). The eye
    /// glyph is a reactive `text` leaf that flips with the same `visible`
    /// signal, so nothing in the tree is rebuilt on toggle. Swap the emoji for
    /// `icon = Some(icons_lucide::EYE/EYE_OFF)` in an app with an icon pack.
    pub fn field_password_with_visibility_toggle() -> ::runtime_core::Element {
        use crate::components::field::{Adornment, Field};
        use ::runtime_core::{pressable, rx, signal, text, ui, IntoElement};
        use ::std::rc::Rc;

        let value = signal(String::new());
        let visible = signal(false);
        let on_change: Rc<dyn Fn(String)> = Rc::new(move |v: String| value.set(v));
        let toggle: Rc<dyn Fn()> = Rc::new(move || visible.set(!visible.get()));

        ui! {
            Field(
                value = value,
                on_change = on_change,
                placeholder = "Password".to_string(),
                secure = rx!(!visible.get()),
                trailing = Adornment::element(move || {
                    let toggle = toggle.clone();
                    let glyph = text(move || {
                        if visible.get() { "🙈".to_string() } else { "👁".to_string() }
                    })
                    .into_element();
                    pressable(vec![glyph], move || (toggle)()).into_element()
                }),
            )
        }
    }
);

/// `rules` without what paints a box (fill, gradient, border, corner
/// radius, shadow): what an adorned field's inner input takes from an
/// `input` override, the shell drawing the box. Text, spacing and sizing
/// pass through.
fn without_box_paint(rules: &StyleRules) -> StyleRules {
    StyleRules {
        background: None,
        background_gradient: None,
        shadow: None,
        border_top_width: None,
        border_right_width: None,
        border_bottom_width: None,
        border_left_width: None,
        border_top_color: None,
        border_right_color: None,
        border_bottom_color: None,
        border_left_color: None,
        border_style: None,
        border_top_left_radius: None,
        border_top_right_radius: None,
        border_bottom_left_radius: None,
        border_bottom_right_radius: None,
        ..rules.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Regression: the editor left its placeholder in the native toolkit's
    /// own color, which follows the OS appearance, not the theme — dark gray
    /// on a dark theme on iOS. It sets the theme's muted text as the ink.
    #[test]
    fn regression_field_sets_the_theme_placeholder_ink() {
        idea_theme::testing::with_test_world(|| {
            idea_theme::theme::install_idea_theme(idea_theme::theme::light_theme());
            let inks = crate::test_support::editor_placeholder_inks(Field(&FieldProps::default()));
            assert_eq!(inks, vec![Some(idea_theme::tokens().color.text_muted().resolve())]);
        });
    }
    use crate::test_support::{classify, P, TStyle};

    /// LumiTask #3778: at 390 a Field's input measured 35 px tall, under the
    /// 44 pt phone floor every other kit control meets. The input (plain,
    /// or inside an adorned field's row shell) is floored through the `Sm`
    /// band at every size and boxed appearance, and released at `Md`. The
    /// shell takes no floor of its own; an inline field keeps its line's
    /// height at every width.
    #[test]
    fn regression_3778_field_input_meets_the_touch_floor_on_phones_only() {
        use crate::touch::MIN_TOUCH_TARGET_PX;
        fn at(app: &runtime_core::StyleApplication, overlays: &[&'static str]) -> Rc<StyleRules> {
            runtime_core::resolve_style(&overlays.iter().fold(app.clone(), |a, axis| a.with(*axis, "on")))
        }
        let min_h = |r: &StyleRules| r.min_height.as_ref().map(|t| t.resolve());
        idea_theme::testing::with_test_world(|| {
            idea_theme::theme::install_idea_theme(idea_theme::theme::light_theme());
            let floor = Some(Length::Px(MIN_TOUCH_TARGET_PX));
            let phones: [&[&'static str]; 2] = [&[], &["__bp_sm"]];
            let wide: &[&'static str] = &["__bp_sm", "__bp_md"];
            for size in [FieldSize::Sm, FieldSize::Md, FieldSize::Lg] {
                for look in [FieldAppearance::Outline, FieldAppearance::Contained, FieldAppearance::Bare] {
                    for (what, app) in [
                        ("input", FieldStyles::input().set(size).set(look).into_style_application()),
                        ("shell's input", FieldStyles::input().set(size).set(look).set(FieldPlacement::Shell).into_style_application()),
                    ] {
                        for phone in phones {
                            let rules = at(&app, phone);
                            assert_eq!(min_h(&rules), floor, "{what} {size:?} {look:?} at {phone:?}");
                            assert_eq!(rules.min_width, at(&app, wide).min_width, "{what}: the height alone");
                        }
                        assert_eq!(min_h(&at(&app, wide)), Some(Length::Auto), "{what} {size:?} {look:?} releases at Md");
                    }
                    let shell = FieldStyles::input().set(size).set(look).set(FieldAdorned::On).into_style_application();
                    for overlays in [&[][..], wide] {
                        assert_eq!(min_h(&at(&shell, overlays)), Some(Length::Auto), "the shell is not floored ({size:?} {look:?})");
                    }
                }
                let inline = FieldStyles::input().set(size).set(FieldAppearance::Inline).into_style_application();
                for overlays in [&[][..], &["__bp_sm"], wide] {
                    assert_eq!(min_h(&at(&inline, overlays)), Some(Length::Auto), "inline {size:?} at {overlays:?}");
                }
            }
        });
    }
    use idea_theme::testing::with_test_world;
    use idea_theme::theme::install_idea_theme;
    use idea_theme::theme::light_theme;
    use runtime_core::resolve_style;

    /// The Field group's first child: its label line.
    fn label_line(field: Element) -> Element {
        let P::View { mut children, .. } = classify(field) else {
            panic!("a Field is a group View");
        };
        children.remove(0)
    }

    fn text_of(el: Element) -> (Option<String>, Option<std::rc::Rc<runtime_core::StyleRules>>) {
        match classify(el) {
            P::Text { text, style, .. } => (text, style.map(|s| s.resolve())),
            other => panic!("expected a text node, got {}", match other {
                P::View { .. } => "view", P::Fragment { .. } => "fragment", P::Other(k) => k, P::TextInput { .. } => "text_input", P::Pressable { .. } => "pressable", P::Icon { .. } => "icon", _ => "other" }),
        }
    }

    /// `label_hint` draws a muted note beside the label ("Full name
    /// Optional"): the label line becomes a row of [label, hint], the hint
    /// in the theme's muted color. Without it the label stays a bare text.
    #[test]
    fn label_hint_draws_a_muted_note_beside_the_label() {
        with_test_world(|| {
            install_idea_theme(light_theme());
            let field = Field(&FieldProps {
                label: Reactive::Static(Some("Full name".into())),
                label_hint: Reactive::Static(Some("Optional".into())),
                ..Default::default()
            });
            let P::View { mut children, .. } = classify(label_line(field)) else {
                panic!("a hinted label is a row View");
            };
            assert_eq!(children.len(), 2, "[label, hint]");
            let (hint, hint_rules) = text_of(children.remove(1));
            let (label, label_rules) = text_of(children.remove(0));
            assert_eq!(label.as_deref(), Some("Full name"));
            assert_eq!(hint.as_deref(), Some("Optional"));
            let color = |r: Option<std::rc::Rc<runtime_core::StyleRules>>| {
                r.and_then(|r| r.color.clone()).map(|c| c.resolve())
            };
            assert_eq!(color(hint_rules), Some(idea_theme::tokens().color.text_muted().resolve()));
            assert_ne!(color(label_rules), Some(idea_theme::tokens().color.text_muted().resolve()));

            let plain = Field(&FieldProps {
                label: Reactive::Static(Some("Meters".into())),
                ..Default::default()
            });
            assert_eq!(text_of(label_line(plain)).0.as_deref(), Some("Meters"), "no hint, bare label");
        });
    }

    /// User-reported `--premint-only` panic: FOCUSING any text input.
    /// The input's style closure re-evaluates with `focused = true`, and
    /// that evaluation carried a `with_computed` layer (ring + dims in
    /// one slot) — non-premintable, so the reactive po arm panicked on
    /// the focus flip. Both evaluations must premint: the ring is the
    /// sheet's `ring` AXIS and per-instance dims ride the INLINE layer.
    /// Fails against the computed spelling (`preminted_class_list()` is
    /// `None` for a computed-carrying application).
    #[test]
    fn regression_focused_input_evaluation_premints() {
        with_test_world(|| {
            install_idea_theme(light_theme());
            let field = Field(&FieldProps {
                label: Reactive::Static(Some("Email".into())),
                min_height: Reactive::Static(Some(120.0)),
                ..Default::default()
            });
            let style = input_style_source(field);
            let app_of = |s: &TStyle| match s {
                TStyle::AppFn(f) => f(),
                _ => panic!("the Field input style is a reactive closure (INVARIANT D9)"),
            };
            // Resting evaluation (not focused).
            let resting = app_of(&style);
            assert!(
                resting.preminted_class_list().is_some(),
                "resting input evaluation must premint (dims ride inline)"
            );
            // The FOCUSED shape: same axes plus ring=on — build it the way
            // the closure does and assert it premints too. (Flipping the
            // component's internal focus signal isn't reachable from the
            // mirror; the ring arm's premintability is the load-bearing
            // half, and the closure's two branches differ only by it.)
            let focused = resting.clone().with("ring", "on");
            assert_ne!(
                focused.preminted_class_list(),
                resting.preminted_class_list(),
                "the ring is a stamped class"
            );
            assert!(
                focused.preminted_class_list().is_some(),
                "focused input evaluation must premint (ring is an enumerated axis)"
            );
        });
    }

    /// Pull the normalized style off the `text_input` node inside a built
    /// `Field` element tree (a `view` wrapping label/input/help).
    fn input_style_source(field: Element) -> TStyle {
        let children = match classify(field) {
            P::View { children, .. } => children,
            _ => panic!("Field renders a view wrapper"),
        };
        for c in children {
            if let P::TextInput { style, .. } = classify(c) {
                return style.expect("Field's text_input always has a style");
            }
        }
        panic!("Field tree has no text_input node");
    }

    /// Resolve a Field input's style to `StyleRules`, whether the source is
    /// static or reactive. Since the D9 focus-ring fix a non-adorned
    /// Field's input is ALWAYS a reactive closure (see the component body),
    /// so behavioral assertions resolve through whichever variant is present.
    fn resolve_input_style(field: Element) -> runtime_core::StyleRules {
        (*input_style_source(field).resolve()).clone()
    }

    fn theme() {
        install_idea_theme(light_theme());
    }

    fn px_of(l: &Option<runtime_core::Tokenized<Length>>) -> Option<Length> {
        l.as_ref().map(|t| t.resolve())
    }

    /// `Inline` is text that can be typed into (#2879): no padding, no
    /// border (so no ring), a transparent ground, and Typography's line for
    /// the size's font, so a title swapped for it keeps its height.
    #[test]
    fn an_inline_field_has_no_box_and_keeps_the_texts_line() {
        with_test_world(|| {
            theme();
            for (size, line) in
                [(FieldSize::Sm, INLINE_LINE_SM_PX), (FieldSize::Md, INLINE_LINE_MD_PX), (FieldSize::Lg, INLINE_LINE_LG_PX)]
            {
                let rules = resolve_input_style(Field(&FieldProps {
                    variant: Reactive::Static(FieldAppearance::Inline),
                    size: Reactive::Static(size),
                    ..Default::default()
                }));
                for pad in [&rules.padding_top, &rules.padding_bottom, &rules.padding_left, &rules.padding_right] {
                    assert_eq!(px_of(pad), Some(Length::Px(0.0)), "{size:?}");
                }
                for w in [&rules.border_top_width, &rules.border_right_width, &rules.border_bottom_width, &rules.border_left_width] {
                    assert_eq!(w.as_ref().map(|w| w.resolve()), Some(0.0), "{size:?}");
                }
                assert_eq!(rules.line_height.as_ref().map(|l| l.resolve()), Some(line), "{size:?}");
                assert_eq!(rules.background.as_ref().map(|c| c.resolve().0), Some("transparent".to_string()));
            }
            // Md is Typography body's line: the same box a body text has.
            assert_eq!(INLINE_LINE_MD_PX, 22.0);
        });
    }

    /// Focus on an inline field is the control fill behind the text, not
    /// a ring (it has no border to draw one on).
    #[test]
    fn a_focused_inline_field_shows_the_control_fill() {
        with_test_world(|| {
            theme();
            let at = |ring: FieldRing| {
                let app = FieldStyles::input().set(FieldAppearance::Inline).set(ring).into_style_application();
                runtime_core::resolve_style(&app).background.clone().and_then(|c| c.name().map(str::to_string))
            };
            assert_eq!(at(FieldRing::On).as_deref(), Some("color-control"));
            assert_eq!(at(FieldRing::Off), None, "transparent at rest");
        });
    }

    /// An adorned inline field (a ✓ after the name): the row and the input
    /// inside it are both unpadded, so the row is the text's height too.
    #[test]
    fn an_adorned_inline_field_is_unpadded_inside_and_out() {
        with_test_world(|| {
            theme();
            assert_eq!(inner_input_appearance(FieldAppearance::Inline), FieldAppearance::Inline);
            assert_eq!(inner_input_appearance(FieldAppearance::Outline), FieldAppearance::Bare);
            let inner = FieldStyles::input()
                .set(FieldAppearance::Inline)
                .set(FieldPlacement::Shell)
                .set(FieldSize::Md)
                .into_style_application();
            let inner = runtime_core::resolve_style(&inner);
            assert_eq!(px_of(&inner.padding_left), Some(Length::Px(0.0)));
            assert_eq!(px_of(&inner.padding_top), Some(Length::Px(0.0)));
            let shell = FieldStyles::input()
                .set(FieldAppearance::Inline)
                .set(FieldAdorned::On)
                .set(FieldSize::Md)
                .into_style_application();
            let shell = runtime_core::resolve_style(&shell);
            assert_eq!(px_of(&shell.padding_left), Some(Length::Px(0.0)));
            assert_eq!(px_of(&shell.padding_top), Some(Length::Px(0.0)));
        });
    }

    /// A field's box is the theme's control fill, not the surface it
    /// stands on, so it reads as a control on a card, a page or a dialog
    /// alike.
    #[test]
    fn a_field_rests_on_the_control_fill() {
        with_test_world(|| {
            theme();
            let rules = resolve_input_style(Field(&FieldProps::default()));
            assert_eq!(rules.background.as_ref().and_then(|c| c.name()), Some("color-control"));
        });
    }

    // D9 regression: a Field whose `error` is a live signal must attach
    // its input style as `StyleSource::Reactive`, and flipping the error
    // signal must change the resolved border color. Before the fix the
    // tone was snapshotted into a `StyleSource::Static` at build, so the
    // border never turned red on live validation (only the error TEXT did).
    #[test]
    fn reactive_error_drives_border_color_live() {
        with_test_world(|| {
            theme();
            let err: Signal<Option<String>> = runtime_core::signal(None);
            let props = FieldProps {
                error: err.into(),
                ..Default::default()
            };
            let src = input_style_source(Field(&props));

            let closure = match src {
                TStyle::AppFn(f) => f,
                _ => panic!(
                    "a Field with a reactive `error` must attach a reactive style \
                     source so the border re-resolves on validation (D9 regression)"
                ),
            };

            // No error → neutral border. The closure reads the signal each call.
            let border_none = resolve_style(&closure()).border_top_color.clone();
            err.set(Some("Required".into()));
            idea_theme::testing::commit();
            let border_err = resolve_style(&closure()).border_top_color.clone();

            assert!(
                border_none.is_some() && border_err.is_some(),
                "border color is set in both states"
            );
            assert_ne!(
                border_none, border_err,
                "flipping the error signal must change the input's border color \
                 (Danger tone vs neutral)"
            );
    });
    }

    // D9 (updated for the always-reactive focus-ring path): an EXPLICIT tone
    // overrides the error-derived tone. The static-fast-path guarantee this
    // test once asserted is gone by design (the non-adorned input now always
    // carries one style Effect for the macOS focus ring — see the component
    // body); what still must hold is the tone-precedence behavior, verified
    // by resolving the reactive closure.
    #[test]
    fn explicit_tone_overrides_error_derived_tone() {
        with_test_world(|| {
            theme();
            // Explicit Warning tone + a reactive error: the explicit tone wins,
            // so the resolved border color must NOT change when the error flips.
            let err: Signal<Option<String>> = runtime_core::signal(None);
            let props = FieldProps {
                error: err.into(),
                tone: Reactive::Static(Some(tones::Warning.into())),
                ..Default::default()
            };
            let border_no_err = resolve_input_style(Field(&props)).border_top_color.clone();
            err.set(Some("bad".into()));
            idea_theme::testing::commit();
            let border_err = resolve_input_style(Field(&props)).border_top_color.clone();
            assert!(border_no_err.is_some(), "explicit tone sets a border color");
            assert_eq!(
                border_no_err, border_err,
                "an explicit tone must override the error-derived tone — the border \
                 color stays the Warning tone regardless of the error signal"
            );
    });
    }

    // D6: a `min_height` prop pins the exact min-height in px.
    #[test]
    fn min_height_prop_sets_min_height_style() {
        with_test_world(|| {
            theme();
            let props = FieldProps {
                min_height: Reactive::Static(Some(48.0)),
                ..Default::default()
            };
            let rules = resolve_input_style(Field(&props));
            assert_eq!(
                rules.min_height,
                Some(Tokenized::Literal(Length::Px(48.0))),
                "min_height prop must pin an exact px min-height"
            );
    });
    }

    // D6: width prop pins an exact px width.
    #[test]
    fn width_prop_sets_width_style() {
        with_test_world(|| {
            theme();
            let props = FieldProps {
                width: Reactive::Static(Some(240.0)),
                ..Default::default()
            };
            let rules = resolve_input_style(Field(&props));
            assert_eq!(rules.width, Some(Tokenized::Literal(Length::Px(240.0))));
    });
    }

    /// The `autofocus` flag on the Field's `text_input`, found anywhere in
    /// the view tree (the adorned layout nests it inside the row shell).
    fn input_autofocus(el: Element) -> Option<bool> {
        match classify(el) {
            P::TextInput { autofocus, .. } => Some(autofocus),
            P::View { children, .. } => children.into_iter().find_map(input_autofocus),
            _ => None,
        }
    }

    /// `autofocus` reaches the primitive in both layouts, and defaults off.
    #[test]
    fn autofocus_forwards_to_the_text_input() {
        with_test_world(|| {
            theme();
            let on = FieldProps { autofocus: true, ..Default::default() };
            assert_eq!(input_autofocus(Field(&on)), Some(true));
            let adorned = FieldProps {
                autofocus: true,
                leading: Adornment::element(|| runtime_core::ui! { view() }),
                ..Default::default()
            };
            assert_eq!(input_autofocus(Field(&adorned)), Some(true), "adorned layout");
            assert_eq!(input_autofocus(Field(&FieldProps::default())), Some(false));
        });
    }

    /// Whether the Field's `text_input` carries an `on_paste` handler,
    /// found anywhere in the view tree.
    fn input_has_on_paste(el: Element) -> Option<bool> {
        match classify(el) {
            P::TextInput { on_paste, .. } => Some(on_paste.is_some()),
            P::View { children, .. } => children.into_iter().find_map(input_has_on_paste),
            _ => None,
        }
    }

    /// `on_paste` reaches the primitive, and nothing is attached without it.
    #[test]
    fn on_paste_forwards_to_the_text_input() {
        with_test_world(|| {
            theme();
            let on = FieldProps { on_paste: Some(Rc::new(|_: &runtime_core::PasteEvent| {})), ..Default::default() };
            assert_eq!(input_has_on_paste(Field(&on)), Some(true));
            assert_eq!(input_has_on_paste(Field(&FieldProps::default())), Some(false));
        });
    }

    /// The built Field's `text_input` accessible name.
    fn input_a11y_label(field: Element) -> Option<String> {
        let P::View { children, .. } = classify(field) else { panic!("Field renders a view wrapper") };
        children
            .into_iter()
            .find_map(|c| match classify(c) {
                P::TextInput { a11y_label, .. } => Some(a11y_label),
                _ => None,
            })
            .expect("Field tree has a text_input node")
    }

    /// A Field's input had no accessible name: its visible label is a
    /// sibling Text, so screen readers announced an unnamed field and the
    /// robot reported `label: null` for every form input.
    #[test]
    fn regression_field_label_names_its_input() {
        with_test_world(|| {
            theme();
            let labeled = FieldProps { label: Reactive::Static(Some("Email".into())), ..Default::default() };
            assert_eq!(input_a11y_label(Field(&labeled)).as_deref(), Some("Email"));
            // A label drawn outside the Field names it explicitly.
            let external = FieldProps {
                accessibility_label: Some("Full Name".into()),
                ..Default::default()
            };
            assert_eq!(input_a11y_label(Field(&external)).as_deref(), Some("Full Name"));
            assert_eq!(input_a11y_label(Field(&FieldProps::default())), None);
        });
    }

    /// The built Field's `text_input` secure flag, evaluated NOW.
    fn input_secure(field: Element) -> bool {
        let children = match classify(field) {
            P::View { children, .. } => children,
            _ => panic!("Field renders a view wrapper"),
        };
        for c in children {
            if let P::TextInput { secure, .. } = classify(c) {
                return secure;
            }
        }
        panic!("Field tree has no text_input node");
    }

    // A live `secure` source must thread to the `text_input` reactively —
    // NOT snapshotted at build — so the mask can toggle at runtime without
    // rebuilding the Field (the password show/hide path). Observable form:
    // flip the signal AFTER the Field
    // is built, then evaluate — a build-time snapshot would still report
    // the old value.
    #[test]
    fn reactive_secure_threads_through_not_flattened() {
        with_test_world(|| {
            theme();
            let visible: Signal<bool> = runtime_core::signal(false);
            let props = FieldProps {
                secure: runtime_core::rx!(!visible.get()).into(),
                ..Default::default()
            };
            let field = Field(&props);
            // Built with secure = !false = true; reveal AFTER build.
            visible.set(true);
            idea_theme::testing::commit();
            assert!(
                !input_secure(field),
                "a reactive `secure` must reach the text_input live, not as a build-time snapshot"
            );
    });
    }

    /// The built Field's `text_input` keyboard hint, evaluated NOW. Walks
    /// the whole tree so it finds the input in the plain and the adorned
    /// (shell-wrapped) layouts alike.
    fn input_keyboard(el: Element) -> Option<KeyboardKind> {
        match classify(el) {
            P::TextInput { keyboard, .. } => Some(keyboard),
            P::View { children, .. } => children.into_iter().find_map(input_keyboard),
            _ => None,
        }
    }

    /// REGRESSION (LumiTask sign-in): `Field` had no return-key prop, so the
    /// key read "return" on a field whose Enter moves to the password or
    /// creates the account. The label must reach the `text_input`, live.
    #[test]
    fn regression_field_forwards_return_key_to_its_input() {
        fn input_return_key(el: Element) -> Option<ReturnKey> {
            match classify(el) {
                P::TextInput { return_key, .. } => Some(return_key),
                P::View { children, .. } => children.into_iter().find_map(input_return_key),
                _ => None,
            }
        }
        with_test_world(|| {
            theme();
            assert_eq!(input_return_key(Field(&FieldProps::default())), Some(ReturnKey::Default));
            let next = FieldProps { return_key: Reactive::Static(ReturnKey::Next), ..Default::default() };
            assert_eq!(input_return_key(Field(&next)), Some(ReturnKey::Next));
            let last: Signal<bool> = runtime_core::signal(false);
            let live = FieldProps {
                return_key: runtime_core::rx!(if last.get() { ReturnKey::Go } else { ReturnKey::Next }).into(),
                ..Default::default()
            };
            let field = Field(&live);
            last.set(true);
            idea_theme::testing::commit();
            assert_eq!(input_return_key(field), Some(ReturnKey::Go), "a live `return_key` reaches the input");
        });
    }

    /// REGRESSION: `Field` had no keyboard prop, so an email field opened
    /// the default soft keyboard on iOS/Android (no `@` / `.com` row) and a
    /// phone field got no digit pad. The kind must reach the `text_input`
    /// in both layouts, and a live kind must thread through un-snapshotted.
    #[test]
    fn regression_field_forwards_keyboard_to_its_input() {
        with_test_world(|| {
            theme();
            assert_eq!(
                input_keyboard(Field(&FieldProps::default())),
                Some(KeyboardKind::Default),
                "no hint by default"
            );
            let email = FieldProps { keyboard: Reactive::Static(KeyboardKind::Email), ..Default::default() };
            assert_eq!(input_keyboard(Field(&email)), Some(KeyboardKind::Email));
            let adorned = FieldProps {
                keyboard: Reactive::Static(KeyboardKind::Phone),
                leading: Adornment::element(|| runtime_core::ui! { view() }),
                ..Default::default()
            };
            assert_eq!(input_keyboard(Field(&adorned)), Some(KeyboardKind::Phone));

            let decimal: Signal<bool> = runtime_core::signal(false);
            let live = FieldProps {
                keyboard: runtime_core::rx!(if decimal.get() {
                    KeyboardKind::Decimal
                } else {
                    KeyboardKind::Number
                }).into(),
                ..Default::default()
            };
            let field = Field(&live);
            decimal.set(true);
            idea_theme::testing::commit();
            assert_eq!(
                input_keyboard(field),
                Some(KeyboardKind::Decimal),
                "a reactive `keyboard` must reach the text_input live, not as a build-time snapshot"
            );
        });
    }

    // A live `size` (or any style-driving prop) must attach the input style
    // as `Reactive` so the field re-styles IN PLACE when it changes — props
    // are routed into the style sink, not snapshotted at build.
    #[test]
    fn reactive_size_drives_reactive_input_style() {
        with_test_world(|| {
            theme();
            let big: Signal<bool> = runtime_core::signal(false);
            let props = FieldProps {
                size: runtime_core::rx!(if big.get() { FieldSize::Lg } else { FieldSize::Sm }).into(),
                ..Default::default()
            };
            assert!(
                input_style_source(Field(&props)).is_reactive(),
                "a reactive `size` must attach a reactive input style (routed to the \
                 style sink, not snapshotted)"
            );
    });
    }

    // Regression: a Field with a LIVE error channel (every typed input —
    // DateInput et al. — routes one in) must not mount an EMPTY help line
    // while the error is `None`. The mounted empty text kept a caption
    // line box plus a slot in the group's gap, so typed inputs sat
    // permanently taller than a plain Field. The help line is a guarded
    // hole now — no text node until the source turns `Some`.
    #[test]
    fn regression_live_error_none_mounts_no_empty_help_line() {
        with_test_world(|| {
            theme();
            let err: Signal<Option<String>> = runtime_core::signal(None);
            let props = FieldProps {
                error: err.into(),
                ..Default::default()
            };
            for c in classify(Field(&props)).children() {
                assert!(
                    !matches!(classify(c), P::Text { .. }),
                    "no help text node may be mounted while the live error is None"
                );
            }
        });
    }

    // The help line now mounts ON DEMAND (first validation error), so its
    // evaluation must premint like any open-on-demand surface — otherwise
    // a `--premint-only` app panics on the first error. (The sheet itself
    // is still constructed/installed by every Field build via
    // `help_style`, so the premint dump sees it.)
    #[test]
    fn help_line_evaluation_premints() {
        with_test_world(|| {
            theme();
            let danger: ToneRef = tones::Danger.into();
            let app = FieldStyles::help().raw("tone", danger.key()).into_style_application();
            assert!(
                app.preminted_class_list().is_some(),
                "the on-demand help line must premint (it constructs on first error)"
            );
        });
    }

    // Regression (user-reported): an ADORNED Field sat visibly taller than
    // a bare one. The `adorned=on` arm zeroes the shell's vertical padding,
    // but axes merge ALPHABETICALLY ("adorned" < "size"), so the size
    // axis's vertical padding re-applied OVER it — in the runtime resolver
    // and as equal-specificity stacked classes in the premint cascade
    // alike. The (adorned, size) compounds re-zero it; compounds resolve
    // after every variant arm, so they win in both worlds.
    #[test]
    fn regression_adorned_shell_drops_size_axis_vertical_padding() {
        with_test_world(|| {
            theme();
            for size in [FieldSize::Sm, FieldSize::Md, FieldSize::Lg] {
                let rules = resolve_style(
                    &FieldStyles::input().set(size).set(FieldAdorned::On).into_style_application(),
                );
                assert_eq!(
                    rules.padding_top,
                    Some(Tokenized::Literal(Length::Px(0.0))),
                    "adorned {size:?} shell must drop the size axis's top padding"
                );
                assert_eq!(
                    rules.padding_bottom,
                    Some(Tokenized::Literal(Length::Px(0.0))),
                    "adorned {size:?} shell must drop the size axis's bottom padding"
                );
            }
        });
    }

    /// CrewForge want_3931c9a5: a number typed in a table cell sat left-aligned
    /// under a right-aligned header. The prop reaches the `text_input`, adorned
    /// or not, and a field that names none states nothing.
    #[test]
    fn regression_field_text_align_reaches_the_input() {
        with_test_world(|| {
            theme();
            let input_align = |props: FieldProps| nested_input_rules(Field(&props)).expect("has an input").text_align;
            assert_eq!(input_align(FieldProps::default()), None);
            assert_eq!(
                input_align(FieldProps { text_align: Reactive::Static(FieldAlign::Right), ..Default::default() }),
                Some(TextAlign::Right)
            );
            assert_eq!(
                input_align(FieldProps {
                    text_align: Reactive::Static(FieldAlign::Center),
                    leading: Adornment::Icon(crate::components::icon::EMPTY_ICON),
                    ..Default::default()
                }),
                Some(TextAlign::Center)
            );
        });
    }

    /// A reactive `text_align` going back to `Natural` hands the backends a style
    /// with no alignment. Not `Left`: natural starts right-to-left text on the
    /// right. Each backend restores its natural alignment from that absence.
    #[test]
    fn text_align_going_back_to_natural_states_nothing() {
        with_test_world(|| {
            theme();
            let align = Rc::new(std::cell::Cell::new(FieldAlign::Right));
            let current = align.clone();
            let props = FieldProps {
                text_align: Reactive::Dynamic(Rc::new(move || current.get())),
                ..Default::default()
            };
            let input = input_style_source(Field(&props));
            assert_eq!(input.resolve().text_align, Some(TextAlign::Right));
            align.set(FieldAlign::Natural);
            assert_eq!(input.resolve().text_align, None);
        });
    }

    /// The resolved style of the `text_input` anywhere in a built Field
    /// (the adorned layout nests it inside the row shell).
    fn nested_input_rules(el: Element) -> Option<runtime_core::StyleRules> {
        match classify(el) {
            P::TextInput { style, .. } => {
                Some((*style.expect("Field's text_input always has a style").resolve()).clone())
            }
            P::View { children, .. } => children.into_iter().find_map(nested_input_rules),
            _ => None,
        }
    }

    // Regression (CrewForge want_f5f5e732): a leading-adorned Field's input
    // got the size axis's horizontal padding (12px at `md`) instead of the
    // 2px shell inset, so the text sat far from the icon. `placement` <
    // `size` alphabetically, so the `size` arm's padding merged OVER the
    // `placement: shell` arm's. The (placement: shell, size) compounds
    // restate the inset; compounds outrank every arm.
    #[test]
    fn regression_adorned_input_keeps_shell_inset_at_every_size() {
        with_test_world(|| {
            theme();
            let inset = Some(Tokenized::Literal(Length::Px(FIELD_BARE_H_PAD)));
            for size in [FieldSize::Sm, FieldSize::Md, FieldSize::Lg] {
                let props = FieldProps {
                    size: Reactive::Static(size),
                    leading: Adornment::Icon(GLYPH_A),
                    ..Default::default()
                };
                let rules = nested_input_rules(Field(&props)).expect("adorned Field has an input");
                assert_eq!(rules.padding_left, inset, "adorned {size:?} input left padding");
                assert_eq!(rules.padding_right, inset, "adorned {size:?} input right padding");
                // The size-derived vertical padding stays: it sets the
                // field's height.
                let plain = resolve_style(&FieldStyles::input().set(size).into_style_application());
                assert_eq!(rules.padding_top, plain.padding_top, "adorned {size:?} keeps vertical padding");
            }
        });
    }

    const GLYPH_A: IconData = IconData {
        view_box: (24, 24),
        paths: &["M0 0h24"],
        fill_rule: runtime_core::FillRule::NonZero,
        filled: false,
    };
    const GLYPH_B: IconData = IconData {
        view_box: (24, 24),
        paths: &["M0 0v24", "M0 24h24"],
        fill_rule: runtime_core::FillRule::NonZero,
        filled: false,
    };

    // `Adornment::Group` flattens its members as ORDERED siblings in the
    // shell row — DateInput's clearable ✕ + calendar pair relies on this.
    #[test]
    fn trailing_group_adornment_renders_members_as_row_siblings() {
        with_test_world(|| {
            theme();
            let props = FieldProps {
                trailing: Adornment::Group(vec![
                    Adornment::button(GLYPH_A, || {}),
                    Adornment::button(GLYPH_B, || {}),
                ]),
                ..Default::default()
            };
            let mut group = classify(Field(&props)).children();
            let shell = classify(group.remove(0)).children();
            let paths: Vec<_> = shell
                .into_iter()
                .map(|c| match classify(c) {
                    P::TextInput { .. } => "input".to_string(),
                    P::Pressable { children, .. } => {
                        match classify(children.into_iter().next().unwrap()) {
                            P::Icon { data, .. } => format!("icon:{}", data.paths.len()),
                            _ => panic!("Button adornment wraps an icon"),
                        }
                    }
                    _ => panic!("unexpected shell child"),
                })
                .collect();
            assert_eq!(
                paths,
                vec!["input", "icon:1", "icon:2"],
                "group members render in order after the input"
            );
        });
    }

    // An empty group is NO adornment: the Field must keep the plain
    // (shell-less) input path.
    #[test]
    fn empty_group_adornment_keeps_the_plain_input_path() {
        with_test_world(|| {
            theme();
            let props = FieldProps {
                trailing: Adornment::Group(Vec::new()),
                ..Default::default()
            };
            let mut group = classify(Field(&props)).children();
            assert!(
                matches!(classify(group.remove(0)), P::TextInput { .. }),
                "an empty group must not create the adorned shell"
            );
        });
    }

    // Since the D9 focus-ring fix, a non-adorned Field's input style is
    // ALWAYS a reactive closure (it reads a `focused` signal to overlay the
    // theme focus ring — the sheet's `__state_focused` overlay doesn't
    // repaint a native input's border on macOS). The former all-static fast
    // path is intentionally gone; this test pins the new invariant so it
    // isn't silently regressed back.
    #[test]
    fn non_adorned_input_is_reactive_for_focus_ring() {
        with_test_world(|| {
            theme();
            let props = FieldProps {
                size: Reactive::Static(FieldSize::Lg),
                ..Default::default()
            };
            assert!(
                input_style_source(Field(&props)).is_reactive(),
                "a non-adorned Field input carries a reactive style for the focus ring"
            );
    });
    }


    fn reset_styles() {
        runtime_core::component_styles::__reset::<FieldStyles>();
    }

    /// An app-defined appearance: `FieldAppearance::define("pill")` plus a
    /// restyle arm on the input slot gives it a look; the field draws it, the
    /// restyled input still premints, and an UNSTYLED app value warns.
    #[test]
    fn custom_appearance_draws_through_a_restyle_arm_and_premints() {
        const PILL: FieldAppearance = FieldAppearance::define("pill");
        with_test_world(|| {
            reset_styles();
            theme();
            FieldStyles::restyle(|s| {
                s.input().arm(PILL, |t| StyleRules {
                    border_top_left_radius: Some(t.radius.pill()),
                    background: Some(t.color.surface_alt()),
                    ..Default::default()
                });
            });
            let props = FieldProps { variant: Reactive::Static(PILL), ..Default::default() };
            let rules = resolve_input_style(Field(&props));
            assert_eq!(rules.border_top_left_radius.as_ref().and_then(|r| r.name()), Some("radius-pill"));
            assert_eq!(rules.background.as_ref().and_then(|c| c.name()), Some("color-surface-alt"));
            let app = FieldStyles::input().set(PILL).into_style_application();
            let classes = app.preminted_class_list().expect("the restyled input premints");
            assert!(classes.contains("-appearance-pill"), "{classes}");
            reset_styles();
        });
    }

    /// A restyle of the input's base reaches every field app-wide, and the
    /// `styles` prop overrides one field on top of it.
    #[test]
    fn restyle_reaches_every_field_and_styles_prop_wins() {
        with_test_world(|| {
            reset_styles();
            theme();
            FieldStyles::restyle(|s| {
                s.input().base(|t| StyleRules { border_top_left_radius: Some(t.radius.lg()), ..Default::default() });
                s.label().base(|t| StyleRules { color: Some(t.color.text_muted()), ..Default::default() });
            });
            let rules = resolve_input_style(Field(&FieldProps::default()));
            assert_eq!(rules.border_top_left_radius.as_ref().and_then(|r| r.name()), Some("radius-lg"));
            let one = FieldProps {
                styles: FieldSlotStyles::default()
                    .input(StyleRules { border_top_left_radius: Some(Length::Px(0.0).into()), ..Default::default() }),
                ..Default::default()
            };
            let rules = resolve_input_style(Field(&one));
            assert_eq!(rules.border_top_left_radius, Some(Tokenized::Literal(Length::Px(0.0))));
            reset_styles();
        });
    }

    /// A tone the app registers reaches the Field's border with no
    /// per-component wiring — registered before OR after the restyle and
    /// the theme install.
    #[test]
    fn a_registered_app_tone_paints_the_field_border() {
        idea_theme::tone! {
            Brand using self, theme {
                key = "brand_field_test",
                fill_bg = theme.colors().text.clone(),
                fill_fg = theme.colors().background.clone(),
                soft_bg = theme.colors().surface_alt.clone(),
                soft_fg = theme.colors().text.clone(),
                stroke_color = idea_theme::color_token!("brand-field-stroke", "#ff00aa"),
                stroke_fg = theme.colors().text.clone(),
                ghost_fg = theme.colors().text.clone(),
                disabled = theme.colors().text_muted.clone(),
                focus_ring = theme.colors().focus_ring.clone(),
            }
        }
        with_test_world(|| {
            reset_styles();
            theme();
            let _ = resolve_input_style(Field(&FieldProps::default()));
            crate::register_tone(Brand);
            let props = FieldProps { tone: Reactive::Static(Some(Brand.into())), ..Default::default() };
            let rules = resolve_input_style(Field(&props));
            assert_eq!(rules.border_left_color.as_ref().and_then(|c| c.name()), Some("brand-field-stroke"));
            reset_styles();
        });
    }
}
