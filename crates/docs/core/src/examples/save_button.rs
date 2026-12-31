use idealyst::{component, handle, signal, spawn_then_in, ui, Element, ScopeAlive};

use crate::examples::look::LookStyles;
use crate::examples::server;

/// Its handler replaces the very button that was pressed.
#[component]
pub fn SaveButton() -> Element {
    let busy = signal(false);
    let alive = ScopeAlive::current();

    let save = handle(move || {
        busy.set(true);
        spawn_then_in(&alive, server::place_order("tea".into()), move |_| busy.set(false));
    });

    ui! {
        view(style = LookStyles::column()) {
            if busy {
                text { "Saving…" }
            } else {
                button(
                    label = "Save",
                    on_click = save.clone(),
                    style = LookStyles::button(),
                )
            }
        }
    }
}
