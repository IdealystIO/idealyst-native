//! A `text` with no style, or a style naming no colour or font, takes the
//! theme's text colour and default font on a native host, and takes them
//! again on a theme swap
//! (`runtime_shared::text_defaults`).
//!
//! The failure was on iOS and Android, where the label is created with no
//! colour and keeps the toolkit's own (UIKit's `labelColor`, white in dark
//! mode). Their widgets need a device, so these run the handler against
//! host-mock set to answer as they do
//! (`Harness::theme_unstyled_text`: no CSS cascade, no defaults of its own).
//! What a native backend does with the rules is the path every styled
//! `color:` already takes. The styled cases are the same: GPU, Linux,
//! Windows, CPU and Roku add nothing of their own to the rules they get.

use std::rc::Rc;

use host_mock::Harness;
use runtime_shared::text_scale::{self as ts, TextScaler};
use runtime_shared::{Color, FontFamily, Length, StyleApplication, StyleRules, StyleSheet, Tokenized};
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

// ---------------------------------------------------------------------------
// Styled text that names no colour, or no font
// ---------------------------------------------------------------------------

/// A size only: neither colour nor font.
fn sized() -> StyleRules {
    StyleRules { font_size: Some(Tokenized::Literal(Length::Px(20.0))), ..StyleRules::default() }
}

fn colored() -> StyleRules {
    StyleRules { color: Some(Tokenized::token("color-accent", Color("#0af".into()))), ..sized() }
}

fn sheet(rules: fn() -> StyleRules) -> StyleApplication {
    StyleApplication::new(Rc::new(StyleSheet::r#static(rules())))
}

/// One text per way a style arrives: raw rules and a sheet, each fixed and
/// reactive.
fn styled_texts(rules: fn() -> StyleRules) -> runtime_scene::Element {
    view()
        .child(text().content("rules").style(rules()).build())
        .child(text().content("live rules").style(move || rules()).build())
        .child(text().content("sheet").style(sheet(rules)).build())
        .child(text().content("live sheet").style(move || sheet(rules)).build())
        .build()
}

/// What each text node was last given, in node order.
fn latest(log: &[String]) -> Vec<String> {
    let mut by_node = std::collections::BTreeMap::new();
    for line in log.iter().filter(|l| l.starts_with("apply_style")) {
        let mut parts = line.splitn(3, ' ').skip(1);
        let node = parts.next().unwrap_or_default().to_string();
        by_node.insert(node, parts.next().unwrap_or_default().to_string());
    }
    by_node.into_values().collect()
}

fn set_font(h: &Harness, name: &'static str) {
    h.world.enter(|| set_default_text_font(Some(FontFamily::System(name.into()))));
    h.flush();
}

/// GPU, Linux, Windows, CPU and Roku drew a styled text with no `color` in
/// their toolkit's own colour. Roku resolves interaction states itself, so it
/// takes the `apply_styled_variants` path: both are run.
#[test]
fn regression_styled_native_text_without_a_color_takes_the_theme_color() {
    for native_states in [false, true] {
        let h = harness();
        h.shared.handles_states_natively.set(native_states);
        let _r = h.mount(styled_texts(sized));
        h.flush();
        assert_eq!(latest(&h.take_log()), vec!["color=color-text font=-"; 4], "native states: {native_states}");
    }
}

/// A reactively styled native text with no `font_family` kept the system
/// font, and a static one kept the font it mounted with after a theme swap.
#[test]
fn regression_reactively_styled_native_text_takes_the_theme_font() {
    for native_states in [false, true] {
        let h = harness();
        h.shared.handles_states_natively.set(native_states);
        set_font(&h, "Brand");
        let _r = h.mount(styled_texts(colored));
        h.flush();
        assert_eq!(latest(&h.take_log()), vec!["color=color-accent font=Brand"; 4], "native states: {native_states}");

        set_font(&h, "Other");
        assert_eq!(
            latest(&h.take_log()),
            vec!["color=color-accent font=Other"; 4],
            "a theme swap, native states: {native_states}"
        );
    }
}

/// An authored colour and font are kept, and a box is given no text colour.
#[test]
fn a_styled_text_keeps_what_it_names_and_a_view_gets_no_color() {
    let h = harness();
    set_font(&h, "Brand");
    let own = StyleRules { font_family: Some(FontFamily::System("Own".into())), ..colored() };
    let _r = h.mount(view().style(sized()).child(text().content("own").style(own).build()).build());
    h.flush();
    assert_eq!(latest(&h.take_log()), vec!["color=- font=Brand", "color=color-accent font=Own"]);
}

/// Where CSS supplies the colour, a styled text is handed its own rules.
#[test]
fn a_styled_text_on_a_host_with_its_own_defaults_names_no_color() {
    let h = Harness::new();
    h.set_style_line(|n, r| format!("apply_style n{n} {}", facets(r)));
    let _r = h.mount(styled_texts(sized));
    h.flush();
    let applied = latest(&h.take_log());
    assert_eq!(applied.len(), 4);
    assert!(applied.iter().all(|a| a.starts_with("color=- ")), "{applied:?}");
}
