// shape: a statement before the `ui!` call.
use runtime_macros::{component, ui};
#[allow(unused_imports)]
use runtime_vocabulary::glue::*;

#[component(declarative)]
#[allow(unused_variables)]
pub fn Logged() -> Element {
    println!("built");
    ui! { view() }
}

fn main() {}
