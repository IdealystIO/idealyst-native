use idealyst::{component, signal, ui, Element, ReadSignal, WriteSignal};

use crate::examples::look::LookStyles;

/// Can show the total, and can't change it.
#[component]
fn Total(total: ReadSignal<i32>) -> Element {
    ui! { text { "Total {total}" } }
}

/// Can change the total, and can't read it.
#[component]
fn AddTen(total: WriteSignal<i32>) -> Element {
    ui! {
        button(
            label = "Add ten",
            on_click = move || total.update(|n| n + 10),
            style = LookStyles::button(),
        )
    }
}

/// Holds the signal and gives each child one half.
#[component]
pub fn Totals() -> Element {
    let (total, set_total) = signal(0).split();

    ui! {
        view(style = LookStyles::row()) {
            AddTen(total = set_total)
            Total(total = total)
        }
    }
}
