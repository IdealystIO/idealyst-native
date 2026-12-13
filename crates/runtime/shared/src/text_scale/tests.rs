use std::cell::RefCell;
use std::rc::Rc;

use super::*;

/// Shaped like Android 14's nonlinear table: small sizes grow by the
/// whole factor, large ones by a fraction of it (2.0 at 14px, 1.25 at
/// 32px).
fn android14_like(factor: f32) -> TextScaler {
    TextScaler::with_curve(factor, move |size| {
        let extra = (factor - 1.0) * (1.0 - ((size - 14.0).max(0.0) / 24.0)).max(0.0);
        size * (1.0 + extra)
    })
}

fn eff(size: f32, scaler: &TextScaler, scaling: TextScaling, cap: Option<FontScale>) -> f32 {
    effective_font_size(size, scaler, &scaling, cap)
}

const NO_CAP: TextScaling = TextScaling { follow: true, min: None, max: None };

#[test]
fn none_is_the_identity() {
    for size in [1.0, 11.0, 17.0, 64.0] {
        assert_eq!(TextScaler::NONE.scale(size), size);
        assert_eq!(eff(size, &TextScaler::NONE, TextScaling::follow(), None), size);
    }
    assert!(TextScaler::NONE.is_identity());
    assert!(TextScaler::linear(1.0).is_identity());
    assert!(!TextScaler::with_curve(1.0, |s| s).is_identity(), "a curve is never assumed flat");
}

#[test]
fn linear_follows_and_bad_factors_are_one() {
    assert_eq!(eff(15.0, &TextScaler::linear(1.3), NO_CAP, None), 15.0 * 1.3);
    assert_eq!(TextScaler::linear(f32::NAN).factor(), 1.0);
    assert_eq!(TextScaler::linear(-2.0).factor(), 1.0);
    assert_eq!(TextScaler::linear(0.0).factor(), 1.0);
}

#[test]
fn smaller_text_has_no_floor_by_default() {
    assert_eq!(eff(20.0, &TextScaler::linear(0.85), TextScaling::follow(), None), 17.0);
}

#[test]
fn app_max_caps_the_result() {
    let big = TextScaler::linear(3.1);
    assert_eq!(eff(17.0, &big, TextScaling::follow(), None), 34.0, "default max is 2.0");
    assert_eq!(eff(17.0, &big, NO_CAP.max(1.5), None), 25.5);
    assert_eq!(eff(17.0, &big, TextScaling::follow().max(f32::INFINITY), None), 17.0 * 3.1);
}

#[test]
fn app_min_floors_the_result() {
    let small = TextScaler::linear(0.8);
    assert_eq!(eff(20.0, &small, NO_CAP.min(1.0), None), 20.0);
    // A floor above 1 raises text even at the default setting.
    assert_eq!(eff(10.0, &TextScaler::NONE, NO_CAP.min(1.2), None), 12.0);
}

#[test]
fn ceiling_wins_when_floor_and_ceiling_cross() {
    assert_eq!(eff(10.0, &TextScaler::linear(1.0), NO_CAP.min(2.0).max(1.5), None), 15.0);
}

#[test]
fn fixed_ignores_every_bound() {
    let s = TextScaler::linear(2.0);
    assert_eq!(eff(15.0, &s, NO_CAP.min(1.5), Some(FontScale::Fixed)), 15.0);
    assert_eq!(eff(15.0, &s, TextScaling::fixed(), None), 15.0);
    assert_eq!(eff(15.0, &s, TextScaling::fixed().min(3.0), None), 15.0, "fixed() wins over a floor");
}

#[test]
fn per_text_max_only_tightens_the_app() {
    let s = TextScaler::linear(2.0);
    // Tighter than the app's 2.0: binds.
    assert_eq!(eff(10.0, &s, TextScaling::follow(), Some(FontScale::Max(1.3))), 13.0);
    // Looser than the app's 1.5: the app's ceiling holds.
    assert_eq!(eff(10.0, &s, NO_CAP.max(1.5), Some(FontScale::Max(3.0))), 15.0);
    // No app ceiling: the text's own applies.
    assert_eq!(eff(10.0, &s, NO_CAP, Some(FontScale::Max(1.3))), 13.0);
    // The app's floor still applies under a per-text max.
    assert_eq!(eff(10.0, &TextScaler::linear(0.5), NO_CAP.min(0.9), Some(FontScale::Max(1.3))), 9.0);
}

#[test]
fn a_cap_binds_small_text_and_not_large_on_a_curve() {
    let s = android14_like(2.0);
    let caption = eff(14.0, &s, NO_CAP.max(1.5), None);
    let title = eff(32.0, &s, NO_CAP.max(1.5), None);
    assert_eq!(s.scale(14.0), 28.0);
    assert_eq!(caption, 21.0, "the caption hits the cap");
    assert_eq!(title, s.scale(32.0), "the title is under its cap and keeps the curve's size");
    assert!(title < 48.0);
}

#[test]
fn bad_sizes_and_bad_curve_answers_pass_through() {
    let s = TextScaler::linear(2.0);
    assert_eq!(eff(0.0, &s, NO_CAP, None), 0.0);
    assert!(eff(f32::NAN, &s, NO_CAP, None).is_nan());
    let broken = TextScaler::with_curve(2.0, |_| f32::NAN);
    assert_eq!(broken.scale(15.0), 15.0);
}

#[test]
fn scalers_are_equal_by_setting() {
    assert_eq!(TextScaler::linear(1.3), TextScaler::linear(1.3));
    assert_ne!(TextScaler::linear(1.3), TextScaler::linear(1.4));
    assert_eq!(android14_like(1.3), android14_like(1.3));
    assert_ne!(android14_like(1.3), TextScaler::linear(1.3), "a curve and a line differ at the same factor");
}

fn px(v: f32) -> Option<Tokenized<Length>> {
    Some(Tokenized::Literal(Length::Px(v)))
}

#[test]
fn rules_scale_line_height_and_spacing_by_the_size_ratio() {
    let rules = StyleRules {
        font_size: px(15.0),
        line_height: Some(Tokenized::Literal(22.0)),
        letter_spacing: Some(Tokenized::Literal(0.5)),
        ..Default::default()
    };
    let out = scale_text_rules(&rules, &TextScaler::linear(1.4), &NO_CAP, 17.0, TextNode::Any).expect("scaled");
    assert_eq!(out.font_size, px(21.0));
    assert_eq!(out.line_height.unwrap().resolve(), 22.0 * 1.4);
    assert_eq!(out.letter_spacing.unwrap().resolve(), 0.5 * 1.4);
}

#[test]
fn rules_ratio_follows_the_clamp_not_the_raw_setting() {
    let rules = StyleRules {
        font_size: px(10.0),
        line_height: Some(Tokenized::Literal(14.0)),
        font_scale: Some(FontScale::Max(1.3)),
        ..Default::default()
    };
    let out = scale_text_rules(&rules, &TextScaler::linear(2.0), &TextScaling::follow(), 17.0, TextNode::Any).unwrap();
    assert_eq!(out.font_size, px(13.0));
    assert!((out.line_height.unwrap().resolve() - 14.0 * 1.3).abs() < 1e-4);
}

#[test]
fn rules_without_a_size_take_the_ratio_at_the_default_size() {
    let s = android14_like(2.0);
    let rules = StyleRules { line_height: Some(Tokenized::Literal(24.0)), ..Default::default() };
    let out = scale_text_rules(&rules, &s, &NO_CAP, 17.0, TextNode::Any).unwrap();
    assert!(out.font_size.is_none(), "the backend's default size scales itself");
    let ratio = s.scale(17.0) / 17.0;
    assert!((out.line_height.unwrap().resolve() - 24.0 * ratio).abs() < 1e-4);
}

#[test]
fn rules_that_do_not_change_are_none() {
    let text = StyleRules { font_size: px(15.0), ..Default::default() };
    let s = TextScaler::linear(1.5);
    assert!(scale_text_rules(&text, &TextScaler::NONE, &TextScaling::follow(), 17.0, TextNode::Any).is_none());
    assert!(scale_text_rules(&text, &s, &TextScaling::fixed(), 17.0, TextNode::Any).is_none());
    let fixed = StyleRules { font_scale: Some(FontScale::Fixed), ..text.clone() };
    assert!(scale_text_rules(&fixed, &s, &TextScaling::follow(), 17.0, TextNode::Any).is_none());
    let boxy = StyleRules { width: px(100.0), padding_top: px(8.0), ..Default::default() };
    assert!(scale_text_rules(&boxy, &s, &TextScaling::follow(), 17.0, TextNode::Any).is_none(), "only text scales");
    let percent = StyleRules { font_size: Some(Tokenized::Literal(Length::Percent(120.0))), ..Default::default() };
    assert!(scale_text_rules(&percent, &s, &TextScaling::follow(), 17.0, TextNode::Any).is_none());
}

#[test]
fn rules_leave_everything_but_text_alone() {
    let rules = StyleRules { font_size: px(15.0), width: px(100.0), padding_top: px(8.0), ..Default::default() };
    let out = scale_text_rules(&rules, &TextScaler::linear(2.0), &NO_CAP, 17.0, TextNode::Any).unwrap();
    assert_eq!(out.width, px(100.0));
    assert_eq!(out.padding_top, px(8.0));
}

#[test]
fn font_scale_merges_and_keys() {
    let base = StyleRules { font_scale: Some(FontScale::Max(1.3)), ..Default::default() };
    let hover = StyleRules { color: Some(Tokenized::Literal(crate::Color("#fff".into()))), ..Default::default() };
    assert_eq!(base.clone().merge(&hover).font_scale, Some(FontScale::Max(1.3)));
    let fixed = StyleRules { font_scale: Some(FontScale::Fixed), ..Default::default() };
    assert_eq!(base.clone().merge(&fixed).font_scale, Some(FontScale::Fixed));
    assert_ne!(base.content_key(), fixed.content_key());
    assert_ne!(base.content_key(), StyleRules::default().content_key());
    let looser = StyleRules { font_scale: Some(FontScale::Max(1.5)), ..Default::default() };
    assert_ne!(base.content_key(), looser.content_key());
}

#[test]
fn report_force_and_observe() {
    reset_text_scale_for_tests();
    let heard: Rc<RefCell<Vec<f32>>> = Rc::default();
    let h = heard.clone();
    observe_text_scale(move |s| h.borrow_mut().push(s.factor()));

    report_text_scale(TextScaler::linear(1.3));
    report_text_scale(TextScaler::linear(1.3)); // unchanged: silent
    assert_eq!(text_scale().factor(), 1.3);

    force_text_scale(Some(2.0));
    assert_eq!(text_scale().factor(), 2.0);
    report_text_scale(TextScaler::linear(1.1)); // kept for the release
    assert_eq!(text_scale().factor(), 2.0);
    assert_eq!(forced_text_scale(), Some(2.0));

    force_text_scale(None);
    assert_eq!(text_scale().factor(), 1.1, "the release returns to the platform's last report");
    assert_eq!(*heard.borrow(), vec![1.3, 2.0, 1.1]);
    reset_text_scale_for_tests();
}

#[test]
fn a_held_factor_follows_the_installed_curve() {
    reset_text_scale_for_tests();
    force_text_scale(Some(2.0));
    assert_eq!(text_scale(), TextScaler::linear(2.0), "linear without a curve");
    install_text_scaler_for_factor(android14_like);
    force_text_scale(Some(1.5));
    assert_eq!(text_scale(), android14_like(1.5));
    assert!(text_scale().scale(40.0) < 60.0);
    reset_text_scale_for_tests();
}

#[test]
fn a_text_node_without_a_size_gets_the_scaled_default() {
    let color_only = StyleRules { color: Some(Tokenized::Literal(crate::Color("#f00".into()))), ..Default::default() };
    let s = TextScaler::linear(1.5);
    assert!(scale_text_rules(&color_only, &s, &NO_CAP, 17.0, TextNode::Any).is_none(), "a box has no text to scale");
    let out = scale_text_rules(&color_only, &s, &NO_CAP, 17.0, TextNode::Text).expect("a label draws text");
    assert_eq!(out.font_size, px(25.5));
    assert_eq!(out.color, color_only.color);
    // At the default setting nothing is written: an unstyled label keeps
    // the platform's own default font.
    assert!(scale_text_rules(&color_only, &TextScaler::NONE, &NO_CAP, 17.0, TextNode::Text).is_none());
    let fixed = StyleRules { font_scale: Some(FontScale::Fixed), ..Default::default() };
    assert!(scale_text_rules(&fixed, &s, &NO_CAP, 17.0, TextNode::Text).is_none());
}

#[test]
fn runs_scale_their_own_px_size_under_the_cap() {
    let s = TextScaler::linear(2.0);
    assert_eq!(scale_run_size(px(10.0).as_ref(), &s, &NO_CAP, None), px(20.0));
    assert_eq!(scale_run_size(px(10.0).as_ref(), &s, &NO_CAP, Some(FontScale::Max(1.3))), px(13.0));
    assert_eq!(scale_run_size(px(10.0).as_ref(), &s, &NO_CAP, Some(FontScale::Fixed)), None);
    assert_eq!(scale_run_size(None, &s, &NO_CAP, None), None);
    let pct = Some(Tokenized::Literal(Length::Percent(120.0)));
    assert_eq!(scale_run_size(pct.as_ref(), &s, &NO_CAP, None), None);
    assert_eq!(scale_run_size(px(10.0).as_ref(), &TextScaler::NONE, &NO_CAP, None), None);
}
