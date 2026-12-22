// A choice prop typed with a `component_styles!` axis is enumerable (its
// keys are the axis values): the component compiles.
use runtime_macros::{component, component_styles, ui};
#[allow(unused_imports)]
use runtime_vocabulary::glue::*;

component_styles! {
    pub Chip<()> {
        slot root {
            base(_t) { color: Color("black".into()) }
            variant tone { #[default] neutral(_t) {} danger(_t) {} }
        }
    }
}

#[component(declarative)]
#[allow(unused_variables)]
pub fn ToneChip(tone: ChipTone) -> Element {
    ui! { view() }
}

fn main() {}
