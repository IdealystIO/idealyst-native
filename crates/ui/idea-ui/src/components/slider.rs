//! `Slider` — a horizontal, draggable value track.
//!
//! A muted rail with a tone-colored fill from the left edge to a round thumb;
//! dragging anywhere on the track sets the value. Controlled: the host owns a
//! `Signal<f32>` and updates it in `on_change`.
//!
//! ```ignore
//! let volume = signal(0.5_f32);
//! ui! {
//!     Slider(
//!         value = volume,
//!         on_change = move |v: f32| volume.set(v),
//!         tone = tone::Primary,
//!     )
//! }
//! ```
//!
//! `thumb_icon` puts a glyph inside the thumb, tinted with the variant
//! foreground (the color a Button label takes on the same tone/variant). An
//! icon thumb is larger than the plain one so the glyph stays legible.
//!
//! Styling is [`SliderStyles`]: `container` (the drag box), `track` (the
//! muted rail), `fill`, `thumb`, `thumb_icon`, `row` (the icons-flanked
//! layout) and `side_icon`.
//!
//! ## Keyboard and assistive tech
//!
//! The drag container is the control a screen reader announces: role
//! `Slider`, a label that carries the value (`accessibility_label` names
//! it, `value_text` words the value, else the installed labels' percent of
//! the range) and two step actions, named by the installed labels'
//! `increase` / `decrease` (no backend passes custom actions on to the
//! platform yet, so they reach no screen reader today). It is a focus stop: the arrow keys step by
//! `step` (1% of the range when continuous; right and up increase),
//! Page Up / Page Down move a tenth of the range, and Home / End go to the
//! ends. Every move lands on the `step` grid and reports through
//! `on_change`, like a drag. While focused, the thumb wears the theme's
//! focus ring.
//!
//! ## Drag stability
//!
//! The drag math is `value = x / width`, so the track needs a **known, fixed
//! width** — hence the `width` prop (px, default 184). A percentage/fill width
//! would leave the divisor unknown inside the touch handler. Equally important:
//! the *host* must not re-key or rebuild the Slider mid-drag (e.g. a `when()`
//! keyed on the value being dragged) — that destroys the pointer-capturing view
//! and the drag stalls after the first move. Only the fill/thumb style layers
//! patch as the value changes; the element identity stays stable.

use std::rc::Rc;

use runtime_core::accessibility::{AccessibilityAction, AccessibilityProps, Role};
use runtime_core::primitives::key::{KeyEvent, KeyOutcome};
use runtime_core::{
    component, component_styles, derived, icon, ui, AlignItems, Cursor, Element, FlexDirection, IconData, IdealystSchema,
    IntoElement, JustifyContent, Length, Overflow, Position, Reactive, SlotRestyle, SlotStyle, StyleRules,
    Tokenized, TouchPhase, TouchResponse,
};

use idea_theme::extensible::{semantic_tones, ToneRef};

use crate::components::tone_slots::{recipe_compounds, with_tone};
use crate::components::ControlSize;
use crate::modifiers::{marker_into_axis, variant};
use crate::theme::IdeaThemeRef;
use idea_theme::tokens;

component_styles! {
    /// The styled sections of [`Slider`].
    pub Slider<IdeaThemeRef> {
        /// The fill and thumb treatment — a tone-aware recipe per value.
        axis variant { #[default] filled, soft, outlined, ghost }

        /// The fixed-width drag box (track + thumb). Its per-instance width
        /// and the thumb-sized height ride the inline layer.
        slot container {
            base(_t) {
                position: Position::Relative,
                flex_direction: FlexDirection::Column,
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Stretch,
            }
            /// The disabled look.
            variant dimmed {
                #[default]
                off(_t) { cursor: Cursor::Pointer }
                on(_t) {
                    cursor: Cursor::Default,
                    opacity: 0.45,
                }
            }
            // The container is the focus stop, but its ring is the thumb's
            // (`focus_ring` below). Declaring a focused layer marks the focus
            // indication as the component's own, so web drops the
            // browser's outline around the whole box.
            state focused(_t) {}
        }

        /// The muted rail.
        slot track {
            base(t) {
                position: Position::Relative,
                background: t.color.border(),
                width: Length::pct(100.0),
                overflow: Overflow::Hidden,
                border_radius: t.radius.pill(),
            }
            /// Rail thickness.
            variant size {
                sm(_t) { height: 3.0 }
                #[default]
                md(_t) { height: 4.0 }
                lg(_t) { height: 6.0 }
            }
        }

        /// The tone bar from the left edge to the thumb; its width is the
        /// value (inline).
        slot fill {
            extend(tone_backgrounds)
            base(t) {
                position: Position::Absolute,
                left: 0.0,
                top: 0.0,
                height: Length::pct(100.0),
                border_radius: t.radius.pill(),
            }
            transitions {
                background: 120ms EaseOut,
            }
        }

        /// The round handle; `left` (the value position) rides the inline
        /// layer.
        slot thumb {
            extend(tone_backgrounds)
            base(t) {
                position: Position::Absolute,
                top: 0.0,
                align_items: AlignItems::Center,
                justify_content: JustifyContent::Center,
                border_radius: t.radius.pill(),
                shadow: runtime_core::Shadow {
                    x: 0.0,
                    y: 1.0,
                    blur: 4.0,
                    color: runtime_core::Color("rgba(0,0,0,0.25)".into()).into(),
                },
            }
            /// Diameter. An icon thumb is larger (inline) so its glyph stays
            /// legible.
            variant size {
                sm(_t) { width: 12.0, height: 12.0 }
                #[default]
                md(_t) { width: 16.0, height: 16.0 }
                lg(_t) { width: 20.0, height: 20.0 }
            }
            /// The keyboard focus ring, on while the drag container holds
            /// focus.
            variant focus_ring {
                #[default]
                off(_t) {}
                on(t) {
                    border_width: 2.0,
                    border_color: t.color.focus_ring(),
                }
            }
        }

        /// The glyph inside the thumb, in the variant's foreground (what a
        /// Button label takes on the same tone/variant).
        slot thumb_icon {
            extend(tone_foregrounds)
            base(_t) { flex_shrink: 0.0 }
            variant size {
                sm(_t) { width: 12.0, height: 12.0 }
                #[default]
                md(_t) { width: 14.0, height: 14.0 }
                lg(_t) { width: 16.0, height: 16.0 }
            }
        }

        /// Leading icon, slider, trailing icon.
        slot row {
            base(t) {
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                gap: t.spacing.sm(),
            }
        }

        /// A leading / trailing icon (outside the drag area, so it can't
        /// perturb the `x / width` drag math).
        slot side_icon {
            base(_t) {
                width: 16.0,
                height: 16.0,
                flex_shrink: 0.0,
            }
        }
    }
}

fn tone_backgrounds(s: &mut SlotRestyle<'_, SliderStyles>) {
    recipe_compounds(s, &semantic_tones(), &[], |ctx, recipe| StyleRules {
        background: recipe.render(ctx).background,
        ..Default::default()
    });
}

fn tone_foregrounds(s: &mut SlotRestyle<'_, SliderStyles>) {
    recipe_compounds(s, &semantic_tones(), &[], |ctx, recipe| StyleRules {
        color: recipe.render(ctx).color,
        ..Default::default()
    });
}

marker_into_axis!(SliderVariant {
    variant::Filled => Filled,
    variant::Soft => Soft,
    variant::Outlined => Outlined,
    variant::Ghost => Ghost,
});

/// The control-wide size scale converts into Slider's own size axis.
impl From<ControlSize> for SliderSize {
    fn from(s: ControlSize) -> Self {
        SliderSize::define(s.as_variant_str())
    }
}

impl From<ControlSize> for Reactive<SliderSize> {
    fn from(s: ControlSize) -> Self {
        Reactive::Static(s.into())
    }
}

/// Thumb diameter (px) per size — the `thumb` slot's size arm, or the
/// larger icon-thumb diameter. Used to offset the thumb's `left` so its
/// *center* tracks the value, and as the container height. An app-defined
/// size takes `md`'s.
fn thumb_diameter(size: SliderSize, has_icon: bool) -> f32 {
    match (size, has_icon) {
        (SliderSize::Sm, false) => 12.0,
        (SliderSize::Lg, false) => 20.0,
        (_, false) => 16.0,
        (SliderSize::Sm, true) => 20.0,
        (SliderSize::Lg, true) => 28.0,
        (_, true) => 24.0,
    }
}

/// Normalized `0..1` position of `v` within `[min, max]`.
fn norm_pos(v: f32, min: f32, max: f32) -> f32 {
    if max <= min {
        0.0
    } else {
        runtime_core::num::clamp_f32((v - min) / (max - min), 0.0, 1.0)
    }
}

/// A continuous slider's arrow-key step: a hundredth of its range.
const CONTINUOUS_STEPS_PER_RANGE: f32 = 100.0;

/// Page Up / Page Down move a tenth of the range, in whole steps.
const PAGES_PER_RANGE: f32 = 10.0;

/// How far short of a whole number of steps a range may fall and still
/// reach its last step. `f32` division misses whole numbers by a few
/// units in the last place (`0.3 / 0.1` is `2.9999998`).
const STEP_COUNT_SLACK: f32 = 1e-4;

/// `v` on the slider's value grid: the nearest `min + n*step` that is
/// not past `max` (any value in `[min, max]` when `step` is `0`). The
/// last grid value can fall short of `max` when `step` doesn't divide the
/// range, as with an HTML range input.
fn snap(v: f32, min: f32, max: f32, step: f32) -> f32 {
    if max <= min {
        return min;
    }
    if step <= 0.0 {
        return runtime_core::num::clamp_f32(v, min, max);
    }
    let last = ((max - min) / step + STEP_COUNT_SLACK).floor();
    min + runtime_core::num::clamp_f32(((v - min) / step).round(), 0.0, last) * step
}

/// One arrow-key or assistive-tech step: `step`, or a hundredth of the
/// range for a continuous slider.
fn unit_step(min: f32, max: f32, step: f32) -> f32 {
    if step > 0.0 {
        step
    } else {
        (max - min) / CONTINUOUS_STEPS_PER_RANGE
    }
}

/// The value one step from `current`: up for a positive `dir`, down for
/// a negative one. From a value off the grid it lands on the next grid
/// value that way, so a step always moves unless it is at an end.
fn stepped(current: f32, dir: f32, min: f32, max: f32, step: f32) -> f32 {
    snap(current + dir.signum() * unit_step(min, max, step), min, max, step)
}

/// Where a key press moves the value from `current`, or `None` for a key
/// the slider leaves to the app. The arrows step (right and up increase),
/// Page Up / Page Down move a tenth of the range, Home / End go to the
/// ends. A key held with Ctrl, Alt or Cmd is a shortcut, never a step.
fn key_target(ev: &KeyEvent, current: f32, min: f32, max: f32, step: f32) -> Option<f32> {
    if ev.ctrl || ev.alt || ev.meta || max <= min {
        return None;
    }
    let unit = unit_step(min, max, step);
    let page = unit * ((max - min) / PAGES_PER_RANGE / unit).round().max(1.0);
    let to = match ev.key.as_str() {
        "ArrowRight" | "ArrowUp" => current + unit,
        "ArrowLeft" | "ArrowDown" => current - unit,
        "PageUp" => current + page,
        "PageDown" => current - page,
        "Home" => min,
        "End" => max,
        _ => return None,
    };
    Some(snap(to, min, max, step))
}

// Reactive-by-default: `#[props]` wraps each scalar-DATA field `T` →
// `Reactive<T>` (tone/variant/size/disabled + min/max/step/width + the icon
// slots). `value` is already `Reactive<f32>` (auto-skipped), `on_change` is a
// handler. NOTE min/max/step/width/size feed the DRAG MATH + the fixed
// container dims (the divisor `x / width` must stay stable — see the module
// docs); those are read once at build and not re-tracked. tone/variant/size
// re-style the fill/track/thumb in place; `disabled`'s DIM rides the reactive
// container style, and its press-BLOCK is read live in `on_touch` (per touch),
// so a live `disabled` blocks and unblocks in place.
#[runtime_core::props(styles = SliderStyles)]
#[derive(IdealystSchema)]
pub struct SliderProps {
    /// The current value. `Reactive<f32>` — a `Signal<f32>` the host owns, a
    /// static literal, or a model-derived `rx!(...)` getter (so the Slider works
    /// when the value lives in a document/model, read through a closure, not just
    /// a standalone signal). The host applies edits in `on_change`.
    #[prop(example = 0.4)]
    pub value: Reactive<f32>,
    /// Fires with the new value while the user drags.
    pub on_change: Rc<dyn Fn(f32)>,
    /// Lower bound. Default `0.0`.
    pub min: f32,
    /// Upper bound. Default `1.0`.
    pub max: f32,
    /// Snap increment. `0.0` (default) is continuous; `> 0` snaps the value to
    /// the nearest `min + n*step` that is not past `max`. Also the arrow
    /// keys' step (a hundredth of the range when continuous).
    pub step: f32,
    /// Track width in px. Default `184.0`. A fixed width keeps the drag math
    /// (`x / width`) stable — see the module docs.
    pub width: f32,
    /// Semantic palette for the fill + thumb. Default Primary.
    pub tone: ToneRef,
    /// Surface skeleton for the fill + thumb (or an app value). Default
    /// Filled.
    pub variant: SliderVariant,
    /// Rail thickness + thumb size (a `ControlSize` converts). Default Md.
    pub size: SliderSize,
    /// When `true`, blocks dragging and dims the control. Default `false`.
    /// A live value (`Signal` / `rx!`) blocks and unblocks in place.
    pub disabled: bool,
    /// Optional icon to the LEFT of the track (e.g. a "min"/volume-low glyph).
    /// Tinted muted. Sits outside the drag area so it can't perturb the
    /// `x / width` drag math.
    pub leading_icon: Option<IconData>,
    /// Optional icon to the RIGHT of the track (e.g. a "max"/volume-high glyph).
    pub trailing_icon: Option<IconData>,
    /// Optional icon INSIDE the thumb, tinted with the variant foreground.
    /// The thumb grows to hold it (Sm 20 / Md 24 / Lg 28 px). Whether a thumb
    /// icon is present is read once at build; a live value swaps the glyph in
    /// place.
    pub thumb_icon: Option<IconData>,
    /// Optional robot/E2E test id, forwarded to the drag container (the
    /// view that owns the touch handler — what a robot `click`/`drag`
    /// drives), not the icon row around it. Inert outside a robot build.
    pub test_id: Option<&'static str>,
    /// The slider's accessible name, which a screen reader announces
    /// before the value ("Volume, 40%") and the robot finds it by. A slider
    /// has no visible label of its own, so name it here when the words
    /// beside it are drawn elsewhere. Snapshot at build, like every a11y
    /// name here.
    #[prop(static)]
    pub accessibility_label: Option<String>,
    /// Words the value for assistive tech ("3 stars", "$40"). Without it the
    /// value is the installed labels' `slider_percent` of where it sits in
    /// the range ("40%").
    pub value_text: Option<Rc<dyn Fn(f32) -> String>>,
}

impl Default for SliderProps {
    fn default() -> Self {
        Self {
            value: Reactive::Static(0.0),
            on_change: Rc::new(|_| {}),
            min: Reactive::Static(0.0),
            max: Reactive::Static(1.0),
            step: Reactive::Static(0.0),
            width: Reactive::Static(184.0),
            tone: Reactive::Static(ToneRef::default()),
            variant: Reactive::Static(SliderVariant::default()),
            size: Reactive::Static(SliderSize::default()),
            disabled: Reactive::Static(false),
            leading_icon: Reactive::Static(None),
            trailing_icon: Reactive::Static(None),
            thumb_icon: Reactive::Static(None),
            test_id: None,
            accessibility_label: None,
            value_text: None,
            styles: Default::default(),
        }
    }
}

/// A horizontal draggable value slider — see the module docs.
#[component]
pub fn Slider(props: &SliderProps) -> Element {
    let value = props.value;
    let on_change = props.on_change.clone();
    // STRUCTURAL: the drag divisor (`x / width`) + the fixed container dims
    // must stay stable across renders, so min/max/step/width/size are read
    // once at build (see the module docs / props comment). A live one re-reads
    // only on a parent rebuild, not in place.
    let (min, max, step) = (props.min.get(), props.max.get(), props.step.get());
    let w = props.width.get();
    let size = props.size.get();
    // The press-BLOCK is read per touch, not once at build: a build-time read
    // left a live `disabled` dimming the slider while it still dragged (and a
    // slider mounted disabled undraggable after it was enabled). The DIM
    // rides the reactive container style below.
    let disabled = props.disabled;
    // STRUCTURAL like `size`: presence picks the thumb diameter, which feeds
    // the `left` offset and the container height.
    let has_thumb_icon = props.thumb_icon.get().is_some();
    let dia = thumb_diameter(size, has_thumb_icon);

    let styles = props.styles.clone();
    // Tone, variant and size are read live, so a reactive one re-styles the
    // fill/track/thumb in place; every continuous value (the fill's width,
    // the thumb's `left`, the container's dimensions) rides an inline layer,
    // so all of it premints.
    let values =
        with_tone(SliderStyles::values().set(props.variant).set(props.size), &props.tone);

    // --- fill: width tracks the value% ---
    let fill = {
        let style = SliderStyles::fill()
            .values(&values)
            .inline_with(move || {
                let pct = norm_pos(value.get(), min, max) * 100.0;
                StyleRules { width: Some(Tokenized::Literal(Length::pct(pct))), ..Default::default() }
            })
            .overridden(styles.fill.as_ref());
        runtime_core::view(Vec::new()).with_style(style).into_element()
    };

    // --- track: the muted rail, holding the fill ---
    let track = runtime_core::view(vec![fill])
        .with_style(SliderStyles::track().values(&values).overridden(styles.track.as_ref()))
        .into_element();

    // --- thumb icon: glyph inside the thumb ---
    let thumb_kids = if has_thumb_icon {
        let mut el = icon(props.thumb_icon.get().expect("presence checked above"));
        if !props.thumb_icon.is_static() {
            // Presence is fixed for this build, so the fallback only covers a
            // live slot that turned `None`.
            let slot = props.thumb_icon;
            el = el.data(move || slot.get().unwrap_or(crate::components::button::EMPTY_ICON_DATA));
        }
        let slot = {
            let values = values.clone();
            let styles = styles.clone();
            move || SliderStyles::thumb_icon().values(&values).overridden(styles.thumb_icon.as_ref())
        };
        vec![thumb_icon(el, slot)]
    } else {
        Vec::new()
    };

    // Whether the drag container holds keyboard focus: the thumb wears the
    // ring (`focus_ring`), since a ring around the whole box would sit
    // apart from the handle the keys move.
    let focused = runtime_core::signal(false);

    // --- thumb: round handle, `left` tracks the value (center on the point) ---
    let thumb = {
        let style = SliderStyles::thumb()
            .values(&values)
            .set(derived(move || SliderFocusRing::from(focused.get())))
            .inline_with(move || {
                let left = norm_pos(value.get(), min, max) * w - dia / 2.0;
                // An icon thumb's diameter is not a `size` arm, so it rides
                // the inline layer next to `left`.
                let (width, height) = if has_thumb_icon {
                    (Some(Tokenized::Literal(Length::Px(dia))), Some(Tokenized::Literal(Length::Px(dia))))
                } else {
                    (None, None)
                };
                StyleRules { left: Some(Tokenized::Literal(Length::Px(left))), width, height, ..Default::default() }
            })
            .overridden(styles.thumb.as_ref());
        runtime_core::view(thumb_kids).with_style(style).into_element()
    };

    // --- container: fixed-width relative box with the drag handler. The
    // DIM (cursor + opacity) is the `dimmed` axis read LIVE, so a reactive
    // `disabled` dims in place; the per-instance dimensions (author `width`,
    // size-derived thumb diameter) ride the inline layer. ---
    let container_style = SliderStyles::container()
        .values(&values)
        .set(props.disabled.map(SliderDimmed::from))
        .inline(StyleRules {
            width: Some(Tokenized::Literal(Length::Px(w))),
            height: Some(Tokenized::Literal(Length::Px(dia))),
            ..Default::default()
        })
        .overridden(styles.container.as_ref());

    // --- keyboard and assistive tech. A move is blocked while disabled
    // (read per press, like the drag) and one that lands where the value
    // already is reports nothing. ---
    let labels = crate::labels::ui_labels();
    let spoken = {
        let labels = labels.clone();
        let name = props.accessibility_label.clone();
        let value_text = props.value_text.clone();
        move || {
            let v = value.get();
            let text = match &value_text {
                Some(word) => word(v),
                None => (labels.slider_percent)(norm_pos(v, min, max)),
            };
            match &name {
                Some(name) => (labels.slider_label)(name, &text),
                None => text,
            }
        }
    };
    let step_action = |name: &str, dir: f32| {
        let on_change = on_change.clone();
        AccessibilityAction {
            name: name.to_string(),
            handler: Rc::new(move || {
                if disabled.get() {
                    return;
                }
                let current = value.get();
                let to = stepped(current, dir, min, max, step);
                if to != current {
                    on_change(to);
                }
            }),
        }
    };
    let actions = vec![step_action(&labels.increase, 1.0), step_action(&labels.decrease, -1.0)];
    let keys = {
        let on_change = on_change.clone();
        move |ev: &KeyEvent| {
            if disabled.get() {
                return KeyOutcome::Default;
            }
            let current = value.get();
            let Some(to) = key_target(ev, current, min, max, step) else {
                return KeyOutcome::Default;
            };
            if to != current {
                on_change(to);
            }
            // Handled even at an end: the arrow belongs to the slider, not
            // the page's scroll.
            KeyOutcome::PreventDefault
        }
    };

    let slider = with_test_id!(runtime_core::view(vec![track, thumb]), props.test_id)
        .with_style(container_style)
        // The whole bag first: it replaces what is set before it.
        .accessibility(AccessibilityProps { actions, ..Default::default() })
        .a11y_role(Role::Slider)
        .a11y_label(spoken)
        // A disabled slider leaves the tab order, and one that turns
        // disabled while focused gives focus up.
        .focusable(props.disabled.map(|off| !off))
        .on_focus_change(move |on| focused.set(on))
        .on_key_down(keys)
        .on_touch(move |ev| {
            if disabled.get() {
                return TouchResponse::IGNORED;
            }
            // A non-primary press is not a drag on any platform, and it is
            // `Began`-only by contract — claiming it would both jump the
            // thumb on a right-click and swallow the press an ancestor's
            // context menu is waiting for. Recognizer-backed primitives get
            // this from `Recognizer::drive`; this handler is hand-rolled, so
            // it states the same rule itself.
            if ev.phase == TouchPhase::Began && !runtime_core::pointer_button().is_primary() {
                return TouchResponse::IGNORED;
            }
            if matches!(ev.phase, TouchPhase::Began | TouchPhase::Moved) {
                let t = runtime_core::num::clamp_f32(ev.position.x / w, 0.0, 1.0);
                on_change(snap(min + t * (max - min), min, max, step));
            }
            TouchResponse::CLAIMED
        })
        .into_element();

    // No icons → the bare slider. Otherwise flank the track with muted icons in
    // a row. The icons sit OUTSIDE the drag container, so the `x / width` math
    // (relative to the track) is untouched.
    let mk_icon = |data: IconData| -> Element {
        icon(data)
            .with_style(SliderStyles::side_icon().values(&values).overridden(styles.side_icon.as_ref()))
            .color(|| tokens().color.text_muted().resolve())
            .into_element()
    };
    // The leading/trailing icons drive STRUCTURE (whether the wrapping row
    // and icon nodes exist), so presence is read once at build.
    let leading_icon = props.leading_icon.get();
    let trailing_icon = props.trailing_icon.get();
    if leading_icon.is_none() && trailing_icon.is_none() {
        return slider;
    }
    let row_style = SliderStyles::row().values(&values).overridden(styles.row.as_ref());
    ui! {
        view(style = row_style) {
            if let Some(d) = leading_icon {
                mk_icon(d)
            }
            slider
            if let Some(d) = trailing_icon {
                mk_icon(d)
            }
        }
    }
}

/// Style the thumb's icon. Mirrors Checkbox's `checkmark_icon`: on a
/// premint build the slot is ATTACHED (its class carries the arm's `color`,
/// and the SVG tints via `currentColor`). On a live/native build the arm's
/// color is resolved and stamped — native icons don't inherit color — and
/// re-resolved on a tone/variant/theme change.
fn thumb_icon(el: runtime_core::GlueIcon, slot: impl Fn() -> SlotStyle<SliderStyles> + 'static) -> Element {
    if slot().into_style_application().attaches_preminted() {
        return el.with_style(slot()).into_element();
    }
    let style = slot();
    el.with_style(style)
        .color(move || {
            runtime_core::resolve_style(&slot().into_style_application())
                .color
                .as_ref()
                .map(|c| c.resolve())
                .unwrap_or_else(|| tokens().color.text().resolve())
        })
        .into_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{classify, TStyle, P};
    use idea_theme::testing::with_test_world;
    use runtime_core::primitives::key::{KeyEvent, KeyOutcome};
    use idea_theme::theme::{install_idea_theme, light_theme};
    use runtime_core::FillRule;

    const DOT: IconData = IconData {
        view_box: (24, 24),
        paths: &["M12 12h.01"],
        fill_rule: FillRule::NonZero,
        filled: true,
    };

    fn view_children(el: Element) -> Vec<Element> {
        match classify(el) {
            P::View { children, .. } => children,
            _ => panic!("Slider renders a View"),
        }
    }

    /// The drag container's built prim. `classify` collapses handlers to
    /// a `bool`, which is enough for structure tests but can't exercise a
    /// handler itself.
    fn container(mut el: Element) -> (runtime_vocabulary::prims::ViewPrim, Vec<Element>) {
        use runtime_vocabulary::prims::{PrimCell, ViewPrim};
        // A component root comes wrapped in `Element::Owned`, its scope
        // (the body's signals); keep the scope and look through it.
        while let Element::Owned { element, owned, .. } = el {
            crate::test_support::keep_scope(owned);
            el = *element;
        }
        match el {
            Element::Item { data, children, .. } => {
                (data.downcast_ref::<PrimCell<ViewPrim>>().expect("Slider renders a View").take(), children)
            }
            _ => panic!("Slider renders a View item"),
        }
    }

    /// The drag container's real `on_touch`.
    fn drag_handler(el: Element) -> runtime_core::TouchHandler {
        container(el).0.on_touch.expect("the drag container carries on_touch")
    }

    /// What assistive tech and the keyboard reach on the drag container.
    struct Reach {
        /// The a11y bag as it reads now (a live label at its current text).
        a11y: runtime_core::accessibility::AccessibilityProps,
        /// Whether it is a focus stop now.
        focusable: bool,
        keys: Option<runtime_shared::primitives::key::KeyDownHandler>,
    }

    fn reach(el: Element) -> Reach {
        use runtime_core::__Value as Value;
        let (prim, _) = container(el);
        let mut a11y = prim.a11y;
        let a11y = match a11y.resolve() {
            Some(live) => live.current(),
            None => (*a11y).clone(),
        };
        let focusable = prim
            .focusable
            .map(|v| match *v {
                Value::Const(b) => b,
                Value::Dyn(f) => f(),
            })
            .unwrap_or(false);
        Reach { a11y, focusable, keys: prim.on_key_down }
    }

    /// One key press, then the commit the runtime makes after every event,
    /// so the next press reads the value this one reported.
    fn press(keys: &runtime_shared::primitives::key::KeyDownHandler, key: &str) -> KeyOutcome {
        let outcome = keys(&KeyEvent::new(key));
        idea_theme::testing::commit();
        outcome
    }

    /// The Slider was a bare view with a touch handler: no role, no focus
    /// stop and no keys, so a VoiceOver, TalkBack or keyboard user could
    /// neither find nor move it. Fails against that build: the role is
    /// `None`, the container is not focusable and has no key handler.
    #[test]
    fn regression_slider_is_a_focus_stop_that_arrow_keys_step() {
        with_test_world(|| {
            install_idea_theme(light_theme());
            let value = runtime_core::signal(2.0_f32);
            let seen = Rc::new(std::cell::RefCell::new(Vec::<f32>::new()));
            let el = {
                let seen = seen.clone();
                Slider(&SliderProps {
                    value: Reactive::from(value),
                    on_change: Rc::new(move |v| {
                        seen.borrow_mut().push(v);
                        value.set(v);
                    }),
                    min: Reactive::Static(2.0),
                    max: Reactive::Static(10.0),
                    step: Reactive::Static(2.0),
                    ..Default::default()
                })
            };
            let r = reach(el);
            assert_eq!(r.a11y.role, Some(runtime_core::accessibility::Role::Slider));
            assert!(r.focusable, "the slider is a focus stop");
            let keys = r.keys.expect("the slider answers keys");

            assert_eq!(press(&keys, "ArrowRight"), KeyOutcome::PreventDefault);
            assert_eq!(*seen.borrow(), vec![4.0], "one step up from min");
            press(&keys, "ArrowUp");
            press(&keys, "ArrowLeft");
            press(&keys, "ArrowDown");
            assert_eq!(*seen.borrow(), vec![4.0, 6.0, 4.0, 2.0]);
            press(&keys, "End");
            press(&keys, "Home");
            assert_eq!(seen.borrow()[4..], [10.0, 2.0]);

            seen.borrow_mut().clear();
            assert_eq!(
                press(&keys, "ArrowLeft"),
                KeyOutcome::PreventDefault,
                "at min the arrow still belongs to the slider, not the page"
            );
            assert!(seen.borrow().is_empty(), "and reports no change");
            assert_eq!(press(&keys, "a"), KeyOutcome::Default, "other keys pass through");
            let cmd = KeyEvent { meta: true, ..KeyEvent::new("ArrowRight") };
            assert_eq!(keys(&cmd), KeyOutcome::Default, "a shortcut passes through");
            assert!(seen.borrow().is_empty());
        });
    }

    /// A slider with a recorded `on_change`, over `value`.
    fn recorded(value: runtime_core::Signal<f32>, props: SliderProps) -> (Element, Rc<std::cell::RefCell<Vec<f32>>>) {
        let seen = Rc::new(std::cell::RefCell::new(Vec::new()));
        let log = seen.clone();
        let el = Slider(&SliderProps {
            value: Reactive::from(value),
            on_change: Rc::new(move |v| {
                log.borrow_mut().push(v);
                value.set(v);
            }),
            ..props
        });
        (el, seen)
    }

    /// The label carries the name and the value, follows the value, and
    /// takes the app's wording of it.
    #[test]
    fn slider_label_carries_its_name_and_value() {
        with_test_world(|| {
            install_idea_theme(light_theme());
            let value = runtime_core::signal(0.4_f32);
            let named = SliderProps { accessibility_label: Some("Volume".into()), ..Default::default() };
            let (el, _) = recorded(value, named);
            let (prim, _) = container(el);
            let mut a11y = prim.a11y;
            let live = a11y.resolve().expect("the label is live");
            assert_eq!(live.current().label.as_deref(), Some("Volume, 40%"));
            value.set(0.7);
            idea_theme::testing::commit();
            assert_eq!(live.current().label.as_deref(), Some("Volume, 70%"), "the label follows the value");

            let (el, _) = recorded(runtime_core::signal(0.25), SliderProps::default());
            assert_eq!(reach(el).a11y.label.as_deref(), Some("25%"), "unnamed: the value alone");

            let worded = SliderProps {
                min: Reactive::Static(1.0),
                max: Reactive::Static(5.0),
                step: Reactive::Static(1.0),
                accessibility_label: Some("Rating".into()),
                value_text: Some(Rc::new(|v: f32| format!("{v} stars"))),
                ..Default::default()
            };
            let (el, _) = recorded(runtime_core::signal(3.0), worded);
            assert_eq!(reach(el).a11y.label.as_deref(), Some("Rating, 3 stars"));
        });
    }

    /// Assistive tech steps the slider through its two named actions.
    #[test]
    fn slider_step_actions_move_one_step() {
        with_test_world(|| {
            install_idea_theme(light_theme());
            let value = runtime_core::signal(0.0_f32);
            let props = SliderProps { max: Reactive::Static(10.0), step: Reactive::Static(5.0), ..Default::default() };
            let (el, seen) = recorded(value, props);
            let actions = reach(el).a11y.actions;
            let names: Vec<&str> = actions.iter().map(|a| a.name.as_str()).collect();
            assert_eq!(names, ["Increase", "Decrease"]);
            let run = |i: usize| {
                (actions[i].handler)();
                idea_theme::testing::commit();
            };
            run(1);
            assert!(seen.borrow().is_empty(), "at min, decrease reports nothing");
            run(0);
            run(0);
            run(0);
            assert_eq!(*seen.borrow(), vec![5.0, 10.0], "increase stops at max");
            run(1);
            assert_eq!(seen.borrow().last(), Some(&5.0));
        });
    }

    /// A continuous slider steps a hundredth of its range; Page Up and
    /// Page Down a tenth, in whole steps.
    #[test]
    fn slider_keys_step_a_continuous_range_and_page() {
        with_test_world(|| {
            install_idea_theme(light_theme());
            let value = runtime_core::signal(0.5_f32);
            let (el, seen) = recorded(value, SliderProps::default());
            let keys = reach(el).keys.expect("keys");
            press(&keys, "ArrowRight");
            press(&keys, "PageUp");
            press(&keys, "PageDown");
            press(&keys, "PageDown");
            let got: Vec<f32> = seen.borrow().iter().map(|v| (v * 1000.0).round() / 1000.0).collect();
            assert_eq!(got, vec![0.51, 0.61, 0.51, 0.41]);

            // A step of a quarter: a page is one step, never zero.
            let value = runtime_core::signal(0.0_f32);
            let (el, seen) = recorded(value, SliderProps { step: Reactive::Static(0.25), ..Default::default() });
            let keys = reach(el).keys.expect("keys");
            press(&keys, "PageUp");
            assert_eq!(*seen.borrow(), vec![0.25]);
        });
    }

    /// A step that doesn't divide the range left the drag's far end, and
    /// would have left End and the arrows, at `max`, off the step grid
    /// (step 0.4 over 0..1 reported 1.0). The last value is now the last
    /// grid value, as with an HTML range input. Fails against the old
    /// clamp-after-snap: the drag reports 1.0.
    #[test]
    fn regression_slider_step_never_lands_off_its_grid() {
        with_test_world(|| {
            install_idea_theme(light_theme());
            let value = runtime_core::signal(0.0_f32);
            let props = SliderProps { step: Reactive::Static(0.4), ..Default::default() };
            let (el, seen) = recorded(value, SliderProps { step: Reactive::Static(0.4), ..Default::default() });
            let h = drag_handler(el);
            h(&touch(TouchPhase::Began, 184.0));
            assert_eq!(*seen.borrow(), vec![0.8], "the drag's far end is the last grid value");

            let (el, seen) = recorded(runtime_core::signal(0.0), props);
            let keys = reach(el).keys.expect("keys");
            press(&keys, "End");
            press(&keys, "ArrowRight");
            assert_eq!(*seen.borrow(), vec![0.8], "End lands on the grid and the arrow stays there");
        });
    }

    /// A disabled slider leaves the tab order and ignores keys and
    /// assistive-tech steps; a live `disabled` flips all three in place.
    #[test]
    fn disabled_slider_is_no_focus_stop_and_ignores_steps() {
        with_test_world(|| {
            install_idea_theme(light_theme());
            let locked = runtime_core::signal(true);
            let value = runtime_core::signal(0.5_f32);
            let props = SliderProps { disabled: Reactive::from(locked), ..Default::default() };
            let (el, seen) = recorded(value, props);
            let (prim, _) = container(el);
            let focusable = prim.focusable.expect("the slider declares its focus stop");
            let focusable_now = || match &*focusable {
                runtime_core::__Value::Const(b) => *b,
                runtime_core::__Value::Dyn(f) => f(),
            };
            let keys = prim.on_key_down.expect("keys");
            let increase = prim.a11y.actions[0].handler.clone();
            assert!(!focusable_now(), "disabled: out of the tab order");
            assert_eq!(press(&keys, "ArrowRight"), KeyOutcome::Default);
            increase();
            assert!(seen.borrow().is_empty(), "no step while disabled");

            locked.set(false);
            idea_theme::testing::commit();
            assert!(focusable_now(), "enabled: a focus stop again");
            assert_eq!(press(&keys, "ArrowRight"), KeyOutcome::PreventDefault);
            increase();
            idea_theme::testing::commit();
            assert_eq!(seen.borrow().len(), 2, "keys and actions step again");
        });
    }

    /// The thumb wears the focus ring while the container holds focus,
    /// and the container declares the focus indication its own.
    #[test]
    fn focused_slider_rings_its_thumb() {
        with_test_world(|| {
            install_idea_theme(light_theme());
            let (prim, mut kids) = container(Slider(&SliderProps::default()));
            let container_app = match prim.style {
                Some(runtime_vocabulary::StyleProp::Sheet(app)) => *app,
                Some(runtime_vocabulary::StyleProp::SheetDynamic(f)) => f(),
                _ => panic!("the container is styled by its sheet"),
            };
            assert!(
                container_app.sheet.variant_keys().iter().any(|(axis, _)| axis == "__state_focused"),
                "the container owns its focus indication"
            );
            let thumb_style = match classify(kids.remove(1)) {
                P::View { style: Some(TStyle::AppFn(f)), .. } => f,
                _ => panic!("the thumb is a View styled by a live application"),
            };
            let ring = || {
                let rules = runtime_core::resolve_style(&thumb_style());
                (
                    rules.border_left_color.as_ref().and_then(|c| c.name().map(str::to_string)),
                    rules.border_left_width.as_ref().map(|w| w.resolve()),
                )
            };
            assert_eq!(ring(), (None, None), "no ring before focus");
            let on_focus = prim.on_focus_change.expect("the container hears its own focus");
            on_focus(true);
            idea_theme::testing::commit();
            assert_eq!(ring(), (Some("color-focus-ring".to_string()), Some(2.0)));
            on_focus(false);
            idea_theme::testing::commit();
            assert_eq!(ring(), (None, None), "the ring goes with focus");
        });
    }

    fn touch(phase: TouchPhase, x: f32) -> runtime_core::TouchEvent {
        runtime_core::TouchEvent {
            id: runtime_core::TouchId(1),
            phase,
            position: runtime_core::TouchPoint::new(x, 0.0),
            window_position: runtime_core::TouchPoint::new(x, 0.0),
            timestamp_ns: 0,
            force: None,
        }
    }

    /// A right-click on a slider is not a drag on any platform. Before the
    /// gate this handler claimed the press unconditionally: the thumb
    /// jumped to the cursor AND the press never reached the context-menu
    /// handler above it. Recognizer-backed controls get this from
    /// `Recognizer::drive`; the slider's handler is hand-rolled, so it
    /// carries the same rule and this test pins it.
    #[test]
    fn regression_slider_ignores_secondary_press() {
        with_test_world(|| {
            install_idea_theme(light_theme());
            let changes = Rc::new(std::cell::Cell::new(0u32));
            let h = {
                let changes = changes.clone();
                drag_handler(Slider(&SliderProps {
                    on_change: Rc::new(move |_| changes.set(changes.get() + 1)),
                    ..Default::default()
                }))
            };

            runtime_shared::set_pointer_button(runtime_core::PointerButton::Secondary);
            let r = h(&touch(TouchPhase::Began, 90.0));
            runtime_shared::set_pointer_button(runtime_core::PointerButton::Primary);
            assert!(
                !r.consumed && !r.claim,
                "a secondary press must bubble to an ancestor's context menu"
            );
            assert_eq!(changes.get(), 0, "and must not move the thumb");

            // The primary press right after it still drags.
            let r = h(&touch(TouchPhase::Began, 90.0));
            assert!(r.claim, "a primary press still claims the drag");
            assert_eq!(changes.get(), 1);
        });
    }

    /// A LIVE `disabled` blocks the drag in place. The press-block used to be
    /// read once at build, so `Slider(disabled = rx!(saving))` dimmed while
    /// saving but still dragged (and a slider mounted disabled never became
    /// draggable). Fails against the build-time read: the drag after the
    /// flip still reports a value.
    #[test]
    fn regression_slider_live_disabled_still_drags() {
        with_test_world(|| {
            install_idea_theme(light_theme());
            let locked = runtime_core::signal(false);
            let changes = Rc::new(std::cell::Cell::new(0u32));
            let h = {
                let changes = changes.clone();
                drag_handler(Slider(&SliderProps {
                    on_change: Rc::new(move |_| changes.set(changes.get() + 1)),
                    disabled: Reactive::from(locked),
                    ..Default::default()
                }))
            };
            assert!(h(&touch(TouchPhase::Began, 90.0)).claim, "enabled: drags");
            assert_eq!(changes.get(), 1);

            locked.set(true);
            idea_theme::testing::commit();
            let r = h(&touch(TouchPhase::Began, 40.0));
            assert!(!r.claim && !r.consumed, "disabled: the press is ignored");
            assert_eq!(changes.get(), 1, "and the thumb does not move");

            locked.set(false);
            idea_theme::testing::commit();
            assert!(h(&touch(TouchPhase::Began, 40.0)).claim, "re-enabled: drags again");
            assert_eq!(changes.get(), 2);
        });
    }

    /// The thumb (the container's second child) and its inline layer.
    fn thumb_parts(el: Element) -> (Vec<Element>, Rc<StyleRules>) {
        let thumb = view_children(el).remove(1);
        match classify(thumb) {
            P::View { children, style: Some(TStyle::AppFn(f)), .. } => {
                let inline = f().inline().cloned().expect("thumb carries an inline layer");
                (children, inline)
            }
            _ => panic!("the thumb is a View styled by a live application"),
        }
    }

    // `thumb_icon` mounts an Icon INSIDE the thumb and grows the thumb to the
    // icon-thumb diameter, centered on the value: the inline `left` offset
    // and the container height must use the same diameter or the thumb
    // drifts off the fill's end.
    #[test]
    fn thumb_icon_renders_inside_a_larger_thumb() {
        with_test_world(|| {
            install_idea_theme(light_theme());
            let el = Slider(&SliderProps {
                value: Reactive::Static(0.5),
                thumb_icon: Reactive::Static(Some(DOT)),
                ..Default::default()
            });
            let (kids, inline) = thumb_parts(el);
            assert_eq!(kids.len(), 1, "the thumb holds the icon");
            assert!(matches!(classify(kids.into_iter().next().unwrap()), P::Icon { .. }));
            let px = |v: f32| Some(Tokenized::Literal(Length::Px(v)));
            assert_eq!(inline.width, px(24.0), "Md icon thumb is 24px wide");
            assert_eq!(inline.height, px(24.0));
            assert_eq!(inline.left, px(0.5 * 184.0 - 12.0), "centered on the value");

            // No thumb icon → an empty thumb sized by the sheet's `size` arm.
            let (kids, inline) = thumb_parts(Slider(&SliderProps {
                value: Reactive::Static(0.5),
                ..Default::default()
            }));
            assert!(kids.is_empty());
            assert_eq!(inline.width, None, "plain thumb keeps the sheet's diameter");
            assert_eq!(inline.left, px(0.5 * 184.0 - 8.0));
        });
    }

    // The thumb icon takes the variant FOREGROUND (the glyph sheet's
    // appearance arm), so it reads on the thumb's tone fill. Native icons
    // don't inherit color, so on a live build the tint must be stamped.
    #[cfg(not(idealyst_premint))]
    #[test]
    fn thumb_icon_is_tinted_with_the_variant_foreground() {
        with_test_world(|| {
            install_idea_theme(light_theme());
            let (kids, _) = thumb_parts(Slider(&SliderProps {
                thumb_icon: Reactive::Static(Some(DOT)),
                ..Default::default()
            }));
            let color = match classify(kids.into_iter().next().unwrap()) {
                P::Icon { color, .. } => color.expect("the thumb icon is tinted"),
                _ => panic!("thumb child is an Icon"),
            };
            let expected = runtime_core::resolve_style(
                &SliderStyles::thumb_icon().raw("tone", "primary").set(SliderVariant::Filled).into_style_application(),
            )
            .color
            .as_ref()
            .expect("the appearance arm sets a foreground")
            .resolve();
            assert_eq!(color, expected);
        });
    }

    // Icons flank the track in an OUTER row (leading icon, slider, trailing
    // icon) so they sit outside the drag container — keeping the `x / width`
    // drag math relative to the track intact.
    #[test]
    fn icons_flank_the_track_outside_the_drag_container() {
        with_test_world(|| {
            install_idea_theme(light_theme());
            let kids = view_children(Slider(&SliderProps {
                leading_icon: Reactive::Static(Some(DOT)),
                trailing_icon: Reactive::Static(Some(DOT)),
                ..Default::default()
            }));
            assert_eq!(kids.len(), 3, "leading icon + slider + trailing icon");
            let kinds: Vec<P> = kids.into_iter().map(classify).collect();
            assert!(matches!(kinds[0], P::Icon { .. }), "leading icon");
            assert!(matches!(kinds[2], P::Icon { .. }), "trailing icon");

            // No icons → no wrapping row; the bare slider container (track + thumb).
            let plain = view_children(Slider(&SliderProps::default()));
            assert_eq!(plain.len(), 2, "track + thumb, no icon row");
    });
    }
}
