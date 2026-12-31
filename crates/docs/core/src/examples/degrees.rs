use idealyst::{component, rx, signal, ui, Element};

use crate::examples::look::LookStyles;

/// A name and a value beside it.
#[component]
fn Reading(name: String, value: String) -> Element {
    ui! {
        view(style = LookStyles::row()) {
            text { name }
            text { value }
        }
    }
}

/// One temperature, read in two units.
#[component]
pub fn Degrees() -> Element {
    let celsius = signal(20);

    ui! {
        view(style = LookStyles::column()) {
            Reading(name = "Celsius", value = rx!(format!("{}°", celsius.get())))
            Reading(
                name = "Fahrenheit",
                value = rx!(format!("{}°", celsius.get() * 9 / 5 + 32)),
            )
            view(style = LookStyles::row()) {
                button(
                    label = "Colder",
                    on_click = move || celsius.update(|c| c - 5),
                    style = LookStyles::button(),
                )
                button(
                    label = "Warmer",
                    on_click = move || celsius.update(|c| c + 5),
                    style = LookStyles::button(),
                )
            }
        }
    }
}
