// The state actions' spellings are reserved for pass 2: not a method call,
// not an unmarked function.
use runtime_macros::{component, ui};
#[allow(unused_imports)]
use runtime_vocabulary::glue::*;

#[component(declarative)]
pub fn Opener(open: bool, query: String) -> Element {
    ui! {
        view {
            pressable(on_click = open.toggle())
            text_input(value = query, on_change = query.set(payload))
        }
    }
}

fn main() {}
