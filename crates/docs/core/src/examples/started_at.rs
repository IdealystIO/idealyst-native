use idealyst::{component, signal, ui, Element};

use crate::examples::look::LookStyles;

/// One line that stays as it was, and one that follows.
#[component]
pub fn StartedAt() -> Element {
    let count = signal(10);
    let first = count.peek();

    ui! {
        view(style = LookStyles::column()) {
            text { "Started at {first}" }
            text { "Now at {count}" }
            button(
                label = "Add one",
                on_click = move || count.update(|n| n + 1),
                style = LookStyles::button(),
            )
        }
    }
}
