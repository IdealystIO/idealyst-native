// code_expression: a function call in a prop value.
use runtime_macros::{component, ui};
#[allow(unused_imports)]
use runtime_vocabulary::glue::*;

#[component(declarative)]
#[allow(unused_variables)]
pub fn Labelled(label: String) -> Element {
    ui! { view(test_id = make_id("row")) }
}

fn make_id(s: &str) -> String {
    s.to_string()
}

fn main() {}
