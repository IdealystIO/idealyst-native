use runtime_core::Length;
use runtime_core::prelude::*;
use runtime_core::{component, text, ui};

#[component]
pub fn StatusBadge(label: String) -> Element {
    ui! { text(label) }
}

pub fn tab_title(index: usize) -> &'static str {
    match index {
        1 => "Search",
        _ => "Home",
    }
}

pub fn panel_width() -> Length {
    Length::Px(16.0)
}
