// impure_let: a `let` that runs code.
use runtime_macros::{component, ui};
#[allow(unused_imports)]
use runtime_vocabulary::glue::*;

#[component(declarative)]
#[allow(unused_variables)]
pub fn Counted() -> Element {
    let n = std::process::id();
    ui! { text { "{n}" } }
}

fn main() {}
