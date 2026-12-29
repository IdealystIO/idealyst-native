//! `args(…)` names every field of a tuple payload, once each.
#![allow(unused_imports)]
use runtime_macros::{component, ui};
use runtime_vocabulary::glue::{Element, Event};

#[component]
fn Pad(#[prop(args(x))] dragged: Event<(f32, f32)>) -> Element {
    let _ = dragged;
    ui! { view {} }
}

#[component]
fn Pad2(#[prop(args(x, x))] dragged: Event<(f32, f32)>) -> Element {
    let _ = dragged;
    ui! { view {} }
}

fn main() {}
