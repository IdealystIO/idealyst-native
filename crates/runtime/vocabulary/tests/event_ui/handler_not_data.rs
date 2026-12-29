//! A handler is data: no closure, no state action yet, no computed payload.
#![allow(unused_imports)]
use runtime_macros::{component, handler, ui};
use runtime_vocabulary::glue::{signal, Element, Event};

#[component]
fn Row(change: Event<bool>) -> Element {
    let open = signal(false);
    ui! {
        view {
            pressable(on_click = handler!(open.toggle())) {}
            pressable(on_click = handler!(move || change.emit(true))) {}
            pressable(on_click = handler!(change(open.get()))) {}
            toggle(value = true, on_change = handler!(change(!payload)))
            Child(on_change = handler!(open.set(payload)))
        }
    }
}

#[component]
fn Child(change: Event<bool>, label: String) -> Element {
    let _ = (change, label);
    ui! { view {} }
}

fn main() {}
