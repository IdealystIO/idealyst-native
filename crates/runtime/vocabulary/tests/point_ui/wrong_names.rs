use runtime_macros::{implements, plugin_point};
use runtime_vocabulary::remote::__Element as Element;

#[plugin_point]
pub fn Size(width: i64, height: i64);

// Same types, swapped: compiles as types, would cross into each other.
#[implements(Size, name = "swapped")]
fn Swapped(height: i64, width: i64) -> Element {
    let _ = (height, width);
    runtime_vocabulary::glue::empty_absolute_view()
}

fn main() {}
