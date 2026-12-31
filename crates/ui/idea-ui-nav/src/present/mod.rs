//! Ready-made [`Presenter`]s for a stack's presented routes: a modal, a
//! bottom sheet, a full screen, a drawer from any edge and an inline region
//! beside the list.
//!
//! These are defaults. A route can use one as it is, change its options or
//! take an author's own [`Presenter::new`]; the navigator has no opinion on
//! how a surface looks.
//!
//! ```ignore
//! use idea_ui_nav::present::{self, Edge, ModalOptions};
//!
//! // Build a presenter once: routes that share it share its surface.
//! let dialog = present::modal(ModalOptions::default());
//!
//! StackNavigator::new(&PROJECTS)
//!     .screen(PROJECTS, |_| Screen::new(ui! { ProjectList() }).title("Projects"))
//!     .screen(PROJECT, |p| Screen::new(ui! { ProjectDetail(id = p.id) }).title("Project"))
//!     .present(PROJECT, Presentation::adaptive(dialog))
//! ```
//!
//! | Presenter | Shape | Modal | Closes on an outside press |
//! | --- | --- | --- | --- |
//! | [`modal`] | centered card (or top-anchored), 640 × 720 | yes | yes |
//! | [`sheet`] | bottom sheet, up to 78% of the height | yes | yes |
//! | [`full_screen`] | the whole window | yes | nothing is outside |
//! | [`drawer`] | panel on an [`Edge`], 480 wide or 420 tall | yes | yes |
//! | [`inline`] | region on an [`Edge`], 400 wide or 320 tall | no | nothing |
//!
//! # The header row
//!
//! Every presenter draws the same row above the screen: a back arrow once
//! the surface holds more than one entry, the screen's `header_left`, its
//! title, its `header_right` and a close button. Back and close dim while
//! the front screen locks Back. The row is gone when the screen on show set
//! `hide_header(true)` or the presenter's `header` option is off. That
//! screen then draws its own way out with `inject::<Presented>()`: iOS has
//! no Escape key and a full screen has no outside to press.
//!
//! # Labels
//!
//! The close button and back arrow read `UiLabels::close` and
//! `UiLabels::back` (`idea_ui::install_ui_labels`), and each options type
//! overrides them for one presenter.

use std::rc::Rc;

use idea_ui::{
    typography_kind, ui_labels, variant, Button, ButtonSize, IconButton, IconButtonSize, Typography,
};
use runtime_core::{
    component, component_styles, dynamic, fragment, rx, ui, AlignItems, Element, FlexDirection,
    IdealystSchema, Length, PointerEvents, Reactive, StyleApplication, StyleRules, Tokenized,
};
use runtime_vocabulary::prims::Presented;

use idea_ui::IdeaThemeRef;

mod drawer;
mod inline;
mod modal;

pub use drawer::{drawer, drawer_with, DrawerOptions};
pub use inline::{inline, inline_with, InlineOptions};
pub use modal::{
    full_screen, full_screen_with, modal, sheet, sheet_with, FullScreenOptions, ModalOptions,
    SheetOptions,
};

/// The window edge a [`drawer`] or an [`inline`] region sits on.
///
/// `Leading` is the left edge and `Trailing` the right one, as
/// [`DrawerSide`](crate::DrawerSide)'s `Start` and `End` are: the framework
/// has no reading direction yet.
#[derive(Copy, Clone, Debug, PartialEq, Eq, IdealystSchema)]
pub enum Edge {
    /// The start edge: left.
    Leading,
    /// The end edge: right.
    Trailing,
    /// The top edge.
    Top,
    /// The bottom edge.
    Bottom,
}

/// The physical side an [`Edge`] is on. The one place a reading direction
/// would be applied.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(crate) enum Side {
    Left,
    Right,
    Top,
    Bottom,
}

impl Edge {
    pub(crate) fn side(self) -> Side {
        match self {
            Edge::Leading => Side::Left,
            Edge::Trailing => Side::Right,
            Edge::Top => Side::Top,
            Edge::Bottom => Side::Bottom,
        }
    }
}

component_styles! {
    /// The sections of a dialog presenter (`modal`, `sheet`, `drawer`) an
    /// app can restyle per presenter. `surface` and `backdrop` start empty
    /// here: the modal forms draw with `Modal`'s own slots and take these
    /// as overrides on top.
    pub DialogPresenter<IdeaThemeRef> {
        slot surface {
            base(t) {
                flex_direction: FlexDirection::Column,
                flex_grow: 1.0,
                flex_shrink: 1.0,
                min_height: Length::Px(0.0),
                background: t.color.surface(),
                shadow: runtime_core::Shadow {
                    x: 0.0,
                    y: 4.0,
                    blur: 16.0,
                    color: t.effect.shadow(),
                },
            }
            variant edge {
                #[default]
                left(t) {
                    border_right_width: 1.0,
                    border_color: t.color.border(),
                    border_top_right_radius: t.radius.lg(),
                    border_bottom_right_radius: t.radius.lg(),
                }
                right(t) {
                    border_left_width: 1.0,
                    border_color: t.color.border(),
                    border_top_left_radius: t.radius.lg(),
                    border_bottom_left_radius: t.radius.lg(),
                }
                top(t) {
                    border_bottom_width: 1.0,
                    border_color: t.color.border(),
                    border_bottom_left_radius: t.radius.lg(),
                    border_bottom_right_radius: t.radius.lg(),
                }
                bottom(t) {
                    border_top_width: 1.0,
                    border_color: t.color.border(),
                    border_top_left_radius: t.radius.lg(),
                    border_top_right_radius: t.radius.lg(),
                }
            }
        }

        /// The row of back arrow, title, screen buttons and close.
        slot header {
            base(t) {
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                flex_shrink: 0.0,
                min_height: Length::Px(56.0),
                padding_top: t.spacing.md(),
                padding_bottom: t.spacing.md(),
                padding_left: t.spacing.lg(),
                padding_right: t.spacing.lg(),
                gap: t.spacing.sm(),
                background: t.color.surface(),
                border_bottom_width: 1.0,
                border_color: t.color.border(),
            }
        }

        /// The dimming scrim of a drawer. It starts transparent so an
        /// entering one can fade up.
        slot backdrop {
            base(t) {
                position: runtime_core::Position::Absolute,
                top: Length::Px(0.0),
                left: Length::Px(0.0),
                right: Length::Px(0.0),
                bottom: Length::Px(0.0),
                background: t.color.overlay(),
            }
        }
    }
}

component_styles! {
    /// The sections of a presenter with no scrim (`full_screen`, `inline`)
    /// an app can restyle per presenter.
    pub PlainPresenter<IdeaThemeRef> {
        slot surface {
            base(t) {
                flex_direction: FlexDirection::Column,
                background: t.color.surface(),
                overflow: runtime_core::Overflow::Hidden,
            }
            variant edge {
                #[default]
                left(t) { border_right_width: 1.0, border_color: t.color.border() }
                right(t) { border_left_width: 1.0, border_color: t.color.border() }
                top(t) { border_bottom_width: 1.0, border_color: t.color.border() }
                bottom(t) { border_top_width: 1.0, border_color: t.color.border() }
            }
        }

        /// The row of back arrow, title, screen buttons and close.
        slot header {
            base(t) {
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                flex_shrink: 0.0,
                min_height: Length::Px(56.0),
                padding_top: t.spacing.md(),
                padding_bottom: t.spacing.md(),
                padding_left: t.spacing.lg(),
                padding_right: t.spacing.lg(),
                gap: t.spacing.sm(),
                background: t.color.surface(),
                border_bottom_width: 1.0,
                border_color: t.color.border(),
            }
        }
    }
}

runtime_core::stylesheet! {
    PresentFillSheet<()> {
        base(_t) {
            flex_direction: FlexDirection::Column,
            flex_grow: 1.0,
            flex_shrink: 1.0,
            min_height: Length::Px(0.0),
        }
    }
}

runtime_core::stylesheet! {
    PresentTitleSheet<()> {
        base(_t) {
            flex_direction: FlexDirection::Column,
            flex_grow: 1.0,
            flex_shrink: 1.0,
            min_width: Length::Px(0.0),
        }
    }
}

/// The words a surface's own controls say.
#[derive(Clone)]
pub(crate) struct Words {
    close: String,
    back: String,
}

impl Words {
    /// The per-presenter overrides over the installed [`UiLabels`](idea_ui::UiLabels).
    pub(crate) fn resolve(close: &Option<String>, back: &Option<String>) -> Self {
        let labels = ui_labels();
        Self {
            close: close.clone().unwrap_or_else(|| labels.close.clone()),
            back: back.clone().unwrap_or_else(|| labels.back.clone()),
        }
    }
}

/// The surface's name for assistive tech: the title on show, or none.
pub(crate) fn surface_name(presented: &Presented) -> Reactive<Option<String>> {
    let presented = presented.clone();
    Reactive::derive(move || Some(presented.header().title).filter(|title| !title.is_empty()))
}

/// The header row (when `header` is given its look) above the screen's
/// outlet, filling the surface. It takes no presses while the surface is
/// closing.
///
/// The outlet is made on each use, so write the tag inside whatever rebuilds
/// the surface's content.
#[component]
pub(crate) fn SurfaceContent(
    #[prop(required)] presented: Presented,
    #[prop(required)] header: Option<StyleApplication>,
    #[prop(required)] words: Words,
) -> Element {
    let open = presented.open;
    let content_style = move || {
        let app = StyleApplication::new(PresentFillSheet::sheet());
        if open.get() {
            app
        } else {
            app.with_inline(StyleRules {
                pointer_events: Some(PointerEvents::None),
                ..Default::default()
            })
        }
    };
    let row: Element = match header {
        Some(look) => {
            let presented = presented.clone();
            ui! { SurfaceHeader(presented = presented, look = look, words = words) }
        }
        None => fragment(Vec::new()),
    };
    let outlet = presented.outlet();
    ui! {
        view(style = content_style) {
            { row }
            { outlet }
        }
    }
}

/// The row above a presented screen.
#[component]
fn SurfaceHeader(
    #[prop(required)] presented: Presented,
    #[prop(required)] look: StyleApplication,
    #[prop(required)] words: Words,
) -> Element {
    // `dynamic` rebuilds the whole row: the title, the buttons and whether
    // the row exists at all change together, with the entry on show.
    dynamic(move || {
        let state = presented.header();
        if state.hidden {
            return fragment(Vec::new());
        }
        let deep = presented.depth.get() > 1;
        // Closing would only bring the default detail back, or leave.
        let keeps_open = presented.keeps_open.get();
        let (look, words) = (look.clone(), words.clone());
        let can_dismiss = presented.can_dismiss;
        let (back, dismiss) = (presented.back.clone(), presented.dismiss.clone());
        let Words {
            close: close_label,
            back: back_label,
        } = words;
        let title = state.title;
        let left = state.left.map(screen_button);
        let right = state.right.map(screen_button);
        ui! {
            view(style = look) {
                if deep {
                    IconButton(
                        icon = Some(icons_lucide::ARROW_LEFT),
                        label = Some(back_label.clone()),
                        variant = variant::Ghost,
                        size = IconButtonSize::Md,
                        disabled = rx!(!can_dismiss.get()),
                        on_click = back.clone(),
                    )
                }
                { left }
                view(style = StyleApplication::new(PresentTitleSheet::sheet())) {
                    Typography(content = title, kind = typography_kind::H3, lines = Some(1))
                }
                { right }
                if !keeps_open {
                    IconButton(
                        icon = Some(icons_lucide::X),
                        label = Some(close_label.clone()),
                        variant = variant::Ghost,
                        size = IconButtonSize::Md,
                        disabled = rx!(!can_dismiss.get()),
                        on_click = dismiss.clone(),
                    )
                }
            }
        }
    })
}

/// A screen's own header button: its label, or the icon's name without one,
/// as [`StackHeader`](crate::StackHeader) draws it.
fn screen_button(button: runtime_vocabulary::glue::primitives::navigator::HeaderButton) -> Element {
    let label = button
        .label
        .clone()
        .or_else(|| button.icon.clone())
        .unwrap_or_default();
    let press = button.on_press.clone();
    let on_click: Rc<dyn Fn()> = Rc::new(move || {
        if let Some(press) = &press {
            press();
        }
    });
    ui! { Button(label = label, variant = variant::Ghost, size = ButtonSize::Sm, on_click = on_click) }
}

/// [`surface_name`] as a live label, empty without a title.
pub(crate) fn name_or_empty(name: Reactive<Option<String>>) -> impl Fn() -> String + 'static {
    move || name.get().unwrap_or_default()
}

pub(crate) fn px(value: f32) -> Option<Tokenized<Length>> {
    Some(Tokenized::Literal(Length::Px(value)))
}
