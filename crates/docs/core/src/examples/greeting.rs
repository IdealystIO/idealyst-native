use idealyst::{component, signal, ui, Element};

use crate::examples::look::LookStyles;

/// Greets whoever is typed in.
#[component]
pub fn Greeting() -> Element {
    let name = signal("Ada".to_string());

    ui! {
        view(style = LookStyles::column()) {
            text_input(
                value = name,
                on_change = move |typed: String| name.set(typed),
                a11y_label = "Your name",
                style = LookStyles::field(),
            )
            text { "Hello, {name}" }
            text {
                move || format!("That is {} letters", name.with(|n| n.chars().count()))
            }
        }
    }
}
