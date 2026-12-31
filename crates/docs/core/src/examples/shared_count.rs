use idealyst::{component, signal, ui, Element, Signal};

use crate::examples::look::LookStyles;

/// Changes a count that belongs to whoever placed it.
#[component]
fn Stepper(count: Signal<i32>) -> Element {
    ui! {
        view(style = LookStyles::row()) {
            button(
                label = "Less",
                on_click = move || count.update(|n| n - 1),
                style = LookStyles::button(),
            )
            button(
                label = "More",
                on_click = move || count.update(|n| n + 1),
                style = LookStyles::button(),
            )
        }
    }
}

/// Orders tickets for two groups, and shows the total.
#[component]
pub fn SharedCount() -> Element {
    let adults = signal(2);
    let children = signal(1);

    ui! {
        view(style = LookStyles::column()) {
            text { "Adults: {adults}" }
            Stepper(count = adults)
            text { "Children: {children}" }
            Stepper(count = children)
            text { move || format!("{} tickets", adults.get() + children.get()) }
        }
    }
}
