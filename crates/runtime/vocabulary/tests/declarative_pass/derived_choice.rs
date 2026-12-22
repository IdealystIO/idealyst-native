// A choice prop typed with a `#[derive(PropControl)]` enum is enumerable,
// in a build without design-live too: the component compiles.
use runtime_macros::{component, ui, PropControl};
#[allow(unused_imports)]
use runtime_vocabulary::glue::*;

#[derive(Clone, Copy, PartialEq, Default, PropControl)]
pub enum Tone {
    #[default]
    Neutral,
    Danger,
}

/// A labelled pill.
#[component(declarative)]
#[allow(unused_variables)]
pub fn Pill(label: String, tone: Tone) -> Element {
    ui! { text { "{label}" } }
}

fn main() {}
