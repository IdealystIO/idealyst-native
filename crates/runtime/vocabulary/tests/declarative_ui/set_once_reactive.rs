// set_once_reactive: `autofocus` is read once, when the input mounts, so a
// handle given to it would be fixed at its first value.
use runtime_macros::{component, ui};
#[allow(unused_imports)]
use runtime_vocabulary::glue::*;

#[component(declarative)]
pub fn Search(focused: bool) -> Element {
    ui! { text_input(autofocus = focused) }
}

fn main() {}
