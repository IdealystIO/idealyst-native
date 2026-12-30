//! The presenters drawn by idea-ui's [`Modal`]: a card, a bottom sheet and
//! a full screen.

use std::rc::Rc;

use idea_ui::{modal_exit_ms, Modal, ModalContent, ModalPresentation, ModalSlotStyles};
use runtime_core::{ui, Color, SlotOverride, StyleRules, Tokenized};
use runtime_vocabulary::prims::{Presented, Presenter};

use super::{
    px, surface_name, DialogPresenterSlotStyles, DialogPresenterStyles, PlainPresenterSlotStyles,
    PlainPresenterStyles, SurfaceContent, Words,
};

const MODAL_WIDTH: f32 = 640.0;
const MODAL_MAX_HEIGHT: f32 = 720.0;

/// What [`modal`] can change.
#[derive(Clone)]
pub struct ModalOptions {
    /// Card width in logical px (default 640), less when the window is
    /// smaller.
    pub width: f32,
    /// Card height in logical px (default 720), less when the window is
    /// smaller. The card keeps this height whatever the screen holds.
    pub max_height: f32,
    /// `Centered` (the default) or `Top`.
    pub presentation: ModalPresentation,
    /// Dim the page behind (default on). Off, the page is still blocked.
    pub scrim: bool,
    /// A press outside the card closes it (default on). Off, Escape still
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

impl Default for ModalOptions {
    fn default() -> Self {
        Self {
            width: MODAL_WIDTH,
            max_height: MODAL_MAX_HEIGHT,
            presentation: ModalPresentation::Centered,
            scrim: true,
            outside_press: true,
            header: true,
            close_label: None,
            back_label: None,
            styles: Default::default(),
        }
    }
}

/// What [`sheet_with`] can change. The sheet's width is the `surface` slot's
/// `max_width` (560).
#[derive(Clone)]
pub struct SheetOptions {
    /// Dim the page behind (default on). Off, the page is still blocked.
    pub scrim: bool,
    /// A press outside the sheet closes it (default on). Off, Escape still
    /// does.
    pub outside_press: bool,
    /// Draw the header row (default on).
    pub header: bool,
    /// The close button's name; `None` reads `UiLabels::close`.
    pub close_label: Option<String>,
    /// The back arrow's name; `None` reads `UiLabels::back`.
    pub back_label: Option<String>,
    /// Per-slot restyles.
    pub styles: DialogPresenterSlotStyles,
}

impl Default for SheetOptions {
    fn default() -> Self {
        Self {
            scrim: true,
            outside_press: true,
            header: true,
            close_label: None,
            back_label: None,
            styles: Default::default(),
        }
    }
}

/// What [`full_screen_with`] can change. It has no scrim and nothing outside
/// it.
#[derive(Clone)]
pub struct FullScreenOptions {
    /// Draw the header row (default on).
    pub header: bool,
    /// The close button's name; `None` reads `UiLabels::close`.
    pub close_label: Option<String>,
    /// The back arrow's name; `None` reads `UiLabels::back`.
    pub back_label: Option<String>,
    /// Per-slot restyles.
    pub styles: PlainPresenterSlotStyles,
}

impl Default for FullScreenOptions {
    fn default() -> Self {
        Self {
            header: true,
            close_label: None,
            back_label: None,
            styles: Default::default(),
        }
    }
}

/// A card over a scrim: focus trapped, `Role::Dialog` named by the screen's
/// title, the width and height of [`ModalOptions`].
///
/// Build it once and clone it into every route that should share the card.
pub fn modal(options: ModalOptions) -> Presenter {
    let ModalOptions {
        width,
        max_height,
        presentation,
        scrim,
        outside_press,
        header,
        close_label,
        back_label,
        styles,
    } = options;
    let header_look = header.then(|| {
        DialogPresenterStyles::header()
            .overridden(styles.header.as_ref())
            .into_style_application()
    });
    dialog(Dialog {
        presentation,
        width: Some(width),
        max_height: Some(max_height),
        scrim,
        outside_press,
        header_look: Rc::new(move || header_look.clone()),
        close_label,
        back_label,
        surface: styles.surface,
        backdrop: styles.backdrop,
    })
}

/// A bottom sheet, up to 78% of the safe height and as wide as the window up
/// to 560. It has no grabber: it can't be dragged.
pub fn sheet() -> Presenter {
    sheet_with(SheetOptions::default())
}

/// [`sheet`] with options.
pub fn sheet_with(options: SheetOptions) -> Presenter {
    let SheetOptions {
        scrim,
        outside_press,
        header,
        close_label,
        back_label,
        styles,
    } = options;
    let header_look = header.then(|| {
        DialogPresenterStyles::header()
            .overridden(styles.header.as_ref())
            .into_style_application()
    });
    dialog(Dialog {
        presentation: ModalPresentation::Sheet,
        width: None,
        max_height: None,
        scrim,
        outside_press,
        header_look: Rc::new(move || header_look.clone()),
        close_label,
        back_label,
        surface: styles.surface,
        backdrop: styles.backdrop,
    })
}

/// The whole window, safe areas and keyboard handled by `Modal`.
pub fn full_screen() -> Presenter {
    full_screen_with(FullScreenOptions::default())
}

/// [`full_screen`] with options.
pub fn full_screen_with(options: FullScreenOptions) -> Presenter {
    let FullScreenOptions {
        header,
        close_label,
        back_label,
        styles,
    } = options;
    let header_look = header.then(|| {
        PlainPresenterStyles::header()
            .overridden(styles.header.as_ref())
            .into_style_application()
    });
    dialog(Dialog {
        presentation: ModalPresentation::FullScreen,
        width: None,
        max_height: None,
        scrim: true,
        outside_press: true,
        header_look: Rc::new(move || header_look.clone()),
        close_label,
        back_label,
        surface: styles.surface,
        backdrop: None,
    })
}

struct Dialog {
    presentation: ModalPresentation,
    width: Option<f32>,
    max_height: Option<f32>,
    scrim: bool,
    outside_press: bool,
    header_look: Rc<dyn Fn() -> Option<runtime_core::StyleApplication>>,
    close_label: Option<String>,
    back_label: Option<String>,
    surface: Option<SlotOverride>,
    backdrop: Option<SlotOverride>,
}

fn dialog(dialog: Dialog) -> Presenter {
    let exit = modal_exit_ms(dialog.presentation);
    Presenter::new(move |presented: Presented| dialog.draw(presented)).exit_ms(exit)
}

impl Dialog {
    /// Modal's slots, with the body flush (the screen brings its own
    /// gutters) and the app's overrides on top.
    fn modal_styles(&self) -> ModalSlotStyles {
        let flush = StyleRules {
            padding_top: px(0.0),
            padding_right: px(0.0),
            padding_bottom: px(0.0),
            padding_left: px(0.0),
            row_gap: px(0.0),
            column_gap: px(0.0),
            ..Default::default()
        };
        let mut styles = ModalSlotStyles::default().body(flush);
        styles.surface = self.surface.clone();
        styles.backdrop = if self.scrim {
            self.backdrop.clone()
        } else {
            let clear = StyleRules {
                background: Some(Tokenized::Literal(Color("transparent".into()))),
                ..Default::default()
            };
            Some(match &self.backdrop {
                Some(app) => app.map_rules(|rules| rules.clone().merge(&clear)),
                None => clear.into(),
            })
        };
        styles
    }

    fn draw(&self, presented: Presented) -> runtime_core::Element {
        let words = Words::resolve(&self.close_label, &self.back_label);
        let header_look = self.header_look.clone();
        let content = {
            let presented = presented.clone();
            ModalContent(Rc::new(move || {
                let (presented, header, words) = (presented.clone(), header_look(), words.clone());
                ui! { SurfaceContent(presented = presented, header = header, words = words) }
            }))
        };
        let styles = self.modal_styles();
        // Inert rather than unset: unset would fall back to dismissing.
        let press: Option<Rc<dyn Fn()>> =
            (!self.outside_press).then(|| Rc::new(|| {}) as Rc<dyn Fn()>);
        let name = surface_name(&presented);
        let (open, dismiss, back) = (
            presented.open,
            presented.dismiss.clone(),
            presented.back.clone(),
        );
        let at_rest = !presented.enter;
        let (presentation, max_height) = (self.presentation, self.max_height);
        // A sheet takes its own width; `Modal` ignores this one for it.
        let width = self.width.unwrap_or(MODAL_WIDTH);
        // `dismissable` stays at its default: `Modal` reads it once per
        // open, and a screen can lock Back later. `Presented`'s handlers do
        // nothing while it is locked.
        ui! {
            Modal(
                open = open,
                content = content,
                presentation = presentation,
                width = width,
                max_height = max_height,
                scrolls = false,
                fill = true,
                mount_at_rest = at_rest,
                on_dismiss = Some(dismiss),
                on_back = Some(back),
                on_backdrop_press = press,
                accessibility_label = name,
                styles = styles,
            )
        }
    }
}
