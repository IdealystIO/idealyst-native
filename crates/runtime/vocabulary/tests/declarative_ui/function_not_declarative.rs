// function_not_declarative: a handler calling functions no
// `#[declarative_fn]` marks, by name and by path.
use runtime_macros::{component, declarative_fn, ui};
#[allow(unused_imports)]
use runtime_vocabulary::glue::*;

mod actions {
    pub fn save(_id: String) {}
}

#[declarative_fn]
pub fn marked() {}

pub fn close() {}

#[component(declarative)]
pub fn Saver(id: String) -> Element {
    ui! { pressable(on_click = [marked(), close(), actions::save(id)]) }
}

fn main() {}
