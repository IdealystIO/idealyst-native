//! An event has its own unset state, so an `Option` of one is refused.
#![allow(unused_imports)]
use runtime_macros::{component, ui};
use runtime_vocabulary::glue::{Element, Event};

#[component]
fn Chip(remove: Option<Event<()>>) -> Element {
    let _ = remove;
    ui! { view {} }
}

fn main() {}
