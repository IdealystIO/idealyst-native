//! Browser tests for a glyph's tint from its OWN style's `color`
//! (`runtime_shared::glyph_tint`): the icon's SVG paints `currentColor` and
//! the spinner's ring `border-top-color: currentColor`, so the class a
//! style mints reaches both, and an explicit `color` prop (an attribute or
//! inline colour) beats it. Web already behaved this way; these pin it as
//! the reference the native backends match. Run as `tests.rs`'s module docs
//! describe (`-- glyph_tint`).

use std::rc::Rc;

use runtime_shared::primitives::activity_indicator::ActivityIndicatorSize;
use runtime_shared::{Color, StyleRules, Tokenized};
use runtime_vocabulary::caps::{ActivityIndicatorOps, IconOps, StyleOps};
use wasm_bindgen_test::*;
use web_glue::JsCast;

use crate::WebBackend;

wasm_bindgen_test_configure!(run_in_browser);

const ICON: runtime_shared::primitives::icon::IconData = runtime_shared::primitives::icon::IconData {
    view_box: (24, 24),
    paths: &["M2 2 L22 22"],
    fill_rule: runtime_shared::primitives::icon::FillRule::NonZero,
    filled: false,
};

fn sheet(color: &str) -> Rc<StyleRules> {
    Rc::new(StyleRules { color: Some(Tokenized::Literal(Color(color.into()))), ..Default::default() })
}

fn mounted(node: &web_glue::dom::Node) -> web_glue::dom::Element {
    let doc = web_glue::dom::window().unwrap().document().unwrap();
    doc.get_element_by_id("app").unwrap().append_child(node).unwrap();
    node.clone().unchecked_into()
}

fn computed(el: &web_glue::dom::Element, prop: &str) -> String {
    let cs = web_glue::dom::window().unwrap().get_computed_style(el).unwrap().unwrap();
    cs.get_property_value(prop).unwrap()
}

#[wasm_bindgen_test]
fn glyph_tint_icon_takes_its_own_sheet_color_and_the_prop_wins() {
    crate::tests::install_mount();
    let mut backend = WebBackend::new("#app");
    let a11y = Default::default();

    let icon = backend.create_icon(&ICON, None, &a11y);
    backend.apply_style(&icon, &sheet("rgb(255, 0, 0)"));
    let el = mounted(&icon);
    assert_eq!(computed(&el, "stroke"), "rgb(255, 0, 0)", "the sheet's colour tints the icon");
    el.remove();

    let held = backend.create_icon(&ICON, Some(&Color("rgb(0, 255, 0)".into())), &a11y);
    backend.apply_style(&held, &sheet("rgb(255, 0, 0)"));
    let el = mounted(&held);
    assert_eq!(computed(&el, "stroke"), "rgb(0, 255, 0)", "the prop beats the sheet");
    el.remove();
}

#[wasm_bindgen_test]
fn glyph_tint_spinner_takes_its_own_sheet_color_and_the_prop_wins() {
    crate::tests::install_mount();
    let mut backend = WebBackend::new("#app");
    let a11y = Default::default();

    let spinner = backend.create_activity_indicator(ActivityIndicatorSize::Small, None, &a11y);
    backend.apply_style(&spinner, &sheet("rgb(255, 0, 0)"));
    let el = mounted(&spinner);
    assert_eq!(computed(&el, "border-top-color"), "rgb(255, 0, 0)", "the sheet's colour tints the spinner");
    el.remove();

    let held = backend.create_activity_indicator(ActivityIndicatorSize::Small, Some(&Color("rgb(0, 255, 0)".into())), &a11y);
    backend.apply_style(&held, &sheet("rgb(255, 0, 0)"));
    let el = mounted(&held);
    assert_eq!(computed(&el, "border-top-color"), "rgb(0, 255, 0)", "the prop beats the sheet");
    el.remove();
}
