use idealyst::{component, memo, signal, ui, Element};

use crate::examples::look::LookStyles;

/// Asks for a longer name while it is too short.
#[component]
pub fn NameCheck() -> Element {
    let name = signal(String::new());
    let too_short = memo(move || name.with(|n| n.trim().chars().count() < 3));

    ui! {
        view(style = LookStyles::column()) {
            text_input(
                value = name,
                on_change = move |typed: String| name.set(typed),
                placeholder = "Project name",
                a11y_label = "Project name",
                style = LookStyles::field(),
            )
            if too_short {
                text { "Use at least 3 letters" }
            } else {
                text { "Good name" }
            }
            button(
                label = "Create",
                disabled = too_short,
                on_click = || {},
                style = LookStyles::button(),
            )
        }
    }
}
