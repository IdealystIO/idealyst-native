//! A glyph's tint from its OWN style's `color` in rendered SSR HTML
//! (`runtime_shared::glyph_tint`). The icon's `<svg>` paints
//! `currentColor`, so the `color` its style emits tints it, and an explicit
//! `color` prop is written as the paint attribute, which beats it. Already
//! true here; pinned as half of the rule every backend follows.

use runtime_shared::primitives::icon::{FillRule, IconData};
use runtime_shared::{Color, StyleRules, Tokenized};
use runtime_vocabulary::builders::{icon, view};

const ICON: IconData = IconData { view_box: (24, 24), paths: &["M2 2 L22 22"], fill_rule: FillRule::NonZero, filled: false };

/// The page's class rules (`head_css`, where a style's `color` lands) and
/// its markup.
fn html(build: impl FnOnce() -> runtime_scene::Element) -> String {
    let page = backend_ssr::newcore::render_path("/", build);
    format!("{}\n{}", page.head_css, page.html)
}

fn red() -> StyleRules {
    StyleRules { color: Some(Tokenized::Literal(Color("rgb(255, 0, 0)".into()))), ..Default::default() }
}

#[test]
fn glyph_tint_icon_paints_current_color_under_its_own_sheet() {
    let out = html(|| view().child(icon().data(ICON).style(red())).build());
    assert!(out.contains(r#"stroke="currentColor""#), "{out}");
    assert!(out.contains("rgb(255, 0, 0)"), "the sheet's colour is emitted: {out}");
}

#[test]
fn glyph_tint_icon_prop_beats_its_sheet() {
    let out = html(|| view().child(icon().data(ICON).color(Color("rgb(0, 255, 0)".into())).style(red())).build());
    assert!(out.contains(r#"stroke="rgb(0, 255, 0)""#), "the prop is the paint: {out}");
}
