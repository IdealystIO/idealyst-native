//! A panel that slides in from an edge of the window, over a scrim.

use std::time::Duration;

use idea_ui::SHEET_MAX_HEIGHT_FRACTION;
use runtime_core::animation::{AnimProp, AnimatedValue, TweenTo};
use runtime_core::primitives::overlay::BackdropMode;
use runtime_core::primitives::portal::ViewportPlacement;
use runtime_core::{
    component, effect, keyboard_inset, reduce_motion, safe_area_insets, ui, untrack, viewport_size,
    AlignItems, EdgeInsets, Element, FlexDirection, JustifyContent, Length, Overflow, Position,
    Ref, Role, StyleApplication, StyleRules, Tokenized, ViewHandle, ViewportSize,
};
use runtime_vocabulary::prims::{Presented, Presenter};

use super::{
    name_or_empty, px, surface_name, DialogPresenterEdge, DialogPresenterSlotStyles,
    DialogPresenterStyles, Edge, Side, SurfaceContent, Words,
};

/// Width of a leading or trailing drawer.
const SIDE_WIDTH: f32 = 480.0;
/// Height of a top or bottom drawer.
const STRIP_HEIGHT: f32 = 420.0;
/// Page a side drawer always leaves to press.
const PAGE_STRIP: f32 = 56.0;
/// The slide in and out.
const SLIDE_MS: u32 = 240;

/// What [`drawer_with`] can change.
#[derive(Clone)]
pub struct DrawerOptions {
    /// Width of a leading or trailing drawer (default 480), height of a top
    /// or bottom one (default 420). Capped to leave page to press on the
    /// sides, and to 78% of the safe height at the top and bottom.
    pub size: Option<f32>,
    /// Dim the page behind (default on). Off, the page is still blocked.
    pub scrim: bool,
    /// A press outside the panel closes it (default on). Off, Escape still
    /// does.
    pub outside_press: bool,
    /// Draw the header row (default on). See the module docs.
    pub header: bool,
    /// The close button's name; `None` reads `UiLabels::close`.
    pub close_label: Option<String>,
    /// The back arrow's name; `None` reads `UiLabels::back`.
    pub back_label: Option<String>,
    /// Per-slot restyles.
    pub styles: DialogPresenterSlotStyles,
}

impl Default for DrawerOptions {
    fn default() -> Self {
        Self {
            size: None,
            scrim: true,
            outside_press: true,
            header: true,
            close_label: None,
            back_label: None,
            styles: Default::default(),
        }
    }
}

/// A modal panel on `edge`: focus trapped, `Role::Dialog` named by the
/// screen's title. It slides in and out over 240 ms, or fades with reduced
/// motion.
///
/// Build it once and clone it into every route that should share the panel.
pub fn drawer(edge: Edge) -> Presenter {
    drawer_with(edge, DrawerOptions::default())
}

/// [`drawer`] with options.
pub fn drawer_with(edge: Edge, options: DrawerOptions) -> Presenter {
    Presenter::new(move |presented: Presented| {
        let options = options.clone();
        ui! { DrawerSurface(presented = presented, edge = edge, options = options) }
    })
    .exit_ms(SLIDE_MS)
}

/// The panel's width (left, right) or height (top, bottom).
fn extent(side: Side, size: f32, viewport: ViewportSize, insets: EdgeInsets, keyboard: f32) -> f32 {
    let safe = viewport.height - insets.top - insets.bottom;
    let fit = match side {
        Side::Left | Side::Right => viewport.width - PAGE_STRIP,
        // A top panel ends at the keyboard; a bottom one is lifted onto it.
        Side::Top => (safe * SHEET_MAX_HEIGHT_FRACTION).min(viewport.height - keyboard),
        Side::Bottom => (safe * SHEET_MAX_HEIGHT_FRACTION).min(safe - keyboard),
    };
    size.min(fit).max(0.0)
}

/// The insets on the edges the panel touches, so its background runs under
/// them and its content doesn't.
fn panel_padding(side: Side, insets: EdgeInsets, keyboard: f32) -> EdgeInsets {
    // A side panel reaches the bottom of the window, so its content ends at
    // whichever of the home indicator and the keyboard is higher.
    let below = insets.bottom.max(keyboard);
    match side {
        Side::Left => EdgeInsets {
            top: insets.top,
            right: 0.0,
            bottom: below,
            left: insets.left,
        },
        Side::Right => EdgeInsets {
            top: insets.top,
            right: insets.right,
            bottom: below,
            left: 0.0,
        },
        Side::Top => EdgeInsets {
            top: insets.top,
            right: insets.right,
            bottom: 0.0,
            left: insets.left,
        },
        // Lifted onto the keyboard, there is no home indicator to clear.
        Side::Bottom => EdgeInsets {
            top: 0.0,
            right: insets.right,
            bottom: if keyboard > 0.0 { 0.0 } else { insets.bottom },
            left: insets.left,
        },
    }
}

/// How far the panel travels from rest to off screen.
fn off_screen(side: Side, extent: f32) -> f32 {
    match side {
        Side::Left | Side::Top => -extent,
        Side::Right | Side::Bottom => extent,
    }
}

runtime_core::stylesheet! {
    DrawerContainerSheet<()> {
        base(_t) {
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::Stretch,
            justify_content: JustifyContent::FlexStart,
            width: Length::pct(100.0),
            height: Length::pct(100.0),
            overflow: Overflow::Visible,
        }
        variant side {
            #[default]
            left(_t) {}
            right(_t) { justify_content: JustifyContent::FlexEnd }
            top(_t) { flex_direction: FlexDirection::Column }
            bottom(_t) {
                flex_direction: FlexDirection::Column,
                justify_content: JustifyContent::FlexEnd,
            }
        }
    }
}

// The positioned wrapper the slide is bound to. Positioned so it paints
// above the absolute scrim on web.
runtime_core::stylesheet! {
    DrawerSlideSheet<()> {
        base(_t) {
            position: Position::Relative,
            flex_direction: FlexDirection::Column,
            flex_shrink: 0.0,
        }
    }
}

runtime_core::stylesheet! {
    DrawerHitSheet<()> {
        base(_t) {
            width: Length::pct(100.0),
            height: Length::pct(100.0),
        }
    }
}

fn side_key(side: Side) -> &'static str {
    match side {
        Side::Left => "left",
        Side::Right => "right",
        Side::Top => "top",
        Side::Bottom => "bottom",
    }
}

fn panel_edge(side: Side) -> DialogPresenterEdge {
    match side {
        Side::Left => DialogPresenterEdge::Left,
        Side::Right => DialogPresenterEdge::Right,
        Side::Top => DialogPresenterEdge::Top,
        Side::Bottom => DialogPresenterEdge::Bottom,
    }
}

fn shown(opacity: f32) -> StyleRules {
    StyleRules {
        opacity: Some(Tokenized::Literal(opacity)),
        ..Default::default()
    }
}

#[component]
fn DrawerSurface(
    #[prop(required)] presented: Presented,
    #[prop(required)] edge: Edge,
    #[prop(required)] options: DrawerOptions,
) -> Element {
    let side = edge.side();
    let size = options.size.unwrap_or(match side {
        Side::Left | Side::Right => SIDE_WIDTH,
        Side::Top | Side::Bottom => STRIP_HEIGHT,
    });
    let measure = move || {
        extent(
            side,
            size,
            viewport_size().get(),
            safe_area_insets().get(),
            keyboard_inset().get().height,
        )
    };
    let enter = presented.enter;
    let reduced = untrack(|| reduce_motion().get());

    let scrim_ref: Ref<ViewHandle> = Ref::new();
    let slide_ref: Ref<ViewHandle> = Ref::new();
    let scrim_alpha = AnimatedValue::new(if enter { 0.0_f32 } else { 1.0 });
    // With reduced motion the panel fades where it rests instead of moving.
    let panel_alpha = AnimatedValue::new(if enter && reduced { 0.0_f32 } else { 1.0 });
    let slide = AnimatedValue::new(if enter && !reduced {
        off_screen(side, untrack(measure))
    } else {
        0.0
    });
    scrim_alpha.bind(scrim_ref, AnimProp::Opacity);
    panel_alpha.bind(slide_ref, AnimProp::Opacity);
    slide.bind(
        slide_ref,
        match side {
            Side::Left | Side::Right => AnimProp::TranslateX,
            Side::Top | Side::Bottom => AnimProp::TranslateY,
        },
    );
    let open = presented.open;
    effect!({
        let is_open = open.get();
        let (reduced, travel) = untrack(|| (reduce_motion().get(), off_screen(side, measure())));
        let tween = |to| TweenTo::new(to, Duration::from_millis(SLIDE_MS as u64)).ease_out();
        scrim_alpha.animate(tween(if is_open { 1.0 } else { 0.0 }));
        panel_alpha.animate(tween(if is_open || !reduced { 1.0 } else { 0.0 }));
        slide.animate(tween(if is_open || reduced { 0.0 } else { travel }));
    });

    // A layer that enters starts transparent until its animator writes; one
    // mounted at rest is visible in its first frame.
    let scrim_look = {
        let mut look = DialogPresenterStyles::backdrop()
            .overridden(options.styles.backdrop.as_ref())
            .into_style_application()
            .with_inline_merged(shown(if enter { 0.0 } else { 1.0 }));
        if !options.scrim {
            look = look.with_inline_merged(StyleRules {
                background: Some(Tokenized::Literal(runtime_core::Color(
                    "transparent".into(),
                ))),
                ..Default::default()
            });
        }
        look
    };
    let dismiss = presented.dismiss.clone();
    let outside = options.outside_press;
    let press = move || {
        if outside {
            dismiss();
        }
    };
    let hit_look = StyleApplication::new(DrawerHitSheet::sheet());
    // Not a button to assistive tech: Escape and the close button dismiss.
    let hit = ui! { pressable(on_click = press, style = hit_look, a11y_hidden = true) {} };

    let surface_look = DialogPresenterStyles::surface()
        .set(panel_edge(side))
        .inline_with(move || {
            let pad = panel_padding(
                side,
                safe_area_insets().get(),
                keyboard_inset().get().height,
            );
            StyleRules {
                padding_top: px(pad.top),
                padding_right: px(pad.right),
                padding_bottom: px(pad.bottom),
                padding_left: px(pad.left),
                ..Default::default()
            }
        })
        .overridden(options.styles.surface.as_ref());
    let header_look = options.header.then(|| {
        DialogPresenterStyles::header()
            .overridden(options.styles.header.as_ref())
            .into_style_application()
    });
    let words = Words::resolve(&options.close_label, &options.back_label);
    let content = {
        let presented = presented.clone();
        ui! { SurfaceContent(presented = presented, header = header_look, words = words) }
    };
    // A pressable, so a press on the panel stops here instead of falling
    // through to the scrim (Android dispatches to the layer beneath).
    let name = name_or_empty(surface_name(&presented));
    let surface = ui! {
        pressable(
            on_click = || {},
            style = surface_look,
            a11y_role = Role::Dialog,
            a11y_label = name,
        ) {
            { content }
        }
    };

    let slide_style = move || {
        let extent = measure();
        let rules = match side {
            Side::Left | Side::Right => StyleRules {
                width: px(extent),
                ..Default::default()
            },
            Side::Top | Side::Bottom => StyleRules {
                height: px(extent),
                ..Default::default()
            },
        };
        let rules = if enter {
            rules.merge(&shown(0.0))
        } else {
            rules
        };
        StyleApplication::new(DrawerSlideSheet::sheet()).with_inline(rules)
    };
    let container_style = move || {
        let app = StyleApplication::new(DrawerContainerSheet::sheet()).with("side", side_key(side));
        match side {
            // Lifts a bottom panel onto the keyboard.
            Side::Bottom => app.with_inline(StyleRules {
                padding_bottom: px(keyboard_inset().get().height),
                ..Default::default()
            }),
            _ => app,
        }
    };

    let (dismiss, back) = (presented.dismiss.clone(), presented.back.clone());
    let scrim = ui! {
        view(style = scrim_look, bind = scrim_ref) {
            { hit }
        }
    };
    let panel = ui! {
        view(style = slide_style, bind = slide_ref) {
            { surface }
        }
    };
    ui! {
        overlay(
            placement = ViewportPlacement::FullScreen,
            backdrop = BackdropMode::None,
            trap_focus = true,
            on_dismiss = move || dismiss(),
            style = container_style,
        ) {
            { scrim }
            { panel }
        }
        .on_back(move || back())
    }
}
