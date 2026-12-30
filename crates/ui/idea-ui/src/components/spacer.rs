//! `Spacer` — an empty flex item that grows to fill available space.
//!
//! Use it inside a row `Stack` to push siblings to opposite ends
//! without computing margins:
//!
//! ```ignore
//! ui! {
//!     Stack(axis = StackAxis::Row) {
//!         Typography(content = "Title".to_string(), kind = TypographyKind::H1)
//!         Spacer()
//!         Pressable(label = "Save".to_string(), on_click = on_save)
//!     }
//! }
//! ```

use runtime_core::{component, component_styles, ui, Element};

use crate::theme::IdeaThemeRef;

component_styles! {
    /// The styled sections of [`Spacer`].
    pub Spacer<IdeaThemeRef> {
        slot root {
            base(_t) {
                flex_grow: 1.0,
            }
        }
    }
}

/// An empty `flex-grow: 1` item. Drop it between siblings in a row/
/// column `Stack` to push them to opposite ends without computing
/// margins.
#[component(declarative)]
pub fn Spacer(
    /// Per-instance slot overrides — one optional override per slot of [`SpacerStyles`], layered over that slot's style on this element (after the theme, every restyle and every state).
    #[prop(static)]
    styles: SpacerSlotStyles,
) -> Element {
    ui! { view(style = SpacerStyles::root().overridden(styles.root.as_ref())) {} }
}
