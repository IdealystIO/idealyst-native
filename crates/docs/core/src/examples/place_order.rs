use idealyst::{component, mutation, ui, Concurrency, Element};

use crate::examples::look::LookStyles;
use crate::examples::server;

/// Sends one order, however often it is pressed.
#[component]
pub fn PlaceOrder() -> Element {
    let order = mutation(server::place_order).concurrency(Concurrency::IgnoreWhileBusy);
    let (place, busy, status) = (order.clone(), order.clone(), order);

    ui! {
        view(style = LookStyles::column()) {
            button(
                label = move || if busy.loading() { "Ordering…" } else { "Order tea" },
                on_click = move || place.trigger("tea".into()),
                style = LookStyles::button(),
            )
            text {
                move || match (status.data(), status.error()) {
                    (_, Some(error)) => error,
                    (Some(number), _) => format!("Order {number} is placed"),
                    _ => "Nothing ordered yet".into(),
                }
            }
        }
    }
}
