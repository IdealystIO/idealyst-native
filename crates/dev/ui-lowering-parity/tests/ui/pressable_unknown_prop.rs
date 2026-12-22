// `pressable` has a prop surface like every primitive: a typo is an error
// naming what it accepts.
use runtime_macros::ui;
use runtime_vocabulary::glue::Element;

fn main() {
    let _el: Element = ui! {
        pressable(on_clik = || {}) {}
    };
}
