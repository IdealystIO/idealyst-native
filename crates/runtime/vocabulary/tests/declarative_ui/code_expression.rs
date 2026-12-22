// code_expression: a method call in a prop value.
use runtime_macros::{component, ui};
#[allow(unused_imports)]
use runtime_vocabulary::glue::*;

#[component(declarative)]
#[allow(unused_variables)]
pub fn Labelled(label: String) -> Element {
    ui! { view(test_id = label.get()) }
}

fn main() {}
