// #3853, component form: the `{ … }` after `Cta(…)` became a `children`
// prop, and the error named `CtaProps`' missing field, not the cause.
use runtime_macros::{component, ui};
use runtime_vocabulary::glue::Element;

#[component]
fn Cta(label: String) -> Element {
    ui! { text { label } }
}

fn main() {
    let _el: Element = ui! {
        view() {
            Cta(label = "Go".to_string())
            { runtime_core::text("after") }
        }
    };
}
