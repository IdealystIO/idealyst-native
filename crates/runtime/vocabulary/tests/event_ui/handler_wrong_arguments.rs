//! A handler's call is checked against what it calls.
#![allow(unused_imports)]
use runtime_macros::{component, ui};
use runtime_vocabulary::glue::{Element, Event};

fn count() -> u32 {
    0
}

#[component]
fn Row(change: Event<bool>, moved: Event<(f32, f32)>, picked: Event<bool>) -> Element {
    ui! {
        view {
            pressable(on_click = handler!(change())) {}
            pressable(on_click = handler!(moved(1.0, 2.0, 3.0))) {}
            pressable(on_click = handler!(count())) {}
            toggle(value = true, on_change = handler!([picked, moved]))
        }
    }
}

fn main() {}
