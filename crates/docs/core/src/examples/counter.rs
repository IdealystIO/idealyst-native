use idealyst::{component, signal, ui, Element};

use crate::examples::look::LookStyles;

/// Counts its own presses.
#[component]
pub fn Counter() -> Element {
    let count = signal(0);

    ui! {
        view(style = LookStyles::row()) {
            button(
                label = "Add one",
                on_click = move || count.update(|n| n + 1),
                style = LookStyles::button(),
            )
            text { "Pressed {count} times" }
        }
    }
}
