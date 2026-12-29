//! A `#[prop(required)]` slot must be filled.
#![allow(unused_imports)]
use runtime_macros::{component, ui};
use runtime_vocabulary::glue::Element;
use runtime_vocabulary::slot::Slot;

#[component]
fn List(#[prop(required)] row: Slot<u32>) -> Element {
    ui! { view() { row.build(1) } }
}

fn main() {
    let _ = ui! { List() };
}
