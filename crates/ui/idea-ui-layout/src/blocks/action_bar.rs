//! [`ActionBar`] — a screen's closing actions (rule `action-bar`).

use std::rc::Rc;

use idea_ui::{tone, typography_kind, variant, Button, ButtonVariant, ToneRef, Typography};
use runtime_core::Tokens as _;
use runtime_core::{
    component, rx, stylesheet, ui, AlignItems, Element, FlexDirection, FlexWrap, IdealystSchema, JustifyContent,
    Length, Overflow, PointerEvents, Position, SafeAreaSides,
};

use crate::width::is_phone;
use crate::overlay::{VerbPress, VerbTrigger};
use crate::Action;
use crate::LayoutTheme;

/// The most verbs an [`ActionBar`] holds beside its primary; one more
/// belongs in the header's ⋮.
pub const ACTION_BAR_MAX_SECONDARY: usize = 2;

/// The narrowest the note sits beside the verbs: about four words a
/// line. Below it the note wraps onto a line of its own above them.
pub const ACTION_BAR_NOTE_MIN: f32 = 240.0;

/// How an [`ActionBar`]'s verbs sit on a phone. From `Sm` up they are
/// one right-aligned row either way.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, IdealystSchema)]
pub enum PhoneActions {
    /// Full width and stacked, the primary first, where the thumb starts.
    #[default]
    Stacked,
    /// One row across the width, the primary last and twice the width of
    /// each other verb: a walk's Back / Skip / Next, read as a line.
    Row,
}

#[runtime_core::props]
#[derive(IdealystSchema, Default)]
pub struct ActionBarProps {
    /// The verb the screen is for. At most one.
    #[prop(static)]
    pub primary: Option<Action>,
    /// At most [`ACTION_BAR_MAX_SECONDARY`] others.
    #[prop(static)]
    pub secondary: Vec<Action>,
    /// Pinned to the foot of a [`Flow`](crate::Flow) or a decision
    /// screen: a rule above it, on the page's surface. A pinned bar stays
    /// at the screen's foot while the keyboard is up, under it.
    #[prop(static)]
    pub pinned: bool,
    /// A sentence at the bar's start saying what the primary records. A
    /// phone has no room for it and draws the verbs alone.
    #[prop(static)]
    pub note: Option<String>,
    /// How the verbs sit on a phone. Default [`PhoneActions::Stacked`].
    #[prop(static)]
    pub phone: PhoneActions,
}

/// A screen's closing actions: right-aligned with the primary last from
/// `Sm` up, after the `note` if there is one. On a phone, full width and
/// stacked with the primary first, where the thumb starts — or, with
/// `phone = PhoneActions::Row`, one row with the primary last and widest.
///
/// Keyboard focus follows what is drawn at every width (WCAG 2.4.3): the
/// verbs are built in the order they appear, so Tab goes down the phone's
/// stack from the primary, and left to right along a row, ending on the
/// primary. The stack and the row draw the verbs in opposite orders, so
/// crossing `Sm` rebuilds the bar in the other order rather than
/// reversing it with the layout (`row-reverse` moves the drawing and
/// leaves focus in the old order).
///
/// ```ignore
/// ActionBar(
///     primary = Some(Action::new("Approve", approve).busy(busy)),
///     secondary = vec![Action::new("Send back", send_back)],
///     pinned = true,
/// )
/// ```
/// An action bar's verb button — the primary filled, the others outlined,
/// each a whole row's width on a phone — pressing as [`VerbTrigger`] says.
///
/// A [`glyph`](Action::glyph) verb is its glyph alone here too.
fn bar_verb(a: Action, primary: bool) -> Rc<dyn Fn(VerbPress) -> Element> {
    if a.glyph && a.icon.is_some() {
        return crate::page::glyph_verb(a);
    }
    Rc::new(move |p: VerbPress| {
        let a = a.clone();
        let fallback: ToneRef = if primary { tone::Primary.into() } else { tone::Neutral.into() };
        let look: ButtonVariant = if primary { variant::Filled.into() } else { variant::Outlined.into() };
        ui! {
            Button(
                label = a.label.clone(),
                on_click = p.on_click.clone(),
                activation = p.activation,
                bind_to = p.bind_to,
                tone = a.tone.clone().unwrap_or(fallback),
                variant = look,
                loading = a.busy_now(),
                disabled = a.disabled_now(),
                block = rx!(is_phone()),
                leading_icon = a.icon,
                test_id = a.test_id,
            )
        }
    })
}

#[component]
pub fn ActionBar(props: &ActionBarProps) -> Element {
    // Buttons: separators skipped, sections' verbs in their place.
    let secondary = Action::buttons(&props.secondary);
    debug_assert!(
        secondary.len() <= ACTION_BAR_MAX_SECONDARY,
        "rule `action-bar`: a fourth action goes in the header's menu",
    );
    let primary = props.primary.clone();
    let note = props.note.clone();
    let in_row = props.phone == PhoneActions::Row;
    let bar_style = move || {
        ActionBarRow()
            .phone(if in_row { ActionBarRowPhone::Row } else { ActionBarRowPhone::Stacked })
            .into_style_application()
    };
    // Each verb's share of a phone's row; nothing from `Sm`, where the
    // verbs take their own width. Read live, so crossing `Sm` restyles.
    let share = move |weight: ActionBarSlotShare| {
        move || {
            ActionBarSlot()
                .share(if in_row && is_phone() { weight } else { ActionBarSlotShare::None })
                .into_style_application()
        }
    };
    // The phone's stack (primary on top) and the row (primary on the
    // right) draw the verbs in opposite orders, and focus follows the
    // source, so each form is built in its own order.
    let stack_form = {
        let (primary, secondary) = (primary.clone(), secondary.clone());
        move || {
            ui! {
                view(style = bar_style) {
                    if let Some(a) = primary.clone() {
                        view(style = share(ActionBarSlotShare::Primary)) {
                            VerbTrigger(action = a.clone(), trigger = bar_verb(a.clone(), true))
                        }
                    }
                    for a in secondary.iter(), key = a.label.clone() {
                        view(style = share(ActionBarSlotShare::Other)) {
                            VerbTrigger(action = a.clone(), trigger = bar_verb(a.clone(), false))
                        }
                    }
                }
            }
        }
    };
    // The verbs' group fills a phone's row, where the verbs share its
    // width; elsewhere it is the verbs' own width. Read live, like `share`.
    let verbs_style = move || {
        ActionBarVerbs()
            .fill(if in_row && is_phone() { ActionBarVerbsFill::On } else { ActionBarVerbsFill::Off })
            .into_style_application()
    };
    let row_form = move || {
        ui! {
            view(style = bar_style) {
                // The note leads the row: drawn at its start, read first.
                if let Some(note) = note.clone() {
                    view(style = ActionBarNote()) {
                        Typography(content = note, kind = typography_kind::BodySm, muted = true)
                    }
                }
                // One group, so a bar too narrow for the note beside the
                // verbs wraps them onto the next line together.
                view(style = verbs_style) {
                    // The first secondary stands next to the primary, so
                    // the others come in reverse ahead of it.
                    for a in secondary.iter().rev(), key = a.label.clone() {
                        view(style = share(ActionBarSlotShare::Other)) {
                            VerbTrigger(action = a.clone(), trigger = bar_verb(a.clone(), false))
                        }
                    }
                    if let Some(a) = primary.clone() {
                        view(style = share(ActionBarSlotShare::Primary)) {
                            VerbTrigger(action = a.clone(), trigger = bar_verb(a.clone(), true))
                        }
                    }
                }
            }
        }
    };
    // Tracked: crossing `Sm` swaps the form. A row asked for on a phone is
    // the row form at every width.
    let row = ui! {
        if !in_row && is_phone() {
            stack_form()
        } else {
            row_form()
        }
    };
    if props.pinned {
        // The bar's surface runs to the screen's bottom edge and its
        // verbs stand clear of the home indicator. While the keyboard is
        // up the bar stays at that edge, under the keyboard, and gives its
        // space to the content: riding on the keyboard, it reads as the
        // next thing to type into.
        // The fold is a view of its own around the bar: the bottom inset
        // is padding on the bar, and padding holds a box open against a
        // zero height, so the clip has to sit outside it.
        let keyboard = runtime_core::keyboard_inset();
        let fold_style = move || {
            ActionBarFold()
                .keyboard(if keyboard.get().is_visible() {
                    ActionBarFoldKeyboard::Up
                } else {
                    ActionBarFoldKeyboard::Down
                })
                .into_style_application()
        };
        ui! {
            view(style = fold_style) {
                view(style = ActionBarPinned(), safe_area = SafeAreaSides::BOTTOM) { row }
            }
        }
    } else {
        row
    }
}

stylesheet! {
    // A stretched column on a phone, the primary first. From `sm` a row
    // packed to the trailing edge, the primary last in the source and so
    // rightmost, the others stepping left of it. A plain `Row`, never
    // `RowReverse`: focus follows the source, so the source is in the
    // order drawn (see `ActionBar`). `sm` apart: two forms of one decision.
    ActionBarRow<idea_ui::IdeaThemeRef> {
        base(t) {
            flex_direction: FlexDirection::Column,
            align_items: AlignItems::Stretch,
            gap: t.spacing.sm(),
        }
        // A phone's arrangement. `row` is the `sm` row's own values, so
        // it reads the same whichever of the two the cascade puts last.
        variant phone {
            #[default]
            stacked(_t) {}
            row(_t) {
                flex_direction: FlexDirection::Row,
                flex_wrap: FlexWrap::Wrap,
                align_items: AlignItems::Center,
                justify_content: JustifyContent::FlexEnd,
            }
        }
        // A bar too narrow for the note beside the verbs wraps the verbs'
        // group onto a line of its own BELOW the note (first in the
        // source) rather than squeezing the note into a sliver.
        breakpoint sm(_t) {
            flex_direction: FlexDirection::Row,
            flex_wrap: FlexWrap::Wrap,
            align_items: AlignItems::Center,
            justify_content: JustifyContent::FlexEnd,
        }
    }
}

stylesheet! {
    // The row form's verbs, in reading order, the primary last. Never
    // shrinks: a bar too narrow for it and the note wraps it whole.
    ActionBarVerbs<idea_ui::IdeaThemeRef> {
        base(t) {
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::Center,
            justify_content: JustifyContent::FlexEnd,
            gap: t.spacing.sm(),
            flex_shrink: 0.0,
        }
        // A phone's row: the group takes the whole width for the verbs'
        // shares to divide.
        variant fill {
            #[default]
            off(_t) {}
            on(_t) {
                flex_grow: 1.0,
                flex_shrink: 1.0,
                min_width: Length::Px(0.0),
            }
        }
    }
}

stylesheet! {
    // A verb's seat. In a phone's row the primary takes two shares of the
    // width and each other verb one; elsewhere the seat is its verb.
    ActionBarSlot<idea_ui::IdeaThemeRef> {
        base(_t) {
            flex_direction: FlexDirection::Column,
        }
        variant share {
            #[default]
            none(_t) {}
            primary(_t) {
                flex_grow: 2.0,
                flex_basis: Length::Px(0.0),
                min_width: Length::Px(0.0),
            }
            other(_t) {
                flex_grow: 1.0,
                flex_basis: Length::Px(0.0),
                min_width: Length::Px(0.0),
            }
        }
    }
}

stylesheet! {
    // Around a pinned bar: folds it to nothing while the keyboard is up.
    ActionBarFold<idea_ui::IdeaThemeRef> {
        base(_t) {
            flex_direction: FlexDirection::Column,
            flex_shrink: 0.0,
        }
        variant keyboard {
            #[default]
            down(_t) {}
            up(_t) {
                max_height: Length::Px(0.0),
                overflow: Overflow::Hidden,
            }
        }
    }
}

stylesheet! {
    ActionBarPinned<idea_ui::IdeaThemeRef> {
        base(t) {
            flex_direction: FlexDirection::Column,
            flex_shrink: 0.0,
            padding_top: t.spacing.md(),
            padding_left: LayoutTheme::tokens().gutter.phone(),
            padding_right: LayoutTheme::tokens().gutter.phone(),
            padding_bottom: t.spacing.md(),
            border_top_width: 1.0,
            border_top_color: t.color.border(),
            background: t.color.surface(),
        }
        breakpoint sm(t) {
            padding_left: LayoutTheme::tokens().gutter.tablet(),
            padding_right: LayoutTheme::tokens().gutter.tablet(),
        }
        breakpoint lg(t) {
            padding_left: LayoutTheme::tokens().gutter.desktop(),
            padding_right: LayoutTheme::tokens().gutter.desktop(),
        }
    }
}

stylesheet! {
    // Gone on a phone: out of flow, invisible and untouchable, since the
    // style vocabulary has no `display: none`. From `sm` it takes what
    // the verbs leave, down to the note's minimum.
    ActionBarNote<idea_ui::IdeaThemeRef> {
        base(_t) {
            flex_direction: FlexDirection::Column,
            position: Position::Absolute,
            opacity: 0.0,
            pointer_events: PointerEvents::None,
        }
        breakpoint sm(_t) {
            position: Position::Relative,
            opacity: 1.0,
            pointer_events: PointerEvents::Auto,
            flex_basis: Length::Px(ACTION_BAR_NOTE_MIN),
            flex_grow: 1.0,
            flex_shrink: 1.0,
            min_width: Length::Px(ACTION_BAR_NOTE_MIN),
        }
    }
}
