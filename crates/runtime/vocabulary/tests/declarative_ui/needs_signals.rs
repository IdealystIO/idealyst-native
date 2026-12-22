// needs_signals: a two-way state prop.
use runtime_macros::{component, ui};
#[allow(unused_imports)]
use runtime_vocabulary::glue::*;

#[component(declarative)]
#[allow(unused_variables)]
pub fn Switchy(value: runtime_world::Signal<bool>) -> Element {
    ui! { view() }
}

fn main() {}
