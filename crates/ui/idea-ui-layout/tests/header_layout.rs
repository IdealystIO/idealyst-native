//! Real layout of a `PageHeader` row (`tests/common`: host-mock tree
//! mirrored into Taffy) at a phone's width and a desktop's.

mod common;

use std::rc::Rc;

use common::{lay_out, Laid};
use idea_ui::{IconButton, Typography};
use idea_ui_layout::{layout_labels, Action, Page, PageHeader, HEADER_MAX_PHONE_GLYPHS};
use runtime_core::{ui, Element, IntoElement as _, Length};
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

/// A phone header with a ghost ☰ before the title and a primary and ⋮
/// after it, the way a phone app's title row is built.
fn phone_row_header() -> Element {
    ui! {
        PageHeader(
            title = "Projects".to_string(),
            leading = Some(ui! {
                IconButton(icon = Some(icons_lucide::MENU), label = Some("Menu".to_string()), on_click = noop())
            }),
            actions = vec![Action::new("Add project", noop()).icon(icons_lucide::PLUS).primary()],
            menu = vec![Action::new("Archive", noop())],
        )
    }
}

/// #3668: today's phone row is the default — the phone gutter (16) on
/// both sides and the idea theme's `sm` gap (8) between seats and verbs.
#[test]
fn a_phone_header_row_defaults_to_the_gutter_and_the_sm_gap() {
    let laid = lay_out(PHONE, 800.0, phone_row_header);
    let (menu, primary, more) =
        (pressable(&laid, "Menu"), pressable(&laid, "Add project"), pressable(&laid, &layout_labels().more_actions));
    assert!((menu.x - 16.0).abs() < 0.5, "☰ at the gutter: {menu:?}");
    assert!((PHONE - (more.x + more.width) - 16.0).abs() < 0.5, "⋮ at the gutter: {more:?}");
    assert!((more.x - (primary.x + primary.width) - 8.0).abs() < 0.5, "an 8px gap between verbs");
}

/// #3668: an app sets the phone row's inset (the gutter less the ghost
/// glyph's inset inside its button) and gap through `LayoutTheme`'s
/// header tokens; the row and its verbs take them, and a tablet row keeps
/// the gutter and the `sm` gap.
#[test]
fn a_phone_header_row_takes_the_installed_inset_and_gap() {
    use runtime_core::Tokens as _;
    let install = || {
        idea_ui_layout::LayoutTheme::install(idea_ui_layout::LayoutTheme::standard().with(|t| {
            t.header.phone_inset = 6.0.into();
            t.header.phone_gap = 2.0.into();
        }));
    };
    let laid = lay_out(PHONE, 800.0, || {
        install();
        phone_row_header()
    });
    let (menu, primary, more) =
        (pressable(&laid, "Menu"), pressable(&laid, "Add project"), pressable(&laid, &layout_labels().more_actions));
    assert!((menu.x - 6.0).abs() < 0.5, "☰ at the installed inset: {menu:?}");
    assert!((PHONE - (more.x + more.width) - 6.0).abs() < 0.5, "⋮ at the installed inset: {more:?}");
    assert!((more.x - (primary.x + primary.width) - 2.0).abs() < 0.5, "the installed gap between verbs");

    const TABLET: f32 = 820.0;
    let wide = lay_out(TABLET, 800.0, || {
        install();
        phone_row_header()
    });
    let menu = pressable(&wide, "Menu");
    assert!((menu.x - 24.0).abs() < 0.5, "a tablet row keeps the tablet gutter: {menu:?}");
}

/// #3668 (CrewForge's date jumper): with no verbs a phone row still drew
/// a Spacer after the title seat, so a `title_content` meant to run to
/// the row's end stopped a gap short of it, and the seat never grew. With
/// nothing after the title there is no Spacer and the seat takes the row.
#[test]
fn regression_3668_a_phone_title_content_runs_to_the_row_end_with_no_verbs() {
    let laid = lay_out(PHONE, 800.0, || {
        ui! {
            PageHeader(
                // A pressable with no width of its own: it is as wide as
                // the title's seat lets it stretch.
                title_content = Some(
                    runtime_core::pressable(vec![ui! { Typography(content = "Dec 18".to_string()) }], || {})
                        .a11y_label("Jump to date".to_string())
                        .into_element(),
                ),
            )
        }
    });
    let jumper = pressable(&laid, "Jump to date");
    assert!(
        (PHONE - (jumper.x + jumper.width) - 16.0).abs() < 0.5,
        "the title content ends at the gutter: {jumper:?}\n{}",
        laid.h.tree(laid.root)
    );
}

/// Where a phone page's header glyphs and toolbar stand: `(the ☰'s top,
/// the toolbar control's top)`.
fn header_and_toolbar_tops(width: f32, install: impl FnOnce()) -> (f32, f32) {
    let laid = lay_out(width, 800.0, || {
        install();
        ui! {
            Page(
                header = phone_row_header(),
                toolbar = Some(ui! {
                    IconButton(icon = Some(icons_lucide::SEARCH), label = Some("Filter".to_string()), on_click = noop())
                }),
            )
        }
    });
    (pressable(&laid, "Menu").y, pressable(&laid, "Filter").y)
}

fn install_sm(sm: f32) {
    let mut theme = idea_theme::theme::light_theme();
    theme.spacing.sm = sm;
    idea_theme::theme::install_idea_theme(theme);
}

fn install_no_vertical_padding() {
    use runtime_core::Tokens as _;
    idea_ui_layout::LayoutTheme::install(idea_ui_layout::LayoutTheme::standard().with(|t| {
        t.header.phone_pad_y = 0.0.into();
        t.toolbar.phone_pad_top = 0.0.into();
    }));
}

/// #4288: by default the phone header row pads 8 above and below its 44pt
/// glyphs (60 tall) and the toolbar row 8 above its own.
#[test]
fn a_phone_page_defaults_to_sm_above_and_below_the_title_row() {
    let (menu, filter) = header_and_toolbar_tops(PHONE, || {});
    assert!((menu - 8.0).abs() < 0.5, "8 above the glyph: {menu}");
    assert!((filter - 68.0).abs() < 0.5, "the 60 header, then 8: {filter}");
}

/// #4288: at 0 the header row stands on its 48 minimum height, the 44pt
/// glyph centred in it, and the toolbar row starts right under it. Tablet
/// and desktop keep `sm`.
#[test]
fn a_phone_page_takes_the_installed_vertical_padding_and_wider_ones_do_not() {
    let (menu, filter) = header_and_toolbar_tops(PHONE, install_no_vertical_padding);
    assert!((menu - 2.0).abs() < 0.5, "centred in 48: {menu}");
    assert!((filter - 48.0).abs() < 0.5, "no padding over the toolbar: {filter}");
    for width in [820.0, DESKTOP] {
        let installed = header_and_toolbar_tops(width, install_no_vertical_padding);
        let default = header_and_toolbar_tops(width, || {});
        assert_eq!(installed, default, "unchanged at {width}");
    }
}

/// #4288: unset, both paddings follow the idea theme's `sm`, whatever it
/// is, at every width; set to 0 they are 0 under that theme too.
#[test]
fn regression_4288_unset_phone_padding_follows_the_theme_sm_step() {
    let (menu, filter) = header_and_toolbar_tops(PHONE, || install_sm(12.0));
    assert!((menu - 12.0).abs() < 0.5, "sm above the glyph: {menu}");
    assert!((filter - 80.0).abs() < 0.5, "the 68 header, then sm: {filter}");
    let (menu, filter) = header_and_toolbar_tops(PHONE, || {
        install_sm(12.0);
        install_no_vertical_padding();
    });
    assert!((menu - 2.0).abs() < 0.5 && (filter - 48.0).abs() < 0.5, "0 is 0: {menu} / {filter}");
    let wide = header_and_toolbar_tops(820.0, || install_sm(12.0));
    // The header is 12 + its 44 labelled verbs + 12, and the toolbar's 12.
    assert!((wide.1 - 80.0).abs() < 0.5, "a tablet keeps sm: {wide:?}");
    let zeroed = header_and_toolbar_tops(820.0, || {
        install_sm(12.0);
        install_no_vertical_padding();
    });
    assert_eq!(zeroed, wide, "a tablet ignores the phone tokens");
}

/// #4288: the header row follows an install made after it mounted.
#[test]
fn a_mounted_header_row_follows_a_later_padding_install() {
    let laid = lay_out(PHONE, 800.0, phone_row_header);
    let padding = || {
        laid.h.world.enter(|| {
            let live = laid.live.borrow();
            let row = live
                .values()
                .find(|r| r.min_height.as_ref().map(|h| h.resolve()) == Some(Length::Px(48.0)) && r.padding_left.is_some())
                .expect("the header row");
            row.padding_top.as_ref().map(|p| p.resolve())
        })
    };
    assert_eq!(padding(), Some(Length::Px(8.0)));
    laid.h.world.enter(install_no_vertical_padding);
    laid.h.flush();
    assert_eq!(padding(), Some(Length::Px(0.0)));
    laid.h.world.enter(|| install_sm(12.0));
    laid.h.flush();
    assert_eq!(padding(), Some(Length::Px(0.0)), "a set value ignores sm");
}
