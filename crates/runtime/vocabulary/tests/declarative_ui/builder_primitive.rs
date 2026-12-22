// builder_primitive: a builder chain body.
use runtime_macros::{component, ui};
#[allow(unused_imports)]
use runtime_vocabulary::glue::*;

#[component(declarative)]
#[allow(unused_variables)]
pub fn Built() -> Element {
    view(Vec::new()).into_element()
}

fn main() {}
