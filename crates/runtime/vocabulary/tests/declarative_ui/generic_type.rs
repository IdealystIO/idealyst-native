// generic_type: a generic prop.
use runtime_macros::{component, ui};
#[allow(unused_imports)]
use runtime_vocabulary::glue::*;

#[component(declarative)]
#[allow(unused_variables)]
pub fn Any<T: Clone + 'static>(x: T) -> Element {
    ui! { view() }
}

fn main() {}
