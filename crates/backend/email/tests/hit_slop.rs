//! Hit slop in a rendered email: an email takes no presses and has no
//! `<head>` to register the web backend's custom properties in, so a style
//! that sets the fields renders as if it had not.

use runtime_shared::{Length, StyleRules, Tokenized};
use runtime_vocabulary::builders::view;

fn html(rules: StyleRules) -> String {
    backend_email::newcore::render_email(|| view().style(rules).build()).html
}

/// A view with the five fields set renders the same inline style as the
/// same view without them: no `--iy-hit-*` property, none of their values.
#[test]
fn an_email_leaves_out_hit_slop() {
    let plain = StyleRules { width: Some(Tokenized::Literal(Length::Px(120.0))), ..Default::default() };
    let slop = StyleRules {
        hit_slop_top: Some(Tokenized::Literal(Length::Px(8.0))),
        hit_slop_right: Some(Tokenized::Literal(Length::Px(8.0))),
        hit_slop_bottom: Some(Tokenized::Literal(Length::Px(8.0))),
        hit_slop_left: Some(Tokenized::Literal(Length::Px(8.0))),
        min_hit_size: Some(Tokenized::Literal(Length::Px(44.0))),
        ..plain.clone()
    };
    let with = html(slop);
    assert!(!with.contains("--iy-hit"), "{with}");
    assert_eq!(with, html(plain));
}
