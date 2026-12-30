//! `Center` — a container that centers its children on both axes.
//!
//! Equivalent to a `View` with `align_items: center` +
//! `justify_content: center`. Mostly exists so the common case
//! (centering a loading spinner, an empty-state illustration, etc.)
//! doesn't need a one-off stylesheet.

use runtime_core::{component, component_styles, ui, AlignItems, Element, FlexDirection, JustifyContent};

use crate::theme::IdeaThemeRef;

component_styles! {
    /// The styled sections of [`Center`].
    pub Center<IdeaThemeRef> {
        slot root {
            base(_t) {
                flex_direction: FlexDirection::Column,
                align_items: AlignItems::Center,
                justify_content: JustifyContent::Center,
            }
        }
    }
}

/// Renders a container that centers its children on both axes (a `view`
/// with `align_items: center` + `justify_content: center`).
#[component(declarative, children)]
pub fn Center(
    /// Children to center on both axes. Incoming fragments are flattened
    /// into the centered container.
    children: Vec<Element>,
    /// Per-instance slot overrides — one optional override per slot of [`CenterStyles`], layered over that slot's style on this element (after the theme, every restyle and every state).
    #[prop(static)]
    styles: CenterSlotStyles,
) -> Element {
    ui! { view(style = CenterStyles::root().overridden(styles.root.as_ref())) { children } }
}
