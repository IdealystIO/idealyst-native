// A declarative component bound to a `component_styles!` whose rules are
// all data compiles: the styles type is `DeclarativeSheets`.
use runtime_macros::{component, component_styles, ui};
#[allow(unused_imports)]
use runtime_vocabulary::glue::*;

component_styles! {
    pub Tile<()> {
        slot root {
            base(_t) { padding: 8.0, background: Color("#fff".into()), flex_direction: FlexDirection::Row }
            variant tone { #[default] neutral(_t) {} danger(_t) { background: Color("#d12c3c".into()) } }
            state hovered(_t) { opacity: 0.9 }
        }
    }
}

#[component(declarative)]
pub fn ToneTile(tone: TileTone) -> Element {
    ui! { view(style = TileStyles::root().set(tone)) }
}

fn main() {}
