// sheet_not_data: a style that is a Rust value, not a sheet slot.
use runtime_macros::{component, ui};
#[allow(unused_imports)]
use runtime_vocabulary::glue::*;

#[component(declarative)]
#[allow(unused_variables)]
pub fn Styled() -> Element {
    ui! { view(style = rules()) }
}

fn rules() -> prelude::StyleRules {
    unimplemented!()
}

fn main() {}
