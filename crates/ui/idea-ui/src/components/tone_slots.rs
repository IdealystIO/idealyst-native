//! Shared building blocks for idea-ui's tone-aware component styles.
//!
//! A tone-aware component (Button, Tag, Alert, …) declares `tone`
//! and `variant` axes on its slots and draws one compound per `(tone,
//! variant)` pair. These helpers are the `extend`-hook halves every one of
//! them shares — the surface fill, the text foreground — plus the prop →
//! axis plumbing for the shared `tone` palette.

use std::rc::Rc;

use runtime_core::component_styles::ComponentStyles;
use runtime_core::{
    icon, pressable, resolve_style, AxisValues, Color, Element, IconData, IntoElement, Reactive, LiveValue, SlotRestyle, SlotStyle,
    StyleRules, Tokenized,
};

use idea_theme::extensible::{tone_variant_arms, with_idea_theme, ResolutionCtx, ToneRef};

use crate::components::field::Adornment;
use crate::modifiers::variant;

/// Build a pill's (`Tag`, `Chip`) `leading` adornment: empty for `None` / an
/// empty group, one element per leaf otherwise. `Icon` and `Button` glyphs draw
/// `icon_slot`, which carries the pill's foreground; `Element` is the author's
/// own tree and is left as built.
pub(crate) fn pill_adornment<S: ComponentStyles + 'static>(
    adornment: &Adornment,
    icon_slot: &Rc<dyn Fn() -> SlotStyle<S>>,
    button_slot: &Rc<dyn Fn() -> SlotStyle<S>>,
) -> Vec<Element> {
    match adornment {
        Adornment::None => Vec::new(),
        Adornment::Element(build) => vec![build()],
        Adornment::Icon(data) => vec![pill_icon(data.clone(), icon_slot)],
        Adornment::Button { icon: data, label, on_press } => {
            let on_press = on_press.clone();
            // The pressable's recognizer consumes the tap, so pressing it does
            // not also select a pressable pill around it.
            let button = pressable(vec![pill_icon(data.clone(), icon_slot)], move || on_press()).with_style(button_slot());
            let button = match label {
                Some(name) => button.a11y_label(name.clone()),
                None => button,
            };
            vec![button.into_element()]
        }
        Adornment::Group(items) => items.iter().flat_map(|a| pill_adornment(a, icon_slot, button_slot)).collect(),
    }
}

/// One icon tinted with `slot`'s foreground. A preminted slot's class carries
/// the `color`, and the SVG inherits it as `currentColor` (under
/// `--premint-only` a resolve here would panic). Elsewhere native icons inherit
/// nothing, so the color is resolved inside the setter's closure: a live axis
/// (a `Chip` flipping `selected`, a reactive `tone`) retints in place.
pub(crate) fn pill_icon<S: ComponentStyles + 'static>(data: IconData, slot: &Rc<dyn Fn() -> SlotStyle<S>>) -> Element {
    tinted_icon(icon(data), slot)
}

/// [`pill_icon`] for an already-built icon — one whose `data` is live.
pub(crate) fn tinted_icon<S: ComponentStyles + 'static>(
    el: runtime_core::GlueIcon,
    slot: &Rc<dyn Fn() -> SlotStyle<S>>,
) -> Element {
    let el = el.with_style(slot());
    if slot().into_style_application().attaches_preminted() {
        return el.into_element();
    }
    let slot = slot.clone();
    el.color(move || {
        resolve_style(&slot().into_style_application())
            .color
            .clone()
            .map(|c| c.resolve())
            .unwrap_or_else(|| Color("currentColor".into()))
    })
    .into_element()
}

/// One compound per `(tone, built-in variant)` carrying the variant
/// recipe's full surface (fill, border, foreground).
pub(crate) fn surface_arms<S: ComponentStyles>(s: &mut SlotRestyle<'_, S>, tones: &[ToneRef]) {
    for (key, recipe) in variant::builtin_recipes() {
        tone_variant_arms(s, tones, key, recipe);
    }
}

/// [`surface_arms`] with a 1px border on every variant, for a static surface
/// (Tag, Alert) shown beside its siblings in other variants. Outlined keeps
/// its stroke; Filled strokes in its own fill, Soft in the tone's border
/// color (a soft tint alone barely separates from a white page), Ghost in
/// transparent. The border is part of the box, so without it on every arm a
/// Filled pill sits 2px shorter than an Outlined one in the same row.
pub(crate) fn bordered_surface_arms<S: ComponentStyles>(s: &mut SlotRestyle<'_, S>, tones: &[ToneRef]) {
    for (key, recipe) in variant::builtin_recipes() {
        with_idea_theme(|theme| {
            for tone in tones {
                let ctx = ResolutionCtx { theme, tone: &*tone.0 };
                let mut rules = recipe.render(&ctx);
                let stroke = match key {
                    "outlined" => None,
                    "filled" => Some(tone.fill_bg(theme)),
                    "soft" => Some(tone.stroke_color(theme)),
                    _ => Some(Tokenized::Literal(Color("transparent".into()))),
                };
                if let Some(color) = stroke {
                    rules = rules.merge(&hairline_border(color));
                }
                s.raw_compound(&[("tone", tone.key()), ("variant", key)], rules);
            }
        });
    }
}

/// A 1px border on all four sides in `color`.
fn hairline_border(color: Tokenized<Color>) -> StyleRules {
    let w = Tokenized::Literal(1.0);
    StyleRules {
        border_top_width: Some(w.clone()),
        border_right_width: Some(w.clone()),
        border_bottom_width: Some(w.clone()),
        border_left_width: Some(w),
        border_top_color: Some(color.clone()),
        border_right_color: Some(color.clone()),
        border_bottom_color: Some(color.clone()),
        border_left_color: Some(color),
        ..Default::default()
    }
}

/// One compound per `(tone, built-in variant)` carrying ONLY the recipe's
/// foreground `color` — for a text node inside a tone-aware surface.
/// Native text (`UILabel` / `TextView` / `NSTextField`) inherits nothing
/// from its container — only web's cascade does — so a label carries the
/// fill's foreground on its own node, as enumerated arms that premint.
pub(crate) fn foreground_arms<S: ComponentStyles>(s: &mut SlotRestyle<'_, S>, tones: &[ToneRef]) {
    for (key, recipe) in variant::builtin_recipes() {
        foreground_compounds(s, tones, key, recipe);
    }
}

/// One compound per `(tone, variant_key)` carrying ONLY `recipe`'s
/// foreground `color` — [`foreground_arms`] for a single variant value (an
/// app value added through a component's `tone_variant` restyle helper).
pub(crate) fn foreground_compounds<S: ComponentStyles>(
    s: &mut SlotRestyle<'_, S>,
    tones: &[ToneRef],
    variant_key: &str,
    recipe: &dyn idea_theme::extensible::Variant,
) {
    with_idea_theme(|theme| {
        for tone in tones {
            let ctx = ResolutionCtx { theme, tone: &*tone.0 };
            let color = recipe.render(&ctx).color;
            s.raw_compound(&[("tone", tone.key()), ("variant", variant_key)], StyleRules { color, ..Default::default() });
        }
    });
}

/// The themed focus ring a focusable tone-aware control draws: a border of
/// `width` in the theme's focus-ring color. The web `:focus` rule kills
/// the browser outline and macOS suppresses its native ring, so this is
/// the sole indicator.
pub(crate) fn focus_ring(width: f32) -> StyleRules {
    with_idea_theme(|theme| {
        use idea_theme::theme::IdeaTheme;
        let ring = theme.colors().focus_ring.clone();
        let w = Tokenized::Literal(width);
        StyleRules {
            border_top_width: Some(w.clone()),
            border_right_width: Some(w.clone()),
            border_bottom_width: Some(w.clone()),
            border_left_width: Some(w),
            border_top_color: Some(ring.clone()),
            border_right_color: Some(ring.clone()),
            border_bottom_color: Some(ring.clone()),
            border_left_color: Some(ring),
            ..Default::default()
        }
    })
}

/// Select the `tone` axis from a tone prop: a constant for a static tone,
/// a live read for a reactive one.
pub(crate) fn with_tone<S: ComponentStyles>(values: AxisValues<S>, tone: &Reactive<ToneRef>) -> AxisValues<S> {
    match tone.live() {
        LiveValue::Static(t) => values.raw("tone", t.key()),
        live => values.raw_with("tone", move || live.get().key()),
    }
}

/// One compound per `(tone, built-in variant)` plus the `extra` legs,
/// carrying `f(ctx, recipe)` — a projection of the recipe (just its
/// background, a stroke in the tone's accent, …) for a part of a control
/// that shows only in one state (`("checked", "on")`).
///
/// A compound merges after every single-axis arm and every state, in the
/// live engine and in build-time CSS (where it outranks them on
/// specificity), so a slot whose state overlay must win over such a fill
/// — a focus ring over a checked box — adds that overlay as a compound
/// with MORE legs too: [`focus_ring_compounds`].
pub(crate) fn recipe_compounds<S: ComponentStyles>(
    s: &mut SlotRestyle<'_, S>,
    tones: &[ToneRef],
    extra: &[(&str, &str)],
    f: impl Fn(&ResolutionCtx, &dyn idea_theme::extensible::Variant) -> StyleRules,
) {
    for (key, recipe) in variant::builtin_recipes() {
        with_idea_theme(|theme| {
            for tone in tones {
                let ctx = ResolutionCtx { theme, tone: &*tone.0 };
                let mut legs: Vec<(&str, &str)> = vec![("tone", tone.key()), ("variant", key)];
                legs.extend_from_slice(extra);
                s.raw_compound(&legs, f(&ctx, recipe));
            }
        });
    }
}

/// The focus ring as compounds one leg longer than [`recipe_compounds`]'s
/// fills with the same `extra` legs, so it wins over them; plus the plain
/// state overlay for when no fill compound applies.
pub(crate) fn focus_ring_compounds<S: ComponentStyles>(
    s: &mut SlotRestyle<'_, S>,
    tones: &[ToneRef],
    extra: &[(&str, &str)],
    width: f32,
) {
    s.state(runtime_core::StateBits::FOCUSED, |_| focus_ring(width));
    let mut legs: Vec<(&str, &str)> = extra.to_vec();
    legs.push(("__state_focused", "on"));
    recipe_compounds(s, tones, &legs, |_, _| focus_ring(width));
}
