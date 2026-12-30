// `styles` and an optional `test_id`, the props every idea-ui component has:
// overrides applied in sibling and nested `if`, `match` and `for` bodies,
// which `ui!` compiles to closures that each own what they read.
use runtime_macros::{component, component_styles, ui};
#[allow(unused_imports)]
use runtime_vocabulary::glue::*;

component_styles! {
    pub Rows<()> {
        slot root { base(_t) { padding: 4.0 } }
        slot row { base(_t) { opacity: 1.0 } variant tone { #[default] calm(_t) {} loud(_t) { opacity: 0.5 } } }
        slot dot { base(_t) { width: 4.0 } }
    }
}

#[component(declarative)]
pub fn Rows(
    open: bool,
    dense: bool,
    #[prop(default = RowsTone::Calm)] tone: RowsTone,
    #[prop(default = vec![], reactive)] rows: Vec<String>,
    #[prop(static)] styles: RowsSlotStyles,
    #[prop(static)] test_id: Option<&'static str>,
) -> Element {
    ui! {
        view(style = RowsStyles::root().overridden(styles.root.as_ref()), test_id = test_id) {
            if open {
                for row in rows, key = row.clone() {
                    view(style = RowsStyles::row().set(tone).overridden(styles.row.as_ref())) {
                        if dense { view(style = RowsStyles::dot().overridden(styles.dot.as_ref())) }
                        text { row.clone() }
                    }
                }
            } else {
                view(style = RowsStyles::row().overridden(styles.row.as_ref()))
            }
            match tone {
                RowsTone::Loud => { view(style = RowsStyles::dot().overridden(styles.dot.as_ref())) }
                _ => {}
            }
            if dense { view(style = RowsStyles::row().overridden(styles.row.as_ref())) }
        }
    }
}

/// No region, so `styles` is used where it is.
#[component(declarative)]
pub fn Flat(#[prop(static)] styles: FlatSlotStyles, #[prop(static)] test_id: Option<String>) -> Element {
    ui! {
        view(style = FlatStyles::root().overridden(styles.root.as_ref()), test_id = test_id) {
            view(style = FlatStyles::root().overridden(styles.root.as_ref()))
        }
    }
}

component_styles! {
    pub Flat<()> { slot root { base(_t) { padding: 4.0 } } }
}

#[allow(dead_code)]
fn used() -> Element {
    let own = FlatSlotStyles::default().root(prelude::StyleRules::default());
    ui! { view { Rows(open = true, test_id = Some("rows")) Flat(styles = own) Rows() } }
}

fn main() {}
