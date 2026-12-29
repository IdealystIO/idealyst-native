//! `change` is bound as `on_change`, which another prop already is.
#![allow(unused_imports)]
use runtime_macros::{component, ui};
use runtime_vocabulary::glue::{Element, Event};

#[component]
fn Toggle(change: Event<bool>, on_change: Event<bool>) -> Element {
    let _ = (change, on_change);
    ui! { view {} }
}

fn main() {}
