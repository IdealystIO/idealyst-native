//! [`DialogFooter`] — the row of verbs a form dialog ends with.

use runtime_core::{component, component_styles, ui, AlignItems, Element, FlexDirection, JustifyContent};

/// The row a form dialog ends with: Cancel and the verb. A full-width
/// column on a phone and a right-aligned row from `Sm`, by stylesheet,
/// so a rotation restyles the footer and keeps its pressed state.
///
/// Each `Button` inside passes `block = dialog_block()`
/// ([`dialog_block`](super::dialog_block) says why the footer cannot do
/// it for them). The footer adds no bottom padding: the sheet carries
/// the home indicator's inset itself.
///
/// ```ignore
/// DialogFooter {
///     Button(label = "Cancel", variant = variant::Ghost, tone = tone::Neutral,
///            block = dialog_block(), on_click = dismiss.clone())
///     Button(label = "Save", loading = busy, block = dialog_block(), on_click = save.clone())
/// }
/// ```
#[component(declarative, children)]
pub fn DialogFooter(
    /// The dialog's verbs in reading order: the way out first, the verb
    /// last. In the sheet form this is a column, so the last child is
    /// the one nearest the thumb.
    children: Vec<Element>,
) -> Element {
    ui! { view(style = DialogFooterStyles::root()) { children } }
}

component_styles! {
    DialogFooter<idea_ui::IdeaThemeRef> {
        slot root {
            // `sm` apart at both widths: two forms of one decision.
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
