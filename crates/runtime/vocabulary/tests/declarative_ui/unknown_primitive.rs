// unknown_primitive: an untagged primitive call as a child.
use runtime_macros::{component, ui};
#[allow(unused_imports)]
use runtime_vocabulary::glue::*;

#[component(declarative)]
#[allow(unused_variables)]
pub fn Portaled() -> Element {
    ui! { view { portal(ui! { view() }) } }
}

fn main() {}
