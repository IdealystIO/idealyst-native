use idealyst::{component, signal, ui, Element};

use crate::examples::look::LookStyles;

/// Adds one twice, in two ways.
#[component]
pub fn TwoWrites() -> Element {
    let count = signal(0);

    let with_set = move || {
        count.set(count.get() + 1);
        // `get` still gives the value from before this handler.
        count.set(count.get() + 1);
    };
    let with_update = move || {
        count.update(|n| n + 1);
        // `update` starts from the value just written.
        count.update(|n| n + 1);
    };

    ui! {
        view(style = LookStyles::column()) {
            text { "{count}" }
            view(style = LookStyles::row()) {
                button(
                    label = "set, twice",
                    on_click = with_set,
                    style = LookStyles::button(),
                )
                button(
                    label = "update, twice",
                    on_click = with_update,
                    style = LookStyles::button(),
                )
            }
        }
    }
}
