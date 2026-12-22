//! #3861: `breakpoint` blocks nested inside a `stylesheet!` variant arm.
//! A top-level breakpoint loses to every arm, so an arm whose rules change
//! with width nests its own; they apply in the arm's place.

use runtime_core::*;

stylesheet! {
    ShadeSheet<()> {
        base(_t) { padding_top: 1.0 }
        variant side {
            #[default]
            text_left(_t) {}
            text_right(_t) {
                padding_top: 10.0,
                breakpoint lg { padding_top: 30.0, opacity: 0.5 }
                breakpoint md(_t) { padding_top: 20.0 }
            }
        }
        breakpoint lg(_t) { padding_top: 2.0 }
        state hovered(_t) { padding_top: 77.0 }
    }
}

fn pad(r: &StyleRules) -> f32 {
    match r.padding_top.as_ref().map(|p| p.value().clone()) {
        Some(Length::Px(v)) => v,
        other => panic!("padding {other:?}"),
    }
}

fn resolve(on: &[(&str, &str)]) -> StyleRules {
    let mut vs = VariantSet::default();
    for (a, v) in on {
        vs.0.insert((*a).into(), (*v).into());
    }
    ShadeSheet::sheet().resolve(&vs)
}

#[test]
fn regression_variant_arm_outranks_every_breakpoint_3861_stylesheet_macro() {
    assert_eq!(pad(&resolve(&[("side", "text_right")])), 10.0);
    assert_eq!(pad(&resolve(&[("side", "text_right"), ("__bp_md", "on")])), 20.0);
    let lg = resolve(&[("side", "text_right"), ("__bp_md", "on"), ("__bp_lg", "on")]);
    assert_eq!(pad(&lg), 30.0, "lg over md, mobile-first, though md was written second");
    assert!(lg.opacity.is_some());
    assert_eq!(pad(&resolve(&[("__bp_md", "on"), ("__bp_lg", "on")])), 2.0, "the default arm keeps the top-level block");
    assert_eq!(
        pad(&resolve(&[("side", "text_right"), ("__bp_lg", "on"), ("__state_hovered", "on")])),
        77.0,
        "a state still beats the arm's nested block"
    );
}
