//! [`Dialog`] — a form dialog whose title and verbs stay put while only
//! the body between them scrolls.

use std::rc::Rc;

use icons_lucide::{ARROW_LEFT, X};
use idea_ui::{
    typography_kind, variant, IconButton, IconButtonSize, Modal, ModalPresentation, ModalSection, ModalSlotStyles,
    Typography,
};
use runtime_core::{
    component, empty_absolute_view, rx, stylesheet, ui, AlignItems, Element, FlexDirection, IdealystSchema, Length,
    Reactive, StyleRules, Tokenized,
};

use super::sheet_serves;
use crate::{OptionalSlot, Slot};

/// A [`Dialog`]'s card width where the window has room.
pub const DIALOG_WIDTH: f32 = 520.0;

/// What a [`Dialog`] becomes on a phone. From `Sm` up it is the
/// top-anchored card either way; this picks only the phone form, so the
/// choice lives in the kit and a screen never branches on the width.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Default, IdealystSchema, runtime_core::Remote, runtime_core::PropControl)]
pub enum DialogPhone {
    /// A bottom sheet rising from the bottom edge, leaving a strip of the
    /// page above it. The default: a short form, a confirmation.
    #[default]
    Sheet,
    /// The whole screen: the title and its ✕ (and back arrow) at the top,
    /// the body scrolling in all the height between, and the verbs at the
    /// bottom edge, sitting on the keyboard while it is up. For a long or
    /// multi-step form that a sheet's height would cramp.
    FullScreen,
}

impl DialogPhone {
    /// The `Modal` presentation for this phone form.
    fn presentation(self) -> ModalPresentation {
        match self {
            DialogPhone::Sheet => ModalPresentation::Sheet,
            DialogPhone::FullScreen => ModalPresentation::FullScreen,
        }
    }
}

/// What a [`Dialog`] draws around its body.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Default, IdealystSchema, runtime_core::Remote, runtime_core::PropControl)]
pub enum DialogFrame {
    /// The title and ✕ pinned at the top, the verbs pinned at the foot,
    /// the body scrolling between them. The default.
    #[default]
    Framed,
    /// The surface alone. The body draws its own head, its own scroller
    /// and its own pinned verbs, and the dialog does not scroll it: a
    /// [`Flow`](crate::Flow) with `host = FlowHost::Dialog { … }`, whose
    /// title and verbs change with the step it is on. `title`, `on_back`
    /// and `footer` are not drawn; the ✕ is the body's, and the backdrop
    /// and Escape still close through `on_close`.
    Bare,
}

/// How tall a [`Dialog`]'s card is.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Default, IdealystSchema, runtime_core::Remote, runtime_core::PropControl)]
#[non_exhaustive]
pub enum DialogHeight {
    /// As tall as its body, up to the window's cap, the body scrolling
    /// past that. The default: a form.
    #[default]
    Content,
    /// As tall as the window allows, up to the dialog's `max_height`, and
    /// the whole screen on a phone. The body is not scrolled by the
    /// dialog: it fills the height between the head and the foot, so what
    /// sits in it lays out against that height (a
    /// [`SplitView`](crate::SplitView) of panes, each scrolling itself).
    Fill,
}

/// The presentation a [`Dialog`] opens with: `phone`'s form on a phone (the
/// whole screen for a `Fill` dialog), the top-anchored card from `Sm`.
/// TRACKED on the width, and on `phone` when it is live.
pub(crate) fn dialog_presentation_for(phone: Reactive<DialogPhone>, height: DialogHeight) -> Reactive<ModalPresentation> {
    rx!(match (sheet_serves(), height) {
        (false, _) => ModalPresentation::Top,
        (true, DialogHeight::Fill) => ModalPresentation::FullScreen,
        (true, _) => phone.get().presentation(),
    }).into()
}

#[runtime_core::props]
#[derive(IdealystSchema)]
pub struct DialogProps {
    /// Robot id for the surface and its work. Parts use the same id with a suffix.
    #[prop(static)]
    pub test_id: Option<&'static str>,
    /// Whether the dialog is up. Pass the open-state signal itself; the
    /// dialog stays mounted and plays its exit on `false`.
    pub open: bool,
    /// The title. Live: pass `rx!` to name the record being edited, or
    /// the stage a dialog of stages is on.
    pub title: String,
    /// A back arrow before the title, for a dialog of stages, drawn
    /// while `show_back` says so.
    #[prop(static)]
    pub on_back: Option<Rc<dyn Fn()>>,
    /// Whether the back arrow is drawn now.
    pub show_back: Reactive<bool>,
    /// The header's ✕, the backdrop press and Escape / back: one close.
    #[prop(static)]
    pub on_close: Rc<dyn Fn()>,
    /// The scrolling middle, rebuilt per open.
    #[prop(static)]
    pub body: Slot,
    /// The pinned foot, rebuilt per open: usually a
    /// [`DialogFooter`](super::DialogFooter), with any error line above
    /// it. `None` draws no footer (a read-only dialog).
    #[prop(static)]
    pub footer: OptionalSlot,
    /// The card's width where the window has room.
    #[prop(static)]
    pub width: f32,
    /// What the dialog is on a phone: a bottom sheet (the default) or the
    /// whole screen. From `Sm` up it is the card either way. Read when the
    /// dialog opens.
    pub phone: DialogPhone,
    /// `Bare`: the dialog draws only its surface, for a body that draws
    /// its own head, scroller and verbs (a `Flow` hosted in a dialog).
    #[prop(static)]
    pub frame: DialogFrame,
    /// `Fill`: the card is as tall as the window allows (up to
    /// `max_height`) and the whole screen on a phone, and the body fills
    /// it unscrolled. Default `Content`.
    #[prop(static)]
    pub height: DialogHeight,
    /// The card's tallest, in DIPs, below the window's own cap. `None`
    /// (the default): the window's cap. Read live. The phone's sheet and
    /// full screen ignore it.
    pub max_height: Option<f32>,
}

impl Default for DialogProps {
    fn default() -> Self {
        Self {
            test_id: None,
            open: Reactive::Static(false),
            title: Reactive::Static(String::new()),
            on_back: None,
            show_back: Reactive::Static(false),
            on_close: Rc::new(|| {}),
            body: Slot::default(),
            footer: OptionalSlot::default(),
            width: DIALOG_WIDTH,
            phone: Reactive::Static(DialogPhone::Sheet),
            frame: DialogFrame::Framed,
            height: DialogHeight::Content,
            max_height: Reactive::Static(None),
        }
    }
}

/// A form dialog: the title and ✕ pinned at the top, the verbs pinned at
/// the foot, and only the body between them scrolling (rule `dialogs`).
/// Content-sized below the modal's cap, so a short form is a short card.
///
/// A bottom sheet on a phone, or with `phone = DialogPhone::FullScreen`
/// the whole screen: the header at the top, the body scrolling, the verbs
/// at the bottom edge. With `height = DialogHeight::Fill` the card is as
/// tall as the window allows and the body fills it unscrolled, for panes
/// that scroll themselves (a settings dialog's categories beside the open
/// one):
///
/// ```ignore
/// Dialog(
///     open = open,
///     title = "Settings".to_string(),
///     height = DialogHeight::Fill,
///     max_height = Some(640.0),
///     on_close = close.clone(),
///     body = move || ui! { SplitView(mode = SplitMode::Nav, nav = …, main = …) },
/// )
/// ```
///
/// The rest of the forms: From `Sm` a TOP-anchored card rather than a centred
/// one: a form that grows as it is filled would re-centre on every change
/// and move the field being typed in; anchored at the top it grows
/// downward and nothing above moves.
///
/// ```ignore
/// Dialog(
///     open = open,
///     title = "Edit check-in".to_string(),
///     phone = DialogPhone::FullScreen,
///     on_close = dismiss.clone(),
///     body = move || ui! { FieldGrid(columns = 2_usize) { … } },
///     footer = move || ui! {
///         DialogFooter {
///             Button(label = "Cancel", variant = variant::Ghost, block = dialog_block(), on_click = dismiss.clone())
///             Button(label = "Save", block = dialog_block(), on_click = save.clone())
///         }
///     },
/// )
/// ```
#[component]
pub fn Dialog(props: &DialogProps) -> Element {
    let test_id = props.test_id;
    let open = props.open.clone();
    let title = props.title.clone();
    let on_close = props.on_close.clone();
    let on_back = props.on_back.clone();
    let show_back = props.show_back.clone();
    let body = props.body.clone();
    let dismiss = on_close.clone();
    let fill = props.height == DialogHeight::Fill;
    let presentation = dialog_presentation_for(props.phone.clone(), props.height);
    let max_height = props.max_height.clone();
    // The title names the dialog for assistive tech, read at each open.
    let name = {
        let title = title.clone();
        Reactive::derive(move || Some(title.get()).filter(|t| !t.is_empty()))
    };
    if props.frame == DialogFrame::Bare {
        return ui! {
            Modal(
                test_id = test_id,
                open = open,
                presentation = presentation,
                on_dismiss = Some(dismiss.clone()),
                width = props.width,
                styles = bare_body(),
                scrolls = false,
                fill = fill,
                max_height = max_height,
                accessibility_label = name,
                content = move || body.build(),
            )
        };
    }
    let header = move || {
        ui! {
            DialogHeadRow(
                title = title.clone(),
                on_back = on_back.clone(),
                show_back = show_back.clone(),
                on_close = on_close.clone(),
            )
        }
    };
    // A read-only dialog has no foot at all, not an empty ruled strip.
    let footer: ModalSection = match props.footer.0.clone() {
        Some(foot) => (move || {
            let foot = foot();
            ui! { view(style = DialogFoot()) { foot } }
        })
        .into(),
        None => Default::default(),
    };
    ui! {
        Modal(
            test_id = test_id,
            open = open,
            presentation = presentation,
            on_dismiss = Some(dismiss.clone()),
            width = props.width,
            styles = section_bleed(),
            header = header,
            content = move || body.build(),
            footer = footer,
            scrolls = !fill,
            fill = fill,
            max_height = max_height,
            accessibility_label = name,
        )
    }
}

#[runtime_core::props]
#[derive(IdealystSchema)]
pub(crate) struct DialogHeadRowProps {
    /// The title.
    pub title: String,
    /// The back arrow's press, for a dialog of stages.
    #[prop(static)]
    pub on_back: Option<Rc<dyn Fn()>>,
    /// Whether the back arrow is drawn now.
    pub show_back: Reactive<bool>,
    /// The ✕.
    #[prop(static)]
    pub on_close: Rc<dyn Fn()>,
}

impl Default for DialogHeadRowProps {
    fn default() -> Self {
        Self {
            title: Reactive::Static(String::new()),
            on_back: None,
            show_back: Reactive::Static(false),
            on_close: Rc::new(|| {}),
        }
    }
}

/// A dialog's head row: the back arrow when asked for, the title, and the
/// ✕ hard right. `Dialog` draws it in its pinned header; a `Flow` hosted in
/// a bare dialog draws the same row at the top of its own column.
///
/// ```ignore
/// DialogHeadRow(title = "Check in".to_string(), on_close = close.clone())
/// ```
#[component]
pub(crate) fn DialogHeadRow(props: &DialogHeadRowProps) -> Element {
    let heading = props.title.clone();
    let show_back = props.show_back.clone();
    let on_back = props.on_back.clone();
    let on_close = props.on_close.clone();
    ui! {
        view(style = DialogHead()) {
            if let Some(back) = on_back.clone() {
                match show_back.get() {
                    true => {
                        IconButton(
                            icon = Some(ARROW_LEFT),
                            variant = variant::Ghost,
                            // The ✕'s size: the row is as tall as its
                            // tallest child, so a larger arrow would move
                            // the title when it appears.
                            size = IconButtonSize::Sm,
                            label = Some(crate::layout_labels().back.clone()),
                            on_click = back.clone(),
                        )
                    }
                    false => { empty_absolute_view() }
                }
            }
            view(style = DialogTitle()) {
                Typography(content = heading, kind = typography_kind::H3)
            }
            IconButton(
                icon = Some(X),
                variant = variant::Ghost,
                size = IconButtonSize::Sm,
                label = Some(crate::layout_labels().close.clone()),
                on_click = on_close.clone(),
            )
        }
    }
}

/// A bare dialog's body slot with its padding and gap zeroed: the body
/// draws its own edges.
pub(super) fn bare_body() -> ModalSlotStyles {
    let zero = || Some(Tokenized::Literal(Length::Px(0.0)));
    ModalSlotStyles::default().body(StyleRules {
        padding_top: zero(),
        padding_right: zero(),
        padding_bottom: zero(),
        padding_left: zero(),
        gap: zero(),
        ..Default::default()
    })
}

/// The modal's header and footer slots with their own padding and gap
/// zeroed: the head and foot below carry a dialog's density (`md`
/// vertical, `lg` across). The slots keep their hairlines.
pub(super) fn section_bleed() -> ModalSlotStyles {
    let zero = || Some(Tokenized::Literal(Length::Px(0.0)));
    let bled = || StyleRules {
        padding_top: zero(),
        padding_right: zero(),
        padding_bottom: zero(),
        padding_left: zero(),
        gap: zero(),
        ..Default::default()
    };
    ModalSlotStyles::default().header(bled()).footer(bled())
}

stylesheet! {
    // The title, then the ✕ hard right.
    DialogHead<idea_ui::IdeaThemeRef> {
        base(t) {
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::Center,
            gap: t.spacing.sm(),
            padding_horizontal: t.spacing.lg(),
            padding_vertical: t.spacing.md(),
        }
    }
}

stylesheet! {
    // Takes the row's width so a long title wraps instead of pushing the
    // ✕ off the card.
    DialogTitle<idea_ui::IdeaThemeRef> {
        base(_t) {
            flex_grow: 1.0,
            flex_shrink: 1.0,
            min_width: Length::Px(0.0),
        }
    }
}

stylesheet! {
    // The verbs. Never scrolls: Save is always where the reader left it.
    pub(super) DialogFoot<idea_ui::IdeaThemeRef> {
        base(t) {
            flex_direction: FlexDirection::Column,
            gap: t.spacing.sm(),
            padding_horizontal: t.spacing.lg(),
            padding_vertical: t.spacing.md(),
        }
    }
}
