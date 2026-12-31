use idealyst::{component, on_scope_drop, signal, ui, Element, Signal};

use crate::examples::look::LookStyles;

/// Counts itself in when it is built, and out when it goes.
#[component]
fn Visitor(open: Signal<i32>) -> Element {
    open.update(|n| n + 1);
    on_scope_drop(move || open.update(|n| n - 1));
    ui! { text { "Hello" } }
}

/// Shows and hides a visitor.
#[component]
pub fn Visits() -> Element {
    let open = signal(0);
    let shown = signal(false);

    ui! {
        view(style = LookStyles::column()) {
            button(
                label = move || if shown.get() { "Leave" } else { "Enter" },
                on_click = move || shown.update(|s| !s),
                style = LookStyles::button(),
            )
            text { "Visitors: {open}" }
            if shown {
                Visitor(open = open)
            }
        }
    }
}
