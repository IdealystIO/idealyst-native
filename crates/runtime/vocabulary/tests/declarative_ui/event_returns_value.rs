// event_returns_value: an event prop that answers.
use runtime_macros::{component, ui};
#[allow(unused_imports)]
use runtime_vocabulary::glue::*;

#[component(declarative)]
#[allow(unused_variables)]
pub fn Keys(#[prop(required)] on_key: std::rc::Rc<dyn Fn(u32) -> bool>) -> Element {
    ui! { view() }
}

fn main() {}
