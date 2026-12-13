//! `Tag` — labelled pill with optional close button, built on the
//! extensible Tone + Variant trait surface.
//!
//! ```ignore
//! use std::rc::Rc;
//! use idea_ui::{tone, variant, Tag};
//!
//! ui! {
//!     Tag(
//!         label = "Rust",
//!         tone = tone::Primary,
//!         variant = variant::Soft,
//!         on_remove = Some(Rc::new(move || remove("Rust"))),
//!     )
//! }
//! ```
//!
//! With no `on_remove` it is a static status label (a count, a state).
//! `size = TagSize::Sm` draws it as a count's pill: caption type, round
//! around a single digit.
//! `leading` puts an
//! [`Adornment`] before the label: `Adornment::Icon(MAP)`, or
//! `Adornment::element(|| ui! { view(style = StatusDot()) })` for a status dot.
//! Styling is [`TagStyles`]: `root` (the pill), `label`, `icon` (a leading
//! icon), `close` (the close button) and `glyph` (its ✕). Every variant
//! draws a 1px border — Soft in the tone's border color, Filled in its own
//! fill — so a soft pill has an edge on a white page and pills of mixed
//! variants line up. The label and the ✕ carry the fill's foreground on their
//! own nodes: native text and icons inherit no color from their container.

use std::rc::Rc;

use runtime_core::{
    component, component_styles, ui, AlignItems, Color, Cursor, Element, FlexDirection, FontScale, FontWeight,
    IdealystSchema, IntoElement, JustifyContent, Length, Reactive, SlotRestyle, TextAlign,
};

use idea_theme::extensible::{categorization_tones, tone, ToneRef};

use crate::components::field::Adornment;
use crate::components::date_input::CLEAR_GLYPH;
use crate::components::tone_slots::{bordered_surface_arms, foreground_arms, pill_adornment, pill_icon, with_tone};
use crate::modifiers::{marker_into_axis, variant};
use crate::theme::IdeaThemeRef;

/// Line height of the label — the pill's height is this plus its 1px
/// border and vertical inset.
const LABEL_LINE_PX: f32 = 18.0;
/// Line height of a `size = Sm` label: the count pill's height, less
/// its 1px border.
const SM_LABEL_LINE_PX: f32 = 16.0;
/// Size of the close button's ✕ glyph.
const CLOSE_GLYPH_PX: f32 = 12.0;

component_styles! {
    /// The styled sections of [`Tag`].
    pub Tag<IdeaThemeRef> {
        /// The surface treatment — a tone-aware recipe per value.
        axis variant { filled, #[default] soft, outlined, ghost }

        /// The pill. Every variant draws a 1px border (see
        /// `bordered_surface_arms`), so Filled, Soft and Outlined pills in
        /// one row are the same height.
        slot root {
            extend(root_surfaces)
            base(t) {
                // Hug by size, not an `align_self`: it stops a flex parent's
                // `align-items: stretch` growing the pill and leaves the parent's
                // alignment in charge of where it goes.
                width: Length::FitContent,
                height: Length::FitContent,
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                gap: t.spacing.xs(),
                border_radius: t.radius.pill(),
                font_weight: FontWeight::SemiBold,
                text_align: TextAlign::Center,
                justify_content: JustifyContent::Center,
            }
            /// The pill's inset and type. The vertical padding is below
            /// the theme's smallest spacing step: the label's line box
            /// sets the pill's height. `sm` is a count's pill: no
            /// vertical inset, and never narrower than it is tall, so a
            /// one-digit number sits in a circle.
            variant size {
                sm(t) {
                    padding_vertical: Length::Px(0.0),
                    padding_horizontal: t.spacing.xs(),
                    min_width: Length::Px(SM_LABEL_LINE_PX + 2.0),
                    font_size: t.typography.caption_size(),
                }
                #[default]
                md(t) {
                    padding_vertical: Length::Px(1.0),
                    padding_horizontal: t.spacing.sm(),
                    font_size: t.typography.body_sm_size(),
                }
            }
        }

        /// The label text, in the fill's foreground. It grows at most 1.5×
        /// with the OS text size: a pill sits beside other text and keeps
        /// growing, slower.
        slot label {
            extend(text_foregrounds)
            base(_t) {
                font_weight: FontWeight::SemiBold,
                letter_spacing: 0.1,
                font_scale: FontScale::Max(1.5),
            }
            variant size {
                sm(t) { font_size: t.typography.caption_size(), line_height: SM_LABEL_LINE_PX }
                #[default]
                md(t) { font_size: t.typography.body_sm_size(), line_height: LABEL_LINE_PX }
            }
        }

        /// A leading [`Adornment::Icon`] / [`Adornment::Button`] glyph: a fixed
        /// square (icons have no intrinsic size) in the fill's foreground.
        slot icon {
            extend(text_foregrounds)
            base(_t) {
                width: 14.0,
                height: 14.0,
                flex_shrink: 0.0,
            }
        }

        /// The close button (and a leading [`Adornment::Button`]): a
        /// label-line-high square with no fill of its own, dimmed until
        /// hovered. It sits flush against the pill's trailing inset.
        slot close {
            base(_t) {
                background: Color("transparent".into()),
                padding: 0.0,
                align_items: AlignItems::Center,
                justify_content: JustifyContent::Center,
                cursor: Cursor::Pointer,
                width: 16.0,
                height: 16.0,
                flex_shrink: 0.0,
                opacity: 0.65,
            }
            state hovered(_t) { opacity: 1.0 }
            transitions {
                opacity: 150ms EaseOut,
            }
        }

        /// The close button's ✕, in the fill's foreground.
        slot glyph {
            extend(text_foregrounds)
            base(_t) {
                width: CLOSE_GLYPH_PX,
                height: CLOSE_GLYPH_PX,
            }
        }
    }
}

fn root_surfaces(s: &mut SlotRestyle<'_, TagStyles>) {
    bordered_surface_arms(s, &categorization_tones());
}

fn text_foregrounds(s: &mut SlotRestyle<'_, TagStyles>) {
    foreground_arms(s, &categorization_tones());
}

marker_into_axis!(TagVariant {
    variant::Filled => Filled,
    variant::Soft => Soft,
    variant::Outlined => Outlined,
    variant::Ghost => Ghost,
});

// Reactive-by-default: `#[props]` wraps `tone`/`variant` → `Reactive<…>`;
// `label` is already reactive and `on_remove` (an `Rc<dyn Fn()>` handler) is
// auto-skipped. Bare markers (`tone = tone::Primary`, `variant =
// variant::Soft`) coerce.
#[runtime_core::props(styles = TagStyles)]
#[derive(IdealystSchema)]
pub struct TagProps {
    /// Tag text. `Reactive<String>` — static or live (signal/`rx!`).
    #[prop(example = "Beta")]
    pub label: Reactive<String>,
    /// Semantic color palette. Default Neutral.
    pub tone: ToneRef,
    /// Surface treatment (Soft, Filled, Outlined, Ghost, or an app value).
    /// Default Soft.
    pub variant: TagVariant,
    /// Size scale (Sm, Md). Default Md. `Sm` is a count's pill: caption
    /// type, no vertical inset, and at least as wide as it is tall, so a
    /// one-digit number is round.
    pub size: TagSize,
    /// Drawn before the label: a status dot (`Adornment::element(|| ui! { … })`)
    /// or an icon (`Adornment::Icon(MAP)`, in the fill's foreground). Default
    /// [`Adornment::None`]. An element-builder, so it stays bare: reactivity
    /// lives inside the built tree.
    #[prop(static)]
    pub leading: Adornment,
    /// When `Some`, a close button renders to the right of the label.
    pub on_remove: Option<Rc<dyn Fn()>>,
    /// Optional robot/E2E test id, forwarded to the tag's interactive
    /// part: the close button when `on_remove` is set (so a robot `click`
    /// removes the tag), the pill itself otherwise. Inert outside a robot
    /// build.
    pub test_id: Option<&'static str>,
}

impl Default for TagProps {
    fn default() -> Self {
        Self {
            label: Reactive::Static(String::new()),
            tone: tone::Neutral.into(),
            variant: Reactive::Static(TagVariant::default()),
            size: Reactive::Static(TagSize::default()),
            leading: Adornment::None,
            on_remove: None,
            test_id: None,
            styles: Default::default(),
        }
    }
}

/// Renders a tone/variant-styled pill containing `label`, with an
/// optional close button (when `on_remove` is set) to its right.
#[component]
pub fn Tag(props: &TagProps) -> Element {
    let label = props.label.clone();
    let styles = props.styles.clone();
    let values = with_tone(TagStyles::values().set(props.variant.clone()).set(props.size.clone()), &props.tone);

    let label_style = TagStyles::label().values(&values).overridden(styles.label.as_ref());
    let label_el: Element = ui! { text(style = label_style) { label } };

    let leading = {
        let icon_values = values.clone();
        let icon_styles = styles.clone();
        let button_values = values.clone();
        let button_styles = styles.clone();
        pill_adornment(
            &props.leading,
            &(Rc::new(move || TagStyles::icon().values(&icon_values).overridden(icon_styles.icon.as_ref())) as Rc<dyn Fn() -> _>),
            &(Rc::new(move || TagStyles::close().values(&button_values).overridden(button_styles.close.as_ref())) as Rc<dyn Fn() -> _>),
        )
    };

    let close: Option<Element> = props.on_remove.clone().map(|on_remove| {
        let glyph_values = values.clone();
        let glyph_styles = styles.clone();
        let glyph = pill_icon(
            CLEAR_GLYPH,
            &(Rc::new(move || TagStyles::glyph().values(&glyph_values).overridden(glyph_styles.glyph.as_ref()))
                as Rc<dyn Fn() -> _>),
        );
        let close = runtime_core::pressable(vec![glyph], move || (on_remove)())
            .with_style(TagStyles::close().values(&values).overridden(styles.close.as_ref()));
        with_test_id!(close, props.test_id).into_element()
    });
    // The pill carries the test id only when there is no close button to
    // take it (one live holder per id).
    let pill_test_id = if close.is_some() { None } else { props.test_id };
    let root_style = TagStyles::root().values(&values).overridden(styles.root.as_ref());

    // `leading` is the adornment the caller handed in, already built; `close`
    // is an `Option<Element>` — absent, it splats to nothing.
    match pill_test_id {
        Some(id) => ui! {
            view(style = root_style, test_id = id) {
                leading
                label_el
                close
            }
        },
        None => ui! {
            view(style = root_style) {
                leading
                label_el
                close
            }
        },
    }
}

#[cfg(test)]
mod tests {

    /// The control fill is for controls. An outlined tag is a static
    /// label, and stays a bare outline on whatever it sits on.
    #[test]
    fn an_outlined_tag_stays_transparent() {
        with_test_world(|| {
            install_idea_theme(light_theme());
            let app = TagStyles::root().raw("tone", "neutral").set(TagVariant::Outlined).into_style_application();
            let fill = resolve_style(&app).background.clone().expect("the variant states its fill");
            assert_eq!(fill.name(), None, "not a theme token");
            assert_eq!(fill.resolve().0, "transparent");
        });
    }

    /// `(root min-width, root padding-top, label font-size, label line
    /// height)` of a built tag of `size`.
    fn tag_metrics(size: TagSize) -> (Option<Length>, Option<Length>, Option<Length>, Option<f32>) {
        let el = Tag(&TagProps {
            label: Reactive::Static("3".to_string()),
            variant: TagVariant::Filled.into(),
            size: size.into(),
            ..Default::default()
        });
        let (children, style) = match classify(el) {
            P::View { children, style, .. } => (children, style),
            _ => panic!("Tag renders a View"),
        };
        let root = style.expect("the pill carries a style").resolve();
        let label = match classify(children.into_iter().next().expect("a label")) {
            P::Text { style, .. } => style.expect("the label carries a style").resolve(),
            _ => panic!("the pill's first child is its label"),
        };
        (
            root.min_width.as_ref().map(|t| t.resolve()),
            root.padding_top.as_ref().map(|t| t.resolve()),
            label.font_size.as_ref().map(|t| t.resolve()),
            label.line_height.as_ref().map(|t| t.resolve()),
        )
    }

    /// `size = Sm` is a count's pill (#2981): caption type on a 16px line,
    /// no vertical inset, and at least as wide as it is tall.
    #[test]
    fn a_small_tag_is_a_round_count_pill() {
        with_test_world(|| {
            theme();
            let caption = light_theme().typography.caption_size;
            let (min_w, pad_top, font, line) = tag_metrics(TagSize::Sm);
            assert_eq!(min_w, Some(Length::Px(SM_LABEL_LINE_PX + 2.0)));
            assert_eq!(pad_top, Some(Length::Px(0.0)));
            assert_eq!(font, Some(Length::Px(caption)));
            assert_eq!(line, Some(SM_LABEL_LINE_PX));
        });
    }

    /// The default size keeps the tag's body-sm type, 18px line and 1px
    /// vertical inset.
    #[test]
    fn a_default_tag_keeps_body_sm_type() {
        with_test_world(|| {
            theme();
            assert_eq!(TagProps::default().size.get(), TagSize::Md);
            let body_sm = light_theme().typography.body_sm_size;
            let (min_w, pad_top, font, line) = tag_metrics(TagSize::Md);
            assert_eq!(min_w, None);
            assert_eq!(pad_top, Some(Length::Px(1.0)));
            assert_eq!(font, Some(Length::Px(body_sm)));
            assert_eq!(line, Some(LABEL_LINE_PX));
        });
    }

    /// Mirror of the Alert regression: the label/glyph slots must
    /// premint — the point of replacing the call-site composition.
    #[test]
    fn regression_tag_text_slots_premint() {
        with_test_world(|| {
            install_idea_theme(light_theme());
            for slot in [TagStyles::label(), TagStyles::glyph()] {
                let app = slot.raw("tone", "success").set(TagVariant::Soft).into_style_application();
                assert!(
                    app.preminted_class_list().is_some(),
                    "tag text sheet must premint (was call-site composition)"
                );
            }
        });
    }

    use super::*;
    use crate::test_support::{classify, P, TStyle};
    use idea_theme::testing::with_test_world;
    use idea_theme::theme::{install_idea_theme, light_theme};
    use runtime_core::resolve_style;

    fn theme() {
        install_idea_theme(light_theme());
    }

    fn view_children(el: Element) -> Vec<Element> {
        match classify(el) {
            P::View { children, .. } => children,
            _ => panic!("Tag renders a View"),
        }
    }

    fn text_node_color(el: Element) -> Option<runtime_core::Color> {
        match classify(el) {
            P::Text { style, .. } => {
                let app = match style? {
                    TStyle::App(a) => a,
                    _ => panic!("Tag label uses a static style"),
                };
                resolve_style(&app).color.clone().map(|c| c.resolve())
            }
            _ => None,
        }
    }

    /// The intent foreground the filled container resolves to — the color
    /// the label MUST carry on its own node (native won't inherit it).
    fn container_fg() -> runtime_core::Color {
        let app = TagStyles::root().raw("tone", "primary").set(TagVariant::Filled).into_style_application();
        resolve_style(&app)
            .color
            .clone()
            .expect("the filled container resolves a foreground")
            .resolve()
    }

    // Field report 3.1b: a bare label colored only via the container's
    // appearance vanished on native (no parent-color inheritance). The
    // label node must carry the intent foreground itself, so we assert
    // the label node's OWN resolved color equals
    // the filled container's foreground (white intent-primary-solid-text).
    #[test]
    fn regression_filled_tag_label_carries_intent_text_color() {
        with_test_world(|| {
            theme();
            let props = TagProps {
                label: Reactive::Static("Rust".into()),
                tone: tone::Primary.into(),
                variant: variant::Filled.into(),
                ..Default::default()
            };
            let mut children = view_children(Tag(&props));
            let color = text_node_color(children.remove(0))
                .expect("tag label must carry its own color, not inherit from the container");
            assert_eq!(color, container_fg());
            assert_eq!(color.0.to_ascii_lowercase(), "#ffffff");
    });
    }

    // The pill's `leading` sits before the label; a glyph takes the fill's
    // foreground, because native icons inherit no color.
    #[test]
    fn leading_adornment_comes_first_in_the_fill_foreground() {
        with_test_world(|| {
            theme();
            let props = TagProps {
                label: Reactive::Static("In 06:02".into()),
                tone: tone::Primary.into(),
                variant: variant::Filled.into(),
                leading: Adornment::Icon(crate::components::icon::EMPTY_ICON),
                ..Default::default()
            };
            let mut children = view_children(Tag(&props));
            assert_eq!(children.len(), 2, "[icon, label]");
            match classify(children.remove(0)) {
                P::Icon { color, .. } => {
                    assert_eq!(color.expect("the glyph is tinted"), container_fg());
                }
                _ => panic!("the leading icon comes first"),
            }
            assert!(matches!(classify(children.remove(0)), P::Text { .. }));
        });
    }

    #[test]
    fn leading_element_is_built_and_no_adornment_adds_no_node() {
        with_test_world(|| {
            theme();
            let dotted = TagProps {
                label: Reactive::Static("Scheduled".into()),
                leading: Adornment::element(|| ui! { view() }),
                ..Default::default()
            };
            let mut children = view_children(Tag(&dotted));
            assert_eq!(children.len(), 2, "[dot, label]");
            assert!(matches!(classify(children.remove(0)), P::View { .. }));

            let plain = TagProps { label: Reactive::Static("06:02 – 18:10".into()), ..Default::default() };
            assert_eq!(view_children(Tag(&plain)).len(), 1, "a tag with no leading is the label alone");
        });
    }

    // The close ✕ is a vector glyph; native icons inherit no color, so it
    // must carry the fill's foreground on its own node too.
    #[test]
    fn regression_filled_tag_close_glyph_carries_intent_text_color() {
        with_test_world(|| {
            theme();
            let props = TagProps {
                label: Reactive::Static("Rust".into()),
                tone: tone::Primary.into(),
                variant: variant::Filled.into(),
                on_remove: Some(std::rc::Rc::new(|| {})),
                ..Default::default()
            };
            let mut children = view_children(Tag(&props));
            // [label, close-pressable]; the close glyph is the pressable's child.
            let close_glyph = match classify(children.remove(1)) {
                P::Pressable { mut children, .. } => children.remove(0),
                _ => panic!("close is a Pressable"),
            };
            match classify(close_glyph) {
                P::Icon { data, color, .. } => {
                    assert_eq!(data.paths, CLEAR_GLYPH.paths, "the close glyph is the vector ✕");
                    assert_eq!(color.expect("close glyph must carry its own color"), container_fg());
                }
                _ => panic!("the close glyph is an icon"),
            }
        });
    }

    /// Regression (mixed-variant tag rows were ragged): Outlined drew a 1px
    /// border and Filled/Soft drew none, so in one row the outlined pill sat
    /// 2px taller. Every variant now draws a 1px border, and Soft's is in
    /// the tone's border color so a soft pill has an edge on a white page.
    #[test]
    fn regression_every_tag_variant_draws_a_hairline_border() {
        with_test_world(|| {
            theme();
            for (name, v) in [
                ("filled", TagVariant::Filled),
                ("soft", TagVariant::Soft),
                ("outlined", TagVariant::Outlined),
                ("ghost", TagVariant::Ghost),
            ] {
                let r = resolve_style(&TagStyles::root().raw("tone", "danger").set(v).into_style_application());
                assert_eq!(r.border_top_width.as_ref().map(|w| w.resolve()), Some(1.0), "{name} has a 1px border");
                assert_eq!(r.border_left_width.as_ref().map(|w| w.resolve()), Some(1.0), "{name} has a 1px border");
            }
            let soft = resolve_style(&TagStyles::root().raw("tone", "danger").set(TagVariant::Soft).into_style_application());
            assert_eq!(
                soft.border_top_color.clone().expect("soft border colored").resolve().0.to_ascii_lowercase(),
                "#fecaca",
                "soft borders in the tone's border color"
            );
        });
    }
}
