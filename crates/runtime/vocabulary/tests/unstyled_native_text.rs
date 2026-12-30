//! A `text` with no style takes the theme's text colour and default font on
//! a native host, and takes them again on a theme swap
//! (`runtime_shared::text_defaults`).
//!
//! The failure was on iOS and Android, where the label is created with no
//! colour and keeps the toolkit's own (UIKit's `labelColor`, white in dark
//! mode). Their widgets need a device, so these run the handler against
//! host-mock set to answer as they do
//! (`Harness::theme_unstyled_text`: no CSS cascade, no defaults of its own).
//! What a native backend does with the rules is the path every styled
//! `color:` already takes.

use host_mock::Harness;
use runtime_shared::text_scale::{self as ts, TextScaler};
use runtime_shared::{FontFamily, StyleRules, Tokenized};
use runtime_vocabulary::builders::{button, text, view};
use runtime_vocabulary::theme::set_default_text_font;

fn facets(rules: &StyleRules) -> String {
    let color = match &rules.color {
        Some(Tokenized::Token { name, .. }) => name.to_string(),
        Some(Tokenized::Literal(c)) => c.0.clone(),
        None => "-".into(),
    };
    let font = match &rules.font_family {
        Some(FontFamily::System(name)) => name.to_string(),
        Some(_) => "typeface".into(),
        None => "-".into(),
    };
    format!("color={color} font={font}")
}

fn harness() -> Harness {
    let h = Harness::new();
    h.theme_unstyled_text();
    h.set_style_line(|n, r| format!("apply_style n{n} {}", facets(r)));
    h
}

fn styles(log: &[String]) -> Vec<String> {
    log.iter()
        .filter(|l| l.starts_with("apply_style"))
        .map(|l| l.splitn(3, ' ').nth(2).unwrap_or_default().to_string())
        .collect()
}

/// Every way a text's content arrives: fixed, reactive, styled runs.
fn bare_texts() -> runtime_scene::Element {
    view()
        .child(text().content("fixed").build())
        .child(text().content(|| "live".to_string()).build())
        .child(text().runs(vec![runtime_shared::TextRun::plain("run")]).build())
        .build()
}

#[test]
fn regression_unstyled_native_text_takes_the_theme_color_and_font() {
    let h = harness();
    h.world.enter(|| set_default_text_font(Some(FontFamily::System("Brand".into()))));
    let realized = h.mount(bare_texts());
    assert_eq!(styles(&h.take_log()), vec!["color=color-text font=Brand"; 3]);

    h.world.enter(|| set_default_text_font(Some(FontFamily::System("Other".into()))));
    h.flush();
    assert_eq!(
        styles(&h.take_log()),
        vec!["color=color-text font=Other"; 3],
        "a theme swap re-applies every unstyled text"
    );

    drop(realized);
    h.take_log();
    h.world.enter(|| set_default_text_font(None));
    h.flush();
    assert!(styles(&h.take_log()).is_empty(), "unmounted texts left the theme cohort");
}

/// With no default font installed the node keeps the toolkit's font; the
/// colour is still the theme's.
#[test]
fn an_unstyled_text_with_no_theme_font_names_only_the_color() {
    let h = harness();
    let _r = h.mount(text().content("fixed").build());
    assert_eq!(styles(&h.take_log()), vec!["color=color-text font=-"]);
}

/// A button keeps its widget's own title colour and font.
#[test]
fn an_unstyled_button_gets_no_text_defaults() {
    let h = harness();
    let _r = h.mount(button().label("go").build());
    assert!(styles(&h.take_log()).is_empty());
}

/// Web, SSR, email and the terminal supply an unstyled text's look
/// themselves, so nothing is applied to it there.
#[test]
fn a_host_with_its_own_text_defaults_gets_nothing() {
    let h = Harness::new();
    h.set_style_line(|n, r| format!("apply_style n{n} {}", facets(r)));
    let _r = h.mount(bare_texts());
    assert!(styles(&h.take_log()).is_empty());
}

/// The themed rules still follow the OS text size.
#[test]
fn a_themed_unstyled_text_follows_the_text_size() {
    ts::reset_text_scale_for_tests();
    let h = harness();
    h.set_style_line(|n, r| format!("apply_style n{n} {} sized={}", facets(r), r.font_size.is_some()));
    let _r = h.mount(text().content("fixed").build());
    assert_eq!(styles(&h.take_log()), vec!["color=color-text font=- sized=false"]);

    ts::report_text_scale(TextScaler::linear(1.5));
    h.flush();
    assert_eq!(styles(&h.take_log()), vec!["color=color-text font=- sized=true"]);
    ts::reset_text_scale_for_tests();
}
