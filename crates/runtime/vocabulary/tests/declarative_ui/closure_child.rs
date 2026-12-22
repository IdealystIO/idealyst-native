// closure_child: a closure as a child.
use runtime_macros::{component, ui};
#[allow(unused_imports)]
use runtime_vocabulary::glue::*;

#[component(declarative)]
#[allow(unused_variables)]
pub fn Lazy() -> Element {
    ui! { view { move || ui! { view() } } }
}

fn main() {}
