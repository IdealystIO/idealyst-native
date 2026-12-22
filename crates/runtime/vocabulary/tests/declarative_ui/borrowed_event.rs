// borrowed_event: a handler borrowing its event.
use runtime_macros::{component, ui};
#[allow(unused_imports)]
use runtime_vocabulary::glue::*;

#[component(declarative)]
#[allow(unused_variables)]
pub fn Paste(#[prop(required)] on_paste: std::rc::Rc<dyn Fn()>) -> Element {
    ui! { text_input(on_paste = move |_e: &PasteEvent| on_paste()) }
}

fn main() {}
