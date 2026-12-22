// choice_not_enumerable: a variant whose choice key doesn't read back as
// the variant (`Two_Words` → `two__words` → `TwoWords`) has no key.
use runtime_macros::{component, ui, PropControl};
#[allow(unused_imports)]
use runtime_vocabulary::glue::*;

#[allow(non_camel_case_types)]
#[derive(Clone, Copy, PartialEq, Default, PropControl)]
pub enum Mode {
    #[default]
    One,
    Two_Words,
}

#[component(declarative)]
#[allow(unused_variables)]
pub fn Moded(#[prop(default = Mode::Two_Words)] mode: Mode) -> Element {
    ui! { view() }
}

fn main() {}
