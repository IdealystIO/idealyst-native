// sheet_not_data: a `styles` prop that one of the component's own slots
// doesn't apply, so a caller's override of it would be lost.
use runtime_macros::{component, component_styles, ui};
#[allow(unused_imports)]
use runtime_vocabulary::glue::*;

component_styles! {
    pub Tile<()> {
        slot root { base(_t) { padding: 4.0 } }
        slot label { base(_t) { font_size: 12.0 } }
    }
}

#[component(declarative)]
pub fn Tile(label: String, #[prop(static)] styles: TileSlotStyles) -> Element {
    ui! {
        view(style = TileStyles::root().overridden(styles.root.as_ref())) {
            text(style = TileStyles::label()) { label }
        }
    }
}

fn main() {}
