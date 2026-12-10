//! Real layout of a `PageHeader` row (`tests/common`: host-mock tree
//! mirrored into Taffy) at a phone's width and a desktop's.

mod common;

use std::rc::Rc;

use common::{lay_out, Laid};
use idea_ui_layout::{layout_labels, Action, PageHeader, HEADER_MAX_PHONE_GLYPHS};
use runtime_core::{ui, Element};
use runtime_layout::Frame;

const PHONE: f32 = 390.0;
const DESKTOP: f32 = 1440.0;

fn noop() -> Rc<dyn Fn()> {
    Rc::new(|| {})
}

/// The frame of the pressable whose accessible name is `label`.
fn pressable(laid: &Laid, label: &str) -> Frame {
    let node = laid
        .h
        .shared
        .a11y
        .borrow()
        .iter()
        .find(|(_, (props, _))| props.label.as_deref() == Some(label))
        .map(|(n, _)| *n)
        .unwrap_or_else(|| panic!("no control named {label:?}:\n{}", laid.h.tree(laid.root)));
    laid.frames[&node]
}

fn has_control(laid: &Laid, label: &str) -> bool {
    laid.h.shared.a11y.borrow().values().any(|(props, _)| props.label.as_deref() == Some(label))
}

/// The title frame.
fn title(laid: &Laid, text: &str) -> Frame {
    laid.frame(&format!("text \"{text}"))
}

/// The reported crumb, with the rest of a header row that held it: more
/// title than a 390 px row has room for beside two glyph buttons.
const LONG: &str = "US Customs Invoice (USMCA) for shipment 4471";

/// On a phone a long title truncates and the header's buttons keep their
/// size. The reported squeeze (the primary's glyph at about 26 of 34 px,
/// CrewForge) is a browser's flex sizing of a `<button>`, which a Taffy
/// row does not reproduce; backend-web's
/// `regression_a_long_title_does_not_squeeze_the_phone_header_buttons` is
/// the regression test. This one holds the native layout to the same
/// outcome.
#[test]
fn a_long_title_truncates_and_the_header_buttons_keep_their_size() {
    let laid = lay_out(PHONE, 800.0, || {
        ui! {
            PageHeader(
                title = LONG.to_string(),
                actions = vec![
                    Action::new("Add line", noop()).icon(icons_lucide::PLUS).primary(),
                    Action::new("Export", noop()).icon(icons_lucide::DOWNLOAD),
                ],
                menu = vec![Action::new("Archive", noop())],
            )
        }
    });
    let primary = pressable(&laid, "Add line");
    let more = pressable(&laid, &layout_labels().more_actions);
    assert!(
        (primary.width - more.width).abs() < 0.5 && (primary.height - more.height).abs() < 0.5,
        "the primary's glyph is the ⋮'s size: {primary:?} vs {more:?}\n{}",
        laid.h.tree(laid.root)
    );
    assert!(primary.width >= primary.height - 0.5, "the glyph button is not squeezed narrow: {primary:?}");
    let t = title(&laid, LONG);
    assert!(t.x + t.width <= primary.x + 0.5, "the title ends before the buttons: {t:?} / {primary:?}");
    assert!(t.width < LONG.chars().count() as f32 * common::CHAR_ADVANCE, "the title is the one that gave: {t:?}");
    assert!(more.x + more.width <= PHONE + 0.5, "the ⋮ stays inside the row");
}

fn search_header() -> Element {
    ui! {
        PageHeader(
            title = "Tasks".to_string(),
            actions = vec![
                Action::new("Search", noop()).icon(icons_lucide::SEARCH).keep_on_phone(),
                Action::new("Add task", noop()).icon(icons_lucide::PLUS).primary(),
                Action::new("Export", noop()).icon(icons_lucide::DOWNLOAD),
            ],
        )
    }
}

/// LumiTask: a kept verb stays on a phone as its glyph, before the
/// primary, the ⋮ last; it is not also in the ⋮.
#[test]
fn a_kept_verb_is_a_glyph_before_the_primary_on_a_phone() {
    let laid = lay_out(PHONE, 800.0, search_header);
    let search = pressable(&laid, "Search");
    let primary = pressable(&laid, "Add task");
    let more = pressable(&laid, &layout_labels().more_actions);
    assert!(search.x + search.width <= primary.x + 0.5 && primary.x + primary.width <= more.x + 0.5, "Search, +, ⋮");
    assert!((search.width - more.width).abs() < 0.5, "a glyph button: {search:?} vs {more:?}");
    assert!(laid.find("text \"Search").is_none(), "the glyph alone, no label");
}

/// Wide layouts are unchanged: the kept verb is a labelled button like
/// the rest.
#[test]
fn a_kept_verb_is_a_labelled_button_on_a_wide_header() {
    let laid = lay_out(DESKTOP, 800.0, search_header);
    assert!(laid.find("text \"Search").is_some(), "labelled:\n{}", laid.h.tree(laid.root));
    assert!(laid.find("text \"Export").is_some());
    assert!(laid.find("text \"Add task").is_some());
}

/// Past the cap, and without an icon, a verb asked to stay folds into
/// the ⋮: beside a primary the row keeps one other glyph.
#[test]
fn kept_verbs_past_the_cap_or_without_a_glyph_fold() {
    assert_eq!(HEADER_MAX_PHONE_GLYPHS, 2);
    let laid = lay_out(PHONE, 800.0, || {
        ui! {
            PageHeader(
                title = "Tasks".to_string(),
                actions = vec![
                    Action::new("Search", noop()).icon(icons_lucide::SEARCH).keep_on_phone(),
                    Action::new("Sort", noop()).icon(icons_lucide::ARROW_LEFT).keep_on_phone(),
                    Action::new("Add task", noop()).icon(icons_lucide::PLUS).primary(),
                ],
            )
        }
    });
    assert!(has_control(&laid, "Search"), "the first kept verb with a glyph stays");
    assert!(!has_control(&laid, "Sort"), "past the cap: it folds");
    assert!(has_control(&laid, &layout_labels().more_actions), "into the ⋮");
    let laid = lay_out(PHONE, 800.0, || {
        ui! {
            PageHeader(
                title = "Tasks".to_string(),
                actions = vec![Action::new("Filter", noop()).keep_on_phone(), Action::new("Add task", noop()).icon(icons_lucide::PLUS).primary()],
            )
        }
    });
    assert!(!has_control(&laid, "Filter"), "no glyph: it folds");
}

/// Without a primary the phone row has room for two kept glyphs.
#[test]
fn a_header_without_a_primary_keeps_two_glyphs_on_a_phone() {
    let laid = lay_out(PHONE, 800.0, || {
        ui! {
            PageHeader(
                title = "Tasks".to_string(),
                actions = vec![
                    Action::new("Search", noop()).icon(icons_lucide::SEARCH).keep_on_phone(),
                    Action::new("Sort", noop()).icon(icons_lucide::ARROW_LEFT).keep_on_phone(),
                    Action::new("Export", noop()).icon(icons_lucide::PLUS).keep_on_phone(),
                ],
            )
        }
    });
    assert!(has_control(&laid, "Search") && has_control(&laid, "Sort"), "two kept glyphs");
    assert!(!has_control(&laid, "Export"), "the third folds");
}

/// ade #964: two panel toggles (Preview, Details) are glyphs at every
/// width, before the labelled verbs from 640 up, and stay in a phone's
/// row ahead of a `keep_on_phone` verb.
fn toggles_header(details_on: bool) -> Element {
    ui! {
        PageHeader(
            title = "Session".to_string(),
            actions = vec![
                Action::new("Search", noop()).icon(icons_lucide::SEARCH).keep_on_phone(),
                Action::new("Preview", noop()).icon(icons_lucide::X).glyph().selected(false),
                Action::new("Details", noop()).icon(icons_lucide::CHECK).glyph().selected(details_on),
            ],
        )
    }
}

#[test]
fn regression_964_a_glyph_verb_is_its_glyph_at_every_width() {
    let wide = lay_out(DESKTOP, 800.0, || toggles_header(true));
    for label in ["Preview", "Details"] {
        assert!(has_control(&wide, label), "{label} drawn wide");
        assert!(wide.find(&format!("text \"{label}")).is_none(), "{label}: the glyph alone, no label");
    }
    let details = pressable(&wide, "Details");
    let search = wide.frame("text \"Search");
    assert!(details.x + details.width <= search.x + 0.5, "the glyphs stand before the labelled verbs");
    assert!(wide.find("text \"Search").is_some(), "a kept verb keeps its label wide");

    let phone = lay_out(PHONE, 800.0, || toggles_header(true));
    assert!(has_control(&phone, "Preview") && has_control(&phone, "Details"), "both toggles stay on a phone");
    assert!(!has_control(&phone, "Search"), "the glyph verbs fill the row before a kept one");
    let preview = pressable(&phone, "Preview");
    let more = pressable(&phone, &layout_labels().more_actions);
    assert!(preview.x + preview.width <= more.x + 0.5, "the ⋮ last");
}

/// A `selected` glyph verb draws the icon button's on fill; an unselected
/// one does not.
#[test]
fn regression_964_a_selected_glyph_verb_shows_it_is_on() {
    let laid = lay_out(DESKTOP, 800.0, || toggles_header(true));
    let fill = |label: &str| {
        let node = laid
            .h
            .shared
            .a11y
            .borrow()
            .iter()
            .find(|(_, (props, _))| props.label.as_deref() == Some(label))
            .map(|(n, _)| *n)
            .expect("drawn");
        laid.styles.get(&node).and_then(|r| r.background.clone())
    };
    assert!(fill("Details").is_some(), "the selected toggle is filled");
    assert_ne!(fill("Details"), fill("Preview"), "the unselected one is not");
}
