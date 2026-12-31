//! [`DialogFooter`] — the row of verbs a form dialog ends with.

use runtime_core::{component, component_styles, ui, AlignItems, Element, FlexDirection, JustifyContent};

/// The row a form dialog ends with: Cancel and the verb. On a phone, up to
/// two children share one row in equal widths, the way out on the left and
/// the verb on the right; three or more stack in a full-width column. From
/// `Sm` it is a right-aligned row. The width switch is the stylesheet's, so
/// a rotation restyles the footer and keeps its pressed state.
///
/// Each `Button` inside passes `block = dialog_block()`
/// ([`dialog_block`](super::dialog_block) says why the footer cannot do
/// it for them). The footer adds no bottom padding: the sheet carries
/// the home indicator's inset itself.
///
/// The count is of the children the footer is given, so an `if` or `match`
/// that draws no button still counts as one: a footer with a conditional
/// third verb stacks even while it is hidden. The footer can't see labels
/// either, so a label too long for half a phone wraps inside its half.
///
/// ```ignore
/// DialogFooter {
///     Button(label = "Cancel", variant = variant::Ghost, tone = tone::Neutral,
///            block = dialog_block(), on_click = dismiss.clone())
///     Button(label = "Save", loading = busy, block = dialog_block(), on_click = save.clone())
/// }
/// ```
#[component(children)]
pub fn DialogFooter(
    /// The dialog's verbs in reading order: the way out first, the verb
    /// last. That is left to right in a row, and in a phone's column the
    /// last child is the one nearest the thumb.
    children: Vec<Element>,
) -> Element {
    // Two equal shares are wide enough for a verb each; a third is not.
    let style = if children.len() > ROW_MAX { DialogFooterStyles::stacked() } else { DialogFooterStyles::root() };
    ui! { view(style = style) { children } }
}

/// The most children a phone's footer draws side by side.
const ROW_MAX: usize = 2;

component_styles! {
    DialogFooter<idea_ui::IdeaThemeRef> {
        // Two sheets and not an axis: a variant's arm beats a breakpoint's,
        // so a `stacked` variant would stay a column from `Sm` too. `sm`
        // apart at both widths: two forms of one decision.
        slot root {
            // A row's `block` buttons are each `width: 100%` and shrink
            // alike, which is what gives them equal widths.
            base(t) {
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Stretch,
                justify_content: JustifyContent::Center,
                gap: t.spacing.sm(),
            }
            breakpoint sm(t) {
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                justify_content: JustifyContent::FlexEnd,
                gap: t.spacing.sm(),
            }
        }
        slot stacked {
            base(t) {
                flex_direction: FlexDirection::Column,
                align_items: AlignItems::Stretch,
                gap: t.spacing.sm(),
            }
            breakpoint sm(t) {
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                justify_content: JustifyContent::FlexEnd,
                gap: t.spacing.sm(),
            }
        }
    }
}
