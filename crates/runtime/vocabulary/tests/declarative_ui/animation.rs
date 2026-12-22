// animation: an animated value.
use runtime_macros::{component, ui};
#[allow(unused_imports)]
use runtime_vocabulary::glue::*;

#[component(declarative)]
#[allow(unused_variables)]
pub fn Faded() -> Element {
    let a = runtime_vocabulary::animated!(0.0_f32);
    ui! { view() }
}

fn main() {}
