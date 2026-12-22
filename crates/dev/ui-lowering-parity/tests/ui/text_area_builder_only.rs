// `code_mode` is a no-argument setter: the error says to write `wrap = false`.
use runtime_macros::ui;
use runtime_vocabulary::glue::Element;

fn main() {
    let _el: Element = ui! {
        text_area(code_mode = true)
    };
}
