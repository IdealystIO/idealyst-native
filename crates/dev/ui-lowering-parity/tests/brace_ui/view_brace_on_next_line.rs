// #3853: the bullet was meant to be childless and the `{ … }` below it a
// sibling, but the block became the bullet's children: the list text
// rendered inside a 6px `a11y_hidden` dot, with no diagnostic.
use runtime_macros::ui;
use runtime_vocabulary::glue::Element;

fn main() {
    let _el: Element = ui! {
        view() {
            view(a11y_hidden = true)
            { runtime_core::text("item") }
        }
    };
}
