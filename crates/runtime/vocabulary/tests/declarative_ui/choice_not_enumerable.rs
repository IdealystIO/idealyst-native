// choice_not_enumerable: a choice prop whose type has no keys.
use runtime_macros::{component, ui};
#[allow(unused_imports)]
use runtime_vocabulary::glue::*;

#[derive(Clone, PartialEq, Default)]
pub enum Size {
    #[default]
    Small,
    Large,
}

#[component(declarative)]
#[allow(unused_variables)]
pub fn Sizing(size: Size) -> Element {
    ui! { view() }
}

fn main() {}
