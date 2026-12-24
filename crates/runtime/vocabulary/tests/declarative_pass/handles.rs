// The handle spellings of spec 9.2's probe cases that carry no event: the
// combinators in `if`, a type-directed `match`, a keyed `for` over a list
// handle, per-axis setters (an on/off axis takes a bool), a prop read
// twice, a slot, and handles into another component's props.
use runtime_macros::{component, component_styles, ui, PropControl};
#[allow(unused_imports)]
use runtime_vocabulary::glue::*;

component_styles! {
    pub Probe<()> {
        slot root {
            base(_t) { padding: 4.0 }
            variant tone { #[default] neutral(_t) {} danger(_t) { opacity: 0.9 } }
            variant active { #[default] off(_t) {} on(_t) { opacity: 0.8 } }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Default, PropControl)]
pub enum Size {
    #[default]
    Sm,
    Md,
}

#[derive(Clone, PartialEq)]
pub struct Tab {
    pub id: String,
    pub label: String,
}

#[component(declarative)]
pub fn Conditions(
    compact: bool,
    checked: bool,
    title: Option<String>,
    size: Size,
    #[prop(required)] glyph: runtime_shared::IconData,
) -> Element {
    ui! {
        view {
            if compact { text { "compact" } } else { text { "roomy" } }
            if compact.not().and(checked) { text { "both" } }
            if title.is_some().not() { text { "untitled" } }
            if size.eq(Size::Md) { text { "medium" } }
            match size { Size::Sm => { text { "small" } } _ => {} }
            icon(data = glyph, size = compact.select(12.0, 16.0))
        }
    }
}

#[component(declarative)]
pub fn Tabs(#[prop(reactive)] items: Vec<Tab>, active: String, tone: ProbeTone) -> Element {
    ui! {
        view(style = ProbeStyles::root().tone(tone)) {
            for tab in items, key = tab.id.clone() {
                view(style = ProbeStyles::root().active(active.eq(tab.id.clone()))) {
                    text { "{tab.label} of {active}" }
                }
            }
            if items.is_empty() { text { "none" } }
        }
    }
}

#[component(declarative)]
pub fn Twice(
    #[prop(default = false)] compact: bool,
    label: String,
    #[prop(required)] glyph: runtime_shared::IconData,
    leading: Option<Element>,
    children: Vec<Element>,
) -> Element {
    ui! {
        view(style = ProbeStyles::root().tone(compact.select(ProbeTone::Danger, ProbeTone::Neutral))) {
            if let Some(leading) = leading { leading }
            text { label }
            text { "Hi {label}" }
            Conditions(compact = compact, checked = compact.not(), title = label, size = Size::Md, glyph = glyph)
            children
        }
    }
}

fn main() {}
