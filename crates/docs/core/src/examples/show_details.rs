use idealyst::{component, signal, ui, Element};

use crate::examples::look::LookStyles;

/// Has a count of its own, made when it is built.
#[component]
fn Details() -> Element {
    let own = signal(0);
    ui! {
        view(style = LookStyles::panel()) {
            text { "My own count: {own}" }
            button(
                label = "Add one",
                on_click = move || own.update(|n| n + 1),
                style = LookStyles::button(),
            )
        }
    }
}

/// Builds the details when they open, and drops them when they close.
#[component]
pub fn ShowDetails() -> Element {
    let open = signal(true);

    ui! {
        view(style = LookStyles::column()) {
            button(
                label = move || if open.get() { "Hide details" } else { "Show details" },
                on_click = move || open.update(|o| !o),
                style = LookStyles::button(),
            )
            if open {
                Details()
            }
        }
    }
}
