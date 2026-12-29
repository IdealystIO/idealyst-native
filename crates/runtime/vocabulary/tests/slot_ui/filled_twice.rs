//! A slot is filled once per name.
#![allow(unused_imports)]
use runtime_macros::{component, ui};
use runtime_vocabulary::glue::Element;
use runtime_vocabulary::slot::Slot;

#[component]
fn Card(header: Slot) -> Element {
    ui! { view() { header } }
}

fn main() {
    let _ = ui! {
        Card() {
            slot header {}
            slot header {}
        }
    };
}
