//! Markdown's `MarkdownStyles` slots: per-instance overrides, app-wide
//! restyles, the line-height multiple, the list indent, and re-styling on
//! a theme switch (#2875, #2935).

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use host_mock::Harness;
use markdown::{markdown, MarkdownSlotStyles, MarkdownStyles};
use runtime_scene::Realized;
use runtime_shared::{Color, FontFamily, FontWeight, Length, StyleRules, TokenEntry, TokenValue, Tokenized};
use runtime_vocabulary::glue::IntoElement;
use runtime_vocabulary::theme::set_default_text_font;

/// A harness that keeps every node's last applied rules.
fn harness() -> (Harness, Rc<RefCell<HashMap<u32, StyleRules>>>) {
    let h = Harness::with_registry(|r| markdown::register(r));
    let styles: Rc<RefCell<HashMap<u32, StyleRules>>> = Rc::default();
    let sink = styles.clone();
    h.set_style_line(move |n, rules| {
        sink.borrow_mut().insert(n, rules.clone());
        format!("style n{n}")
    });
    (h, styles)
}

fn px(v: f32) -> Option<Tokenized<Length>> {
    Some(Tokenized::Literal(Length::Px(v)))
}

/// The block nodes under the root, in order.
fn blocks(h: &Harness) -> Vec<u32> {
    h.children_of(h.live_roots()[0])
}

/// #2935: the heading weight is the `heading` slot's and the bold weight
/// the `strong` slot's. Both default to Bold, and an instance override
/// changes them on the heading's block and text nodes and on bold runs.
#[test]
fn heading_and_strong_weights_come_from_their_slots() {
    let (h, styles) = harness();
    let _a: Realized<u32> = h.mount(markdown("# Title\n\nsome **bold**").into_element());
    let b = blocks(&h);
    let heading_text = h.children_of(b[0])[0];
    assert_eq!(styles.borrow()[&b[0]].font_weight, Some(FontWeight::Bold));
    assert_eq!(styles.borrow()[&heading_text].font_weight, Some(FontWeight::Bold));
    let para_text = h.children_of(b[1])[0];
    let bold = |h: &Harness| h.shared.live_runs.borrow()[&para_text][1].style.as_ref().and_then(|s| s.font_weight);
    assert_eq!(bold(&h), Some(FontWeight::Bold));

    let (h, styles) = harness();
    let semibold = || StyleRules { font_weight: Some(FontWeight::SemiBold), ..StyleRules::default() };
    let custom = MarkdownSlotStyles::default().heading(semibold()).strong(semibold());
    let _b: Realized<u32> = h.mount(markdown("# Title\n\nsome **bold**").styles(custom).into_element());
    let b = blocks(&h);
    let heading_text = h.children_of(b[0])[0];
    assert_eq!(styles.borrow()[&b[0]].font_weight, Some(FontWeight::SemiBold), "the heading block");
    assert_eq!(styles.borrow()[&heading_text].font_weight, Some(FontWeight::SemiBold), "the heading's text");
    let para_text = h.children_of(b[1])[0];
    let runs = h.shared.live_runs.borrow()[&para_text].clone();
    assert_eq!(runs[1].style.as_ref().and_then(|s| s.font_weight), Some(FontWeight::SemiBold), "a bold run");
}

/// A restyle at boot reaches every instance: here more room above a
/// heading than below, which adds to the document's block gap.
#[test]
fn app_wide_restyle_reaches_every_instance() {
    MarkdownStyles::restyle(|s| {
        s.heading().base(|_| StyleRules { margin_top: px(14.0), margin_bottom: px(4.0), ..StyleRules::default() });
    });
    let (h, styles) = harness();
    let _a: Realized<u32> = h.mount(markdown("## Sub\n\ntext").into_element());
    let heading = blocks(&h)[0];
    let rules = styles.borrow()[&heading].clone();
    assert_eq!(rules.margin_top, px(14.0), "the restyle's margin wins over the zeroed browser margin");
    assert_eq!(rules.margin_bottom, px(4.0));
    assert_eq!(
        rules.font_size.as_ref().and_then(|s| s.name()),
        Some("typography-h2-size"),
        "the level arm still applies"
    );
}

/// `line_height` is a multiple of each element's own font size, since
/// `StyleRules::line_height` is px; a slot's own px line height wins.
#[test]
fn line_height_multiplies_each_elements_font_size() {
    let (h, styles) = harness();
    let custom = MarkdownSlotStyles::default()
        .root(StyleRules { font_size: px(10.0), ..StyleRules::default() })
        .heading(StyleRules { font_size: px(20.0), ..StyleRules::default() })
        .quote(StyleRules { line_height: Some(Tokenized::Literal(30.0)), ..StyleRules::default() });
    let _a: Realized<u32> =
        h.mount(markdown("# Big\n\nbody\n\n> quoted").styles(custom).line_height(1.5).into_element());
    let b = blocks(&h);
    let lh = |n: u32| styles.borrow()[&n].line_height.clone();
    let lit = |v: f32| Some(Tokenized::Literal(v));
    assert_eq!(lh(h.children_of(b[0])[0]), lit(30.0), "heading text: 1.5 × 20");
    assert_eq!(lh(h.children_of(b[1])[0]), lit(15.0), "paragraph text: 1.5 × 10");
    assert_eq!(lh(h.children_of(b[2])[0]), lit(30.0), "the quote slot's own px line height");

    let (h, styles) = harness();
    let _b: Realized<u32> = h.mount(markdown("body").into_element());
    let text = h.children_of(blocks(&h)[0])[0];
    assert_eq!(styles.borrow()[&text].line_height, None, "no multiple: the host's normal line height");
}

/// A list row's indent is the `list_item` slot's `margin_left` per
/// nesting level.
#[test]
fn list_indent_is_the_item_margin_per_level() {
    let (h, styles) = harness();
    let _a: Realized<u32> = h.mount(markdown("- top\n  - nested").into_element());
    let rows = h.children_of(blocks(&h)[0]);
    assert_eq!(styles.borrow()[&rows[0]].margin_left, px(0.0));
    assert_eq!(styles.borrow()[&rows[1]].margin_left, px(20.0));

    let (h, styles) = harness();
    let custom = MarkdownSlotStyles::default().list_item(StyleRules { margin_left: px(12.0), ..StyleRules::default() });
    let _b: Realized<u32> = h.mount(markdown("- top\n  - nested").styles(custom).into_element());
    let rows = h.children_of(blocks(&h)[0]);
    assert_eq!(styles.borrow()[&rows[1]].margin_left, px(12.0));
}

/// A theme switch re-applies the document's styles in place: no node is
/// rebuilt, and every node and styled run is styled again, so a native
/// backend resolves the new token values.
#[test]
fn a_theme_switch_restyles_the_document_in_place() {
    let (h, _styles) = harness();
    let _a: Realized<u32> = h.mount(markdown("# Title\n\nsome `code`").into_element());
    h.take_log();

    h.world.enter(|| {
        runtime_vocabulary::theme::update_tokens(&[TokenEntry {
            name: "color-text",
            value: TokenValue::Color(Color("#ff0000".into())),
        }])
    });
    h.flush();
    let log = h.take_log();
    assert!(!log.iter().any(|op| op.starts_with("create")), "nothing rebuilt: {log:?}");
    let styled = log.iter().filter(|op| op.starts_with("style n")).count();
    assert_eq!(styled, 5, "root, heading, its text, paragraph, its text re-styled: {log:?}");
    let paragraph_text = h.children_of(blocks(&h)[1])[0];
    assert!(
        log.contains(&format!("update_styled_text n{paragraph_text} [\"some \", \"code\"]")),
        "the styled runs re-realize: {log:?}"
    );
    assert!(
        !log.iter().any(|op| op.starts_with("update_styled_text") && !op.contains(&format!("n{paragraph_text} "))),
        "a text with only plain runs has nothing to re-realize: {log:?}"
    );
}

/// #4291: markdown styled its text on the backend, past the vocabulary's
/// theme fill, so on a native host its text kept the toolkit's font (and,
/// where no slot names one, its colour).
#[test]
fn regression_markdown_native_text_skips_theme_color_and_font() {
    let (h, styles) = harness();
    h.theme_unstyled_text();
    let set_font = |name: &'static str| {
        h.world.enter(|| set_default_text_font(Some(FontFamily::System(name.into()))));
        h.flush();
    };
    set_font("Brand");
    let _r: Realized<u32> = h.mount(markdown("- item\n\n```\ncode\n```").into_element());
    let b = blocks(&h);
    let row = h.children_of(b[0])[0];
    let marker = h.children_of(row)[0];
    let item_text = h.children_of(h.children_of(row)[1])[0];
    // scroll view > pre > text
    let code_text = h.children_of(h.children_of(b[1])[0])[0];
    let font = |node: u32| styles.borrow()[&node].font_family.clone();
    let named = |name: &str| Some(FontFamily::System(name.to_string().into()));

    assert_eq!(font(marker), named("Brand"), "a list marker");
    assert_eq!(font(item_text), named("Brand"), "an item's words");
    assert!(
        matches!(font(code_text), Some(FontFamily::System(f)) if f.contains("monospace")),
        "code keeps its slot's font"
    );
    let color = |node: u32| styles.borrow()[&node].color.as_ref().and_then(|c| c.name());
    assert_eq!(color(item_text), Some("color-text"), "the root slot's");
    assert_eq!(font(row), None, "a box draws no text");

    set_font("Other");
    assert_eq!(font(item_text), named("Other"), "a theme swap");
}
