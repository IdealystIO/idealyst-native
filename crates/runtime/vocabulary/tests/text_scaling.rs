//! The OS text size at the vocabulary's style apply seam
//! (`runtime_vocabulary::text_scaling`), against host-mock: every path a
//! style takes to the backend arrives scaled, a change of the platform
//! setting or of the app's scaling re-applies every mounted text style
//! without creating a node, and each world keeps its own scaling.

use std::rc::Rc;

use host_mock::Harness;
use runtime_scene::realize;
use runtime_shared::text_scale::{self as ts, FontScale, TextScaler, TextScaling};
use runtime_shared::{Length, StyleApplication, StyleRules, StyleSheet, Tokenized};
use runtime_vocabulary::builders::{button, text, text_area, text_input, view};
use runtime_vocabulary::text_scaling::{scaled_font_size, set_text_scaling, text_scale, text_scaling};
use runtime_world::signal;

fn px(v: f32) -> Option<Tokenized<Length>> {
    Some(Tokenized::Literal(Length::Px(v)))
}

fn size(rules: &StyleRules) -> String {
    match rules.font_size.as_ref().map(|t| *t.value()) {
        Some(Length::Px(v)) => format!("{v}"),
        Some(other) => format!("{other:?}"),
        None => "-".into(),
    }
}

/// A harness whose `apply_style` lines show the text facets.
fn harness() -> Harness {
    ts::reset_text_scale_for_tests();
    let h = Harness::new();
    h.set_style_line(|n, r| {
        format!(
            "apply_style n{n} fs={} lh={} ls={}",
            size(r),
            r.line_height.as_ref().map_or("-".into(), |t| format!("{}", t.value())),
            r.letter_spacing.as_ref().map_or("-".into(), |t| format!("{}", t.value())),
        )
    });
    h
}

fn styles(log: &[String]) -> Vec<String> {
    log.iter().filter(|l| l.starts_with("apply_style")).cloned().collect()
}

fn creates(log: &[String]) -> usize {
    log.iter().filter(|l| l.starts_with("create")).count()
}

fn body(size: f32) -> StyleRules {
    StyleRules { font_size: px(size), line_height: Some(Tokenized::Literal(size + 7.0)), ..Default::default() }
}

fn sheet(size: f32, cap: Option<FontScale>) -> Rc<StyleSheet> {
    Rc::new(StyleSheet::new(move |_| StyleRules { font_size: px(size), font_scale: cap, ..Default::default() }))
}

/// One text per apply path: raw static rules, raw dynamic rules, a static
/// sheet, a dynamic sheet. Plus a box with no text, which must never
/// re-apply.
fn tree() -> runtime_scene::Element {
    view()
        .style(StyleRules { width: px(100.0), ..Default::default() })
        .child(text().content("static").style(body(15.0)).build())
        .child(text().content("dynamic").style(|| body(20.0)).build())
        .child(text().content("sheet").style(StyleApplication::new(sheet(12.0, None))).build())
        .child(text().content("sheet-dyn").style(|| StyleApplication::new(sheet(30.0, None))).build())
        .build()
}

/// The default setting applies every style at its designed size: the
/// scaling seam is invisible until the platform reports a change.
#[test]
fn the_default_setting_applies_designed_sizes() {
    let h = harness();
    let _r = h.mount(tree());
    let log = h.take_log();
    let applied = styles(&log);
    assert!(applied.iter().any(|l| l.ends_with("fs=15 lh=22 ls=-")), "{applied:#?}");
    assert!(applied.iter().any(|l| l.ends_with("fs=20 lh=27 ls=-")), "{applied:#?}");
    assert!(applied.iter().any(|l| l.ends_with("fs=12 lh=- ls=-")), "{applied:#?}");
    assert!(applied.iter().any(|l| l.ends_with("fs=30 lh=- ls=-")), "{applied:#?}");
}

/// The platform reports a bigger setting: every text style re-applies at
/// the scaled size (line height by the same ratio, the default 2× cap
/// holding), no node is created, and the text-free box does no work.
#[test]
fn regression_text_scale_change_restyles_without_rebuild() {
    let h = harness();
    let _r = h.mount(tree());
    h.take_log();

    ts::report_text_scale(TextScaler::linear(1.5));
    h.flush();
    let log = h.take_log();
    assert_eq!(creates(&log), 0, "a text-size change restyles, it does not rebuild:\n{log:#?}");
    let applied = styles(&log);
    let expected = {
        let mut e = vec![
            "fs=22.5 lh=33 ls=-".to_string(),
            "fs=30 lh=40.5 ls=-".to_string(),
            "fs=18 lh=- ls=-".to_string(),
            "fs=45 lh=- ls=-".to_string(),
        ];
        e.sort();
        e
    };
    let mut got: Vec<String> = applied.iter().map(|l| l.split_once(' ').unwrap().1.split_once(' ').unwrap().1.to_string()).collect();
    got.sort();
    got.dedup();
    assert_eq!(got, expected, "{applied:#?}");
    assert!(!applied.iter().any(|l| l.contains("fs=- lh=- ls=-")), "the box without text re-applied:\n{applied:#?}");

    // Past the default ceiling: 3× stops at 2×.
    ts::report_text_scale(TextScaler::linear(3.0));
    h.flush();
    let applied = styles(&h.take_log());
    assert!(applied.iter().any(|l| l.ends_with("fs=30 lh=44 ls=-")), "{applied:#?}");
    ts::reset_text_scale_for_tests();
}

/// `set_text_scaling` at runtime re-applies the same way: `fixed()` puts
/// every text back at its designed size, a tighter ceiling binds, and
/// `text_scaling()` reports it.
#[test]
fn set_text_scaling_at_runtime_restyles() {
    let h = harness();
    let _r = h.mount(tree());
    ts::report_text_scale(TextScaler::linear(2.0));
    h.flush();
    h.take_log();

    h.world.enter(|| set_text_scaling(TextScaling::fixed()));
    h.flush();
    let log = h.take_log();
    assert_eq!(creates(&log), 0);
    let applied = styles(&log);
    assert!(applied.iter().any(|l| l.ends_with("fs=15 lh=22 ls=-")), "{applied:#?}");
    assert!(applied.iter().any(|l| l.ends_with("fs=12 lh=- ls=-")), "{applied:#?}");
    assert_eq!(h.world.enter(|| text_scaling().get()), TextScaling::fixed());

    h.world.enter(|| set_text_scaling(TextScaling::follow().max(1.25)));
    h.flush();
    let applied = styles(&h.take_log());
    assert!(applied.iter().any(|l| l.ends_with("fs=18.75 lh=27.5 ls=-")), "{applied:#?}");
    ts::reset_text_scale_for_tests();
}

/// The `font_scale` style property tightens the app's ceiling per text;
/// `Fixed` keeps the designed size.
#[test]
fn font_scale_caps_one_text() {
    let h = harness();
    let _r = h.mount(
        view()
            .child(text().content("tab").style(StyleApplication::new(sheet(10.0, Some(FontScale::Max(1.3))))).build())
            .child(text().content("initials").style(StyleRules { font_scale: Some(FontScale::Fixed), ..body(16.0) }).build())
            .build(),
    );
    h.take_log();
    ts::report_text_scale(TextScaler::linear(2.0));
    h.flush();
    let applied = styles(&h.take_log());
    assert!(applied.iter().any(|l| l.ends_with("fs=13 lh=- ls=-")), "Max(1.3) caps the tab label:\n{applied:#?}");
    assert!(
        !applied.iter().any(|l| l.contains("fs=32")),
        "a Fixed text never scales:\n{applied:#?}"
    );
    ts::reset_text_scale_for_tests();
}

/// Each world has its own scaling: a world that chose `fixed()` stays at
/// designed sizes while another on the same thread follows the setting.
#[test]
fn a_second_world_keeps_its_own_scaling() {
    let a = harness();
    let b = Harness::new();
    b.set_style_line(|n, r| format!("apply_style n{n} fs={}", size(r)));
    let _ra = a.world.enter(|| {
        set_text_scaling(TextScaling::fixed());
        realize(&a.backend, &a.registry, text().content("a").style(body(15.0)).build())
    });
    let _rb = b.mount(text().content("b").style(body(15.0)).build());
    a.take_log();
    b.take_log();

    ts::report_text_scale(TextScaler::linear(2.0));
    a.flush();
    b.flush();
    assert!(styles(&a.take_log()).iter().all(|l| !l.contains("fs=30")), "world a is fixed");
    assert!(styles(&b.take_log()).iter().any(|l| l.ends_with("fs=30")), "world b follows");
    ts::reset_text_scale_for_tests();
}

/// The author signals follow the platform, and `scaled_font_size` gives
/// text an app draws itself the same answer the styled text gets.
#[test]
fn author_signals_follow_the_platform() {
    let h = harness();
    let seen = h.world.enter(|| {
        let seen = signal(0.0f32);
        let scale = text_scale();
        runtime_world::effect(move || seen.set(scale.get().factor()));
        seen
    });
    ts::report_text_scale(TextScaler::linear(1.3));
    h.flush();
    assert_eq!(h.world.enter(|| seen.get()), 1.3);
    let s = h.world.enter(|| scaled_font_size(10.0, None));
    assert!((s - 13.0).abs() < 1e-5);
    let capped = h.world.enter(|| scaled_font_size(10.0, Some(FontScale::Max(1.1))));
    assert!((capped - 11.0).abs() < 1e-5);
    ts::reset_text_scale_for_tests();
}

/// A text node unmounted before the change is not re-applied: its cohort
/// entry left with it.
#[test]
fn an_unmounted_text_does_not_reapply() {
    let h = harness();
    let r = h.mount(text().content("gone").style(body(15.0)).build());
    h.take_log();
    drop(r);
    h.take_log();
    ts::report_text_scale(TextScaler::linear(2.0));
    h.flush();
    assert!(styles(&h.take_log()).is_empty());
    ts::reset_text_scale_for_tests();
}

/// A text with no style draws at the backend's unstyled size, which the
/// setting moves too: nothing is applied at the default setting, the
/// scaled default is applied on a change, and empty rules put the node
/// back on the platform's own font when the setting returns to default.
#[test]
fn an_unstyled_text_follows_the_setting() {
    let h = harness();
    let _r = h.mount(text().content("plain").build());
    assert!(styles(&h.take_log()).is_empty(), "an unstyled text is untouched at the default setting");

    ts::report_text_scale(TextScaler::linear(1.5));
    h.flush();
    // host-mock's `unstyled_font_size` is the trait default, 16.
    assert_eq!(styles(&h.take_log()).iter().map(|l| l.split_once(' ').unwrap().1.split_once(' ').unwrap().1).collect::<Vec<_>>(), ["fs=24 lh=- ls=-"]);

    ts::report_text_scale(TextScaler::NONE);
    h.flush();
    let back = styles(&h.take_log());
    assert_eq!(back.len(), 1, "{back:#?}");
    assert!(back[0].ends_with("fs=- lh=- ls=-"), "empty rules restore the platform font: {back:#?}");
    ts::reset_text_scale_for_tests();
}

/// A text styled without a size (only a color) still draws text, at the
/// backend's unstyled size: it scales from there.
#[test]
fn a_text_styled_without_a_size_scales_its_default() {
    let h = harness();
    let red = StyleRules { color: Some(Tokenized::Literal(runtime_shared::Color("#f00".into()))), ..Default::default() };
    let _r = h.mount(text().content("red").style(red).build());
    h.take_log();
    ts::report_text_scale(TextScaler::linear(2.0));
    h.flush();
    let applied = styles(&h.take_log());
    assert!(applied.iter().any(|l| l.ends_with("fs=32 lh=- ls=-")), "{applied:#?}");
    // A box with the same rules has no text: it never scales.
    ts::reset_text_scale_for_tests();
}

/// Styled runs scale their own sizes, under their text's cap, at mount
/// and again on a change; a run without a size takes its node's.
#[test]
fn styled_runs_scale_their_sizes() {
    use runtime_shared::{TextRun, TextRunStyle};
    let run = |t: &str, size: Option<f32>| TextRun {
        text: t.into(),
        style: Some(TextRunStyle { font_size: size.and_then(|s| px(s)), ..Default::default() }),
        link: None,
    };
    let h = harness();
    ts::report_text_scale(TextScaler::linear(2.0));
    let r = h.mount(
        text()
            .runs(vec![run("big", Some(20.0)), run("inherit", None)])
            .style(StyleRules { font_scale: Some(FontScale::Max(1.5)), ..body(10.0) })
            .build(),
    );
    let node = *r.collect_nodes().first().expect("one node");
    let sizes = |h: &Harness| -> Vec<String> {
        h.shared.live_runs.borrow()[&node]
            .iter()
            .map(|r| r.style.as_ref().map_or("-".into(), |s| s.font_size.as_ref().map_or("-".into(), |t| format!("{:?}", t.value()))))
            .collect()
    };
    assert_eq!(sizes(&h), ["Px(30.0)", "-"], "mount scales the run under the node's 1.5 cap");

    ts::report_text_scale(TextScaler::linear(1.2));
    h.flush();
    assert_eq!(sizes(&h), ["Px(24.0)", "-"], "a change re-realizes the runs from their designed sizes");
    ts::reset_text_scale_for_tests();
}

/// Regression (#2835, found on a live Android GPU run): a text field or
/// text area with no style stayed at its designed size while every label
/// around it scaled, because only the `text` handler followed the setting
/// for an unstyled node. Fields follow it too, from the backend's unstyled
/// field size, styled or not.
#[test]
fn regression_unstyled_text_fields_follow_the_setting() {
    let h = harness();
    let _r = h.mount(
        view()
            .child(text_input().value("").build())
            .child(text_area().value("").build())
            .child(
                text_input()
                    .value("")
                    .style(StyleRules {
                        color: Some(Tokenized::Literal(runtime_shared::Color("#f00".into()))),
                        ..Default::default()
                    })
                    .build(),
            )
            .build(),
    );
    h.take_log();
    ts::report_text_scale(TextScaler::linear(1.5));
    h.flush();
    let applied = styles(&h.take_log());
    // host-mock's `unstyled_input_font_size` is the trait default, 16.
    let scaled = applied.iter().filter(|l| l.ends_with("fs=24 lh=- ls=-")).count();
    assert_eq!(scaled, 3, "both unstyled fields and the color-only one scale: {applied:#?}");
    ts::reset_text_scale_for_tests();
}

/// Regression (#2835, found on a live iOS GPU run): a `button` with no
/// style, or a style without a size, kept its label size while the text
/// around it scaled. Its label follows the setting from the backend's
/// button size.
#[test]
fn regression_buttons_follow_the_setting() {
    let h = harness();
    let red = StyleRules { color: Some(Tokenized::Literal(runtime_shared::Color("#f00".into()))), ..Default::default() };
    let _r = h.mount(
        view()
            .child(button().label("Log in").build())
            .child(button().label("Log out").style(red).build())
            .build(),
    );
    h.take_log();
    ts::report_text_scale(TextScaler::linear(1.5));
    h.flush();
    let applied = styles(&h.take_log());
    // host-mock's `unstyled_button_font_size` is the trait default, 16.
    assert_eq!(applied.iter().filter(|l| l.ends_with("fs=24 lh=- ls=-")).count(), 2, "{applied:#?}");
    ts::reset_text_scale_for_tests();
}
