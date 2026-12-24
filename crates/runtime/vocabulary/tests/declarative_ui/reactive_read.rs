// reactive_read: a prop is a handle, so reading it, or using an operator
// or another method on it, names the combinator to write.
use runtime_macros::{component, ui};
#[allow(unused_imports)]
use runtime_vocabulary::glue::*;

#[component(declarative)]
pub fn Read(label: String) -> Element {
    ui! { view(test_id = label.get()) }
}

#[component(declarative)]
pub fn Negated(checked: bool) -> Element {
    ui! { if !checked { view() } }
}

#[component(declarative)]
pub fn Compared(active: String, tab: String) -> Element {
    ui! { if active == tab { view() } }
}

#[component(declarative)]
pub fn Unset(title: Option<String>) -> Element {
    ui! { if title.is_none() { view() } }
}

#[component(declarative)]
pub fn Picked(compact: bool) -> Element {
    ui! { view(test_id = if compact { "dense" } else { "roomy" }) }
}

fn main() {}
