//! `#[prop(required)]` on an event: a call without `on_submit` is an error.
#![allow(unused_imports)]
use runtime_macros::{component, ui};
use runtime_vocabulary::glue::{Element, Event};

#[component]
fn SignupForm(busy: bool, #[prop(required)] submit: Event<String>) -> Element {
    let _ = (busy, submit);
    ui! { view {} }
}

fn main() {
    let _bound: Element = ui! { SignupForm(on_submit = move |name| drop(name)) };
    let _unbound: Element = ui! { SignupForm(busy = true) };
}
