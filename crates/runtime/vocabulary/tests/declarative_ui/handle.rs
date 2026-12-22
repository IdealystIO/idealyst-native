// handle: an element handle bound in the body.
use runtime_macros::{component, ui};
#[allow(unused_imports)]
use runtime_vocabulary::glue::*;

#[component(declarative)]
#[allow(unused_variables)]
pub fn Bound(r: Ref<ViewHandle>) -> Element {
    ui! { view(bind = r) }
}

fn main() {}
