// sheet_not_data: the binding is a sheet slot, but the slot's rules are
// code (a function call), so the styles type isn't `DeclarativeSheets`.
use runtime_macros::{component, component_styles, ui};
#[allow(unused_imports)]
use runtime_vocabulary::glue::*;

fn computed_width() -> f32 {
    120.0
}

component_styles! {
    pub Panel<()> {
        slot root { base(_t) { width: computed_width() } }
    }
}

#[component(declarative)]
pub fn Boxed() -> Element {
    ui! { view(style = PanelStyles::root()) }
}

fn main() {}
