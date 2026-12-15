//! `Icon` — a themed wrapper around the `icon` primitive.
//!
//! ```ignore
//! use idea_ui::{tone, Icon};
//! use icons_lucide::SEARCH;
//!
//! ui! {
//!     Icon(data = SEARCH, size = 20.0, tone = tone::Primary)
//! }
//! ```
//!
//! The raw `icon(data)` primitive renders vector data but has no
//! intrinsic size and inherits its color from the surrounding text.
//! `Icon` pins an explicit square `size` and lets call sites tint it
//! either by a semantic `tone` (resolved to the tone's intent color,
//! theme-reactive) or an explicit `color`. With neither set, the icon
//! paints in the theme's text color (theme-reactive), on every backend.
//! Not the primitive's inherited color: native nodes inherit none, so an
//! untinted icon there fell back to the platform's label color, which
//! follows the OS appearance rather than the app's theme.
//!
//! ## Turning, scaling and mirroring
//!
//! `rotate` (degrees, clockwise), `scale` and `flip_x` / `flip_y` transform
//! the glyph about its center, and each may be live:
//!
//! ```ignore
//! ui! {
//!     Icon(data = CHEVRON_RIGHT, rotate = rx!(if open.get() { 90.0 } else { 0.0 }))
//! }
//! ```
//!
//! A change tweens over `transition_ms` (150 by default, ease-out; `0`
//! jumps), and jumps while `reduce_motion()` is on. A transform never moves
//! layout: a turned chevron keeps its box. It lowers to the root slot's
//! `transform` and `transform_transition`, so it draws and tweens on every
//! backend.

use runtime_core::{
    component, component_styles, icon, Color, Easing, Element, IconData, IdealystSchema, IntoElement, Length,
    Reactive, StyleRules, Tokenized, Transform, Transition,
};

use idea_theme::extensible::ToneRef;
use idea_theme::tokens;
use idea_theme::theme::IdeaThemeRef;

component_styles! {
    /// The styled sections of [`Icon`].
    pub Icon<IdeaThemeRef> {
        /// The glyph. Its square `size` rides the inline layer (a
        /// continuous value); the tint is the primitive's own color.
        slot root {
            base(_t) { flex_shrink: 0.0 }
        }
    }
}

/// Default rendered size (square, in points) when `size` is left at its
/// default. Matches the body text cap-height region so an inline icon
/// sits comfortably beside a label.
pub const ICON_DEFAULT_PX: f32 = 20.0;

/// Default tween of a change to `rotate` / `scale` / `flip_*`, in ms.
pub const ICON_TRANSITION_MS: u32 = 150;

// Reactive-by-default: `#[props]` wraps each data field `T` → `Reactive<T>`.
// `tone`/`color` route to the primitive's reactive `.color()` closure (read
// `.get()` inside, so the override re-tints on a live tone/color); `data`
// to its reactive `.data()` setter; `size` and the transform props to the
// root slot's inline layer, re-applied in place.
#[runtime_core::props(styles = IconStyles)]
#[derive(IdealystSchema)]
pub struct IconProps {
    /// Robot id for the surface and its work. Parts use the same id with a suffix.
    #[prop(static)]
    pub test_id: Option<&'static str>,
    /// The vector icon to render. Pass an `IconData` constant from an
    /// icon pack (e.g. `icons_lucide::SEARCH`). Only the constants you
    /// reference end up in the binary.
    #[prop(example = <runtime_core::IconData as runtime_core::previews::PropControl>::example().unwrap_or(EMPTY_ICON))]
    pub data: IconData,
    /// Rendered square size in points. Default [`ICON_DEFAULT_PX`].
    pub size: f32,
    /// Optional semantic tint. When `Some`, the icon paints in the
    /// tone's intent color (theme-reactive — it re-tints on theme swap).
    /// Takes precedence over `color`.
    pub tone: Option<ToneRef>,
    /// Optional explicit color override. Used only when `tone` is `None`.
    /// When both are `None`, the icon paints in the theme's text color.
    pub color: Option<Color>,
    /// Turn the glyph about its center, in degrees, clockwise. A disclosure
    /// chevron: `rotate = rx!(if open.get() { 90.0 } else { 0.0 })`.
    #[prop(example = 0.0)]
    pub rotate: f32,
    /// Scale the glyph about its center (`1.0` as drawn). Its box keeps
    /// `size`: a transform never moves layout.
    #[prop(example = 1.0)]
    pub scale: f32,
    /// Mirror the glyph left to right (a "back" arrow for right-to-left).
    pub flip_x: bool,
    /// Mirror the glyph top to bottom.
    pub flip_y: bool,
    /// How long a change to `rotate` / `scale` / `flip_*` tweens, in ms,
    /// ease-out. `0` jumps; so does any change while `reduce_motion()` is on.
    /// Default [`ICON_TRANSITION_MS`].
    #[prop(static)]
    pub transition_ms: u32,
}

impl Default for IconProps {
    fn default() -> Self {
        Self {
            test_id: None,
            data: Reactive::Static(EMPTY_ICON),
            size: Reactive::Static(ICON_DEFAULT_PX),
            tone: Reactive::Static(None),
            color: Reactive::Static(None),
            rotate: Reactive::Static(0.0),
            scale: Reactive::Static(1.0),
            flip_x: Reactive::Static(false),
            flip_y: Reactive::Static(false),
            transition_ms: ICON_TRANSITION_MS,
            styles: Default::default(),
        }
    }
}

/// A zero-path placeholder so `IconProps` can derive a `Default` (the
/// `#[component]` dispatch requires it). A real call site always passes
/// `data`; this never renders anything visible.
pub(crate) const EMPTY_ICON: IconData = IconData {
    view_box: (24, 24),
    paths: &[],
    fill_rule: runtime_core::FillRule::NonZero,
    filled: false,
};

/// Renders a sized, optionally tinted vector icon. Wraps the framework's
/// `icon` primitive so call sites get a themed `#[component]` instead of
/// the raw primitive.
/// The glyph's transform, from the `rotate` / `scale` / `flip_*` props:
/// `None` for an untransformed icon, so a plain icon's style (and its CSS
/// class) is exactly what it was without them. A live one always states
/// both entries, even at identity, so every value tweens from the same
/// list shape.
pub(crate) fn icon_transform(rotate: f32, scale: f32, flip_x: bool, flip_y: bool, live: bool) -> Option<Vec<Transform>> {
    let x = if flip_x { -scale } else { scale };
    let y = if flip_y { -scale } else { scale };
    if !live && rotate == 0.0 && x == 1.0 && y == 1.0 {
        return None;
    }
    Some(vec![Transform::Rotate(rotate), Transform::ScaleXY { x, y }])
}

/// The tween a live transform change takes: `ms` ease-out, none at `0` or
/// under reduce-motion.
pub(crate) fn icon_transition(ms: u32, reduce_motion: bool) -> Option<Transition> {
    (ms > 0 && !reduce_motion).then(|| Transition::new(ms, Easing::EaseOut))
}

#[component]
pub fn Icon(props: &IconProps) -> Element {
    // The square and the transform ride the inline layer, so a live `size`
    // resizes and a live transform turns in place.
    let square = |px: f32| StyleRules {
        width: Some(Tokenized::Literal(Length::Px(px))),
        height: Some(Tokenized::Literal(Length::Px(px))),
        ..Default::default()
    };
    let (size, rotate, scale) = (props.size.clone(), props.rotate.clone(), props.scale.clone());
    let (flip_x, flip_y, transition_ms) = (props.flip_x.clone(), props.flip_y.clone(), props.transition_ms);
    let transform_live = !(rotate.is_static() && scale.is_static() && flip_x.is_static() && flip_y.is_static());
    if transform_live && transition_ms > 0 && props.test_id.is_some() {
        let (r, s, x, y) = (rotate.clone(), scale.clone(), flip_x.clone(), flip_y.clone());
        let transform = move || (r.get(), s.get(), x.get(), y.get());
        crate::testing::transform_transition(props.test_id, transition_ms, transform);
    }
    let all_static = size.is_static() && !transform_live;
    let layer = move || {
        let mut rules = square(size.get());
        rules.transform = icon_transform(rotate.get(), scale.get(), flip_x.get(), flip_y.get(), transform_live);
        if transform_live {
            rules.transform_transition = icon_transition(transition_ms, runtime_core::reduce_motion().get());
        }
        rules
    };
    let style = if all_static {
        IconStyles::root().inline(layer())
    } else {
        IconStyles::root().inline_with(layer)
    };
    let style = style.overridden(props.styles.root.as_ref());
    let tone = props.tone.clone();
    let explicit = props.color.clone();

    // `data` is routed LIVE: a reactive source swaps the rendered glyph in
    // place via the primitive's reactive `.data()` setter (no node rebuild).
    // A `Static` data installs no effect (the create-time glyph).
    let mut node = icon(props.data.get()).with_style(style);
    if !props.data.is_static() {
        let data = props.data.clone();
        node = node.data(move || data.get());
    }

    // `tone`/`color` are routed to the primitive's reactive `.color()` closure.
    // Reading `.get()` INSIDE the closure subscribes the icon's color Effect to
    // a live tone/color, so it re-tints in place (and the tone path already
    // re-tints on a theme swap via `Tokenized::resolve()`). A static tone/color
    // resolves once. Tone wins over the explicit color (matches the snapshot
    // precedence below).
    let has_tone = matches!(tone.get(), Some(_));
    let has_color = matches!(explicit.get(), Some(_));
    if has_tone {
        node = node.color(move || {
            let theme_rc = idea_theme::active_theme();
            let theme_ref = theme_rc
                .downcast_ref::<IdeaThemeRef>()
                .expect("idea-ui: no IdeaTheme installed");
            // Tone is live here: read it inside so a reactive tone re-resolves.
            let t = tone.get().expect("tone present (checked above)");
            t.ghost_fg(theme_ref).resolve()
        });
    } else if has_color {
        node = node.color(move || explicit.get().expect("color present (checked above)"));
    } else {
        node = node.color(|| tokens().color.text().resolve());
    }

    crate::testing::tag(node.into_element(), props.test_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{classify, P, TStyle};
    use idea_theme::extensible::tone;
    use idea_theme::testing::with_test_world;
    use idea_theme::theme::{install_idea_theme, light_theme};
    use runtime_core::{resolve_style, FillRule, Length, StyleApplication, Tokenized};

    fn theme() {
        install_idea_theme(light_theme());
    }

    const DOT: IconData = IconData {
        view_box: (24, 24),
        paths: &["M12 12h.01"],
        fill_rule: FillRule::NonZero,
        filled: true,
    };

    fn icon_parts(el: Element) -> (bool, StyleApplication) {
        match classify(el) {
            P::Icon { color, style, .. } => {
                let app = match style.expect("Icon always pins a size style") {
                    TStyle::App(a) => a,
                    // A live size or transform: the application now.
                    TStyle::AppFn(f) => f(),
                    _ => panic!("Icon styles through its sheet"),
                };
                (color.is_some(), app)
            }
            _ => panic!("Icon renders an Icon primitive"),
        }
    }

    // D5: a tone tints the icon — the primitive's `color` override is set.
    #[test]
    fn tone_sets_a_color_override() {
        with_test_world(|| {
            theme();
            let props = IconProps {
                data: Reactive::Static(DOT),
                tone: Reactive::Static(Some(tone::Primary.into())),
                ..Default::default()
            };
            let (has_color, _) = icon_parts(Icon(&props));
            assert!(has_color, "a toned Icon installs a color override");
    });
    }

    // Regression: an untinted Icon left its color to inheritance, which
    // native nodes do not have — iOS painted it the OS label color, black
    // in an app themed dark on a light-mode phone. It paints the theme's
    // text color instead.
    #[test]
    fn regression_untinted_icon_paints_theme_text_color() {
        with_test_world(|| {
            theme();
            let props = IconProps { data: Reactive::Static(DOT), ..Default::default() };
            let el = Icon(&props);
            let color = match classify(el) {
                P::Icon { color, .. } => color,
                _ => panic!("Icon renders an Icon primitive"),
            };
            assert_eq!(color, Some(tokens().color.text().resolve()), "an untinted Icon paints the theme's text color");
    });
    }

    // D5: `size` pins an explicit square so the icon doesn't collapse to
    // 0×0 under flex.
    #[test]
    fn size_pins_an_explicit_square() {
        with_test_world(|| {
            theme();
            let props = IconProps {
                data: Reactive::Static(DOT),
                size: Reactive::Static(28.0),
                ..Default::default()
            };
            let (_, app) = icon_parts(Icon(&props));
            let rules = resolve_style(&app);
            assert_eq!(rules.width, Some(Tokenized::Literal(Length::Px(28.0))));
            assert_eq!(rules.height, Some(Tokenized::Literal(Length::Px(28.0))));
    });
    }

    fn icon_rules(props: IconProps) -> std::rc::Rc<runtime_core::StyleRules> {
        let (_, app) = icon_parts(Icon(&props));
        resolve_style(&app)
    }

    // #2882: an icon without transform props carries no transform, so its
    // style (and its CSS class) is what it was before the props existed.
    #[test]
    fn a_plain_icon_has_no_transform() {
        with_test_world(|| {
            theme();
            let rules = icon_rules(IconProps { data: Reactive::Static(DOT), ..Default::default() });
            assert_eq!(rules.transform, None);
            assert_eq!(rules.transform_transition, None);
        });
    }

    // #2882: a fixed turn, scale and mirror lower to one transform about the
    // glyph's center; a value that never changes needs no tween.
    #[test]
    fn static_transform_props_lower_to_the_root_transform() {
        with_test_world(|| {
            theme();
            let rules = icon_rules(IconProps {
                data: Reactive::Static(DOT),
                rotate: Reactive::Static(90.0),
                scale: Reactive::Static(2.0),
                flip_x: Reactive::Static(true),
                ..Default::default()
            });
            assert_eq!(
                rules.transform,
                Some(vec![runtime_core::Transform::Rotate(90.0), runtime_core::Transform::ScaleXY { x: -2.0, y: 2.0 }])
            );
            assert_eq!(rules.transform_transition, None, "a static transform never changes");
            assert_eq!(rules.width, Some(Tokenized::Literal(Length::Px(ICON_DEFAULT_PX))), "the box keeps its size");
        });
    }

    // #2882: a live turn states its transform even at rest (so every value
    // tweens from the same list) and tweens 150ms ease-out by default; a
    // change re-resolves in place.
    #[test]
    fn a_live_rotate_tweens_and_follows_its_signal() {
        with_test_world(|| {
            theme();
            let open = runtime_core::signal(false);
            let rules = || {
                icon_rules(IconProps {
                    data: Reactive::Static(DOT),
                    rotate: runtime_core::rx!(if open.get() { 90.0 } else { 0.0 }).into(),
                    ..Default::default()
                })
            };
            let closed = rules();
            assert_eq!(
                closed.transform,
                Some(vec![runtime_core::Transform::Rotate(0.0), runtime_core::Transform::ScaleXY { x: 1.0, y: 1.0 }])
            );
            assert_eq!(
                closed.transform_transition,
                Some(runtime_core::Transition::new(ICON_TRANSITION_MS, runtime_core::Easing::EaseOut))
            );
            open.set(true);
            idea_theme::testing::commit();
            assert_eq!(rules().transform.clone().unwrap()[0], runtime_core::Transform::Rotate(90.0));
        });
    }

    // #2882: `transition_ms = 0` and reduce-motion both make a change jump.
    #[test]
    fn no_tween_at_zero_or_under_reduce_motion() {
        assert_eq!(icon_transition(0, false), None);
        assert_eq!(icon_transition(150, true), None);
        assert_eq!(icon_transition(150, false), Some(runtime_core::Transition::new(150, runtime_core::Easing::EaseOut)));
        assert_eq!(icon_transform(0.0, 1.0, false, false, false), None, "identity, static: no transform");
        assert_eq!(
            icon_transform(0.0, 1.0, false, true, false),
            Some(vec![runtime_core::Transform::Rotate(0.0), runtime_core::Transform::ScaleXY { x: 1.0, y: -1.0 }])
        );
    }
}
