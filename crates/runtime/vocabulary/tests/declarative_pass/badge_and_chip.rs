// Spec 9.2's Badge (without its event) and Chip: an optional handle in
// `if let`, handles in text, an axis and a primitive prop, and a `let` of a
// combinator.
use runtime_macros::{component, component_styles, ui};
use runtime_shared::IconData;
#[allow(unused_imports)]
use runtime_vocabulary::glue::*;

component_styles! {
    pub Badge<()> {
        slot root {
            base(_t) { padding: 4.0 }
            variant tone { #[default] neutral(_t) {} danger(_t) { opacity: 0.9 } }
        }
        slot label { base(_t) { font_size: 12.0 } }
    }
}

component_styles! {
    pub Chip<()> {
        slot root {
            base(_t) { padding: 4.0 }
            variant size { sm(_t) { padding: 2.0 } #[default] md(_t) {} }
        }
    }
}

/// A small status or count pill.
#[component(declarative)]
pub fn Badge(
    #[prop(default = "")] label: String,
    #[prop(default = BadgeTone::Neutral)] tone: BadgeTone,
    icon: Option<IconData>,
) -> Element {
    ui! {
        view(style = BadgeStyles::root().set(tone)) {
            if let Some(icon) = icon { icon(data = icon, size = 14.0) }
            text(style = BadgeStyles::label()) { label }
        }
    }
}

#[component(declarative)]
pub fn Chip(#[prop(default = false)] compact: bool, label: String) -> Element {
    let size = compact.select(ChipSize::Sm, ChipSize::Md);
    ui! { view(style = ChipStyles::root().set(size)) { text { label } } }
}

fn main() {}
