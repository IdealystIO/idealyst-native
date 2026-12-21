//! Each check judged on hand-written facts: one passing design, one or more
//! failing ones, and the "any of" alternatives that must also pass.

use super::*;

const WHITE: Rgba = [255.0, 255.0, 255.0, 1.0];
const BLACK: Rgba = [0.0, 0.0, 0.0, 1.0];
const BLUE: Rgba = [37.0, 99.0, 235.0, 1.0];
const RED: Rgba = [220.0, 38.0, 38.0, 1.0];
const GREY: Rgba = [229.0, 231.0, 235.0, 1.0];
const NONE: Rgba = [0.0, 0.0, 0.0, 0.0];

fn rect(x: f64, y: f64, w: f64, h: f64) -> Rect {
    Rect { x, y, w, h }
}

fn button(name: &str, bg: Rgba, r: Rect) -> Control {
    Control {
        role: "button".into(),
        name: name.into(),
        tag: "div".into(),
        rect: r,
        target: r,
        bg,
        surface: WHITE,
        fill: composite(bg, WHITE),
        fg: if bg[3] > 0.0 { WHITE } else { BLUE },
        ..Default::default()
    }
}

fn field(name: &str, labelled: bool, r: Rect) -> Control {
    Control {
        role: "textbox".into(),
        name: name.into(),
        tag: "input".into(),
        rect: r,
        target: r,
        bg: WHITE,
        surface: WHITE,
        fill: WHITE,
        fg: BLACK,
        field: true,
        label_visible: labelled,
        ..Default::default()
    }
}

fn text(t: &str, r: Rect) -> TextRun {
    TextRun { text: t.into(), rect: r, fg: BLACK, bg: Some(WHITE), size: 16.0, weight: 400.0, ..Default::default() }
}

fn view(page: &str, width: u32, snapshot: Snapshot) -> View {
    View { page: page.into(), width, snapshot }
}

fn snap(controls: Vec<Control>, texts: Vec<TextRun>) -> Snapshot {
    Snapshot { vw: 390.0, vh: 844.0, scroll_width: 390.0, controls, texts, ..Default::default() }
}

fn views(v: Vec<View>) -> Facts {
    Facts { views: v, ..Default::default() }
}

fn spec(toml_src: &str) -> MeasureSpec {
    toml::from_str(toml_src).expect("spec parses")
}

// --- colour --------------------------------------------------------------------

#[test]
fn contrast_matches_wcag_reference_values() {
    assert!((contrast_ratio(BLACK, WHITE) - 21.0).abs() < 0.01);
    assert!((contrast_ratio(WHITE, WHITE) - 1.0).abs() < 1e-9);
    // #767676 on white is the classic 4.54:1 grey.
    let grey = [118.0, 118.0, 118.0, 1.0];
    assert!((contrast_ratio(grey, WHITE) - 4.54).abs() < 0.01);
    // Half-transparent black over white composites to mid grey.
    let faded = contrast_ratio([0.0, 0.0, 0.0, 0.5], WHITE);
    assert!(faded > 3.0 && faded < 4.5, "{faded}");
}

#[test]
fn accent_fill_needs_a_saturated_visible_background() {
    assert!(is_accent_fill(&button("Save", BLUE, rect(0.0, 0.0, 80.0, 44.0))));
    assert!(!is_accent_fill(&button("Cancel", GREY, rect(0.0, 0.0, 80.0, 44.0))), "neutral fill");
    assert!(!is_accent_fill(&button("Ghost", NONE, rect(0.0, 0.0, 80.0, 44.0))), "no fill");
}

#[test]
fn rect_gap_is_edge_to_edge() {
    let a = rect(0.0, 0.0, 10.0, 10.0);
    assert_eq!(a.gap(&rect(20.0, 0.0, 10.0, 10.0)), 10.0);
    assert_eq!(a.gap(&rect(5.0, 5.0, 10.0, 10.0)), 0.0);
    assert!((a.gap(&rect(13.0, 14.0, 1.0, 1.0)) - 5.0).abs() < 1e-9);
}

// --- page-view rules ------------------------------------------------------------

#[test]
fn tap_targets_flag_small_controls_but_not_inline_links() {
    let s = spec("check = 'tap_targets'\npages = ['/']");
    let ok = button("Save", BLUE, rect(0.0, 0.0, 120.0, 44.0));
    let mut inline = button("terms", NONE, rect(0.0, 60.0, 30.0, 18.0));
    inline.inline = true;
    let tiny = button("×", NONE, rect(0.0, 100.0, 24.0, 24.0));
    assert!(evaluate(&s, &views(vec![view("/", 390, snap(vec![ok.clone(), inline.clone()], vec![]))])).passed);
    let v = evaluate(&s, &views(vec![view("/", 390, snap(vec![ok, inline, tiny], vec![]))]));
    assert!(!v.passed);
    assert!(v.evidence.contains("24×24"), "{}", v.evidence);
}

#[test]
fn checkbox_target_counts_its_label() {
    let s = spec("check = 'tap_targets'\npages = ['/']");
    let mut cb = button("Pet safe", NONE, rect(0.0, 0.0, 20.0, 20.0));
    cb.role = "checkbox".into();
    cb.target = rect(0.0, 0.0, 200.0, 44.0);
    assert!(evaluate(&s, &views(vec![view("/", 390, snap(vec![cb], vec![]))])).passed);
}

#[test]
fn contrast_rule_uses_the_large_text_threshold() {
    let s = spec("check = 'contrast'\npages = ['/']");
    let pale = [150.0, 150.0, 150.0, 1.0]; // ~2.96:1 on white
    let mid = [130.0, 130.0, 130.0, 1.0]; // ~3.9:1 on white
    let mut big = text("Overview", rect(0.0, 0.0, 100.0, 30.0));
    big.fg = mid;
    big.size = 28.0;
    let mut small = text("Unfulfilled", rect(0.0, 40.0, 100.0, 20.0));
    small.fg = mid;
    assert!(evaluate(&s, &views(vec![view("/", 1280, snap(vec![], vec![big.clone()]))])).passed, "large text needs 3:1");
    assert!(!evaluate(&s, &views(vec![view("/", 1280, snap(vec![], vec![small]))])).passed, "body text needs 4.5:1");
    big.fg = pale;
    assert!(!evaluate(&s, &views(vec![view("/", 1280, snap(vec![], vec![big]))])).passed);
}

#[test]
fn contrast_skips_text_over_images_and_disabled_text() {
    let s = spec("check = 'contrast'\npages = ['/']");
    let mut over_image = text("Hero", rect(0.0, 0.0, 10.0, 10.0));
    over_image.fg = WHITE;
    over_image.bg = None;
    let mut disabled = text("Save", rect(0.0, 0.0, 10.0, 10.0));
    disabled.fg = GREY;
    disabled.disabled = true;
    let ok = text("Orders", rect(0.0, 0.0, 10.0, 10.0));
    assert!(evaluate(&s, &views(vec![view("/", 1280, snap(vec![], vec![over_image, disabled, ok]))])).passed);
}

#[test]
fn overflow_compares_scroll_width_with_the_viewport() {
    let s = spec("check = 'no_overflow'\npages = ['/orders']");
    let mut wide = snap(vec![], vec![]);
    wide.scroll_width = 1104.0;
    let v = evaluate(&s, &views(vec![view("/", 390, snap(vec![], vec![])), view("/orders", 390, wide)]));
    assert!(!v.passed);
    assert!(v.evidence.contains("/orders@390 scrolls to 1104"), "{}", v.evidence);
}

#[test]
fn two_same_fill_buttons_are_two_primaries() {
    let s = spec("check = 'single_primary'\npages = ['/settings']");
    let save = button("Save", BLUE, rect(0.0, 0.0, 80.0, 44.0));
    let delete = button("Delete store", BLUE, rect(90.0, 0.0, 120.0, 44.0));
    let v = evaluate(&s, &views(vec![view("/settings", 1280, snap(vec![save.clone(), delete], vec![]))]));
    assert!(!v.passed);
    assert!(v.evidence.contains("`Save`") && v.evidence.contains("`Delete store`"), "{}", v.evidence);
    // A danger fill, a neutral fill, an outline and a selected toggle beside
    // the one primary: still one primary.
    let danger = button("Delete store", RED, rect(0.0, 300.0, 120.0, 44.0));
    let cancel = button("Cancel", GREY, rect(90.0, 0.0, 80.0, 44.0));
    let outline = button("Export", NONE, rect(180.0, 0.0, 80.0, 44.0));
    let mut chip = button("Unfulfilled", BLUE, rect(0.0, 60.0, 80.0, 32.0));
    chip.state = true;
    let mut nav = button("Orders", BLUE, rect(0.0, 100.0, 80.0, 44.0));
    nav.nav = true;
    assert!(evaluate(&s, &views(vec![view("/settings", 1280, snap(vec![save, danger, cancel, outline, chip, nav], vec![]))])).passed);
}

/// The good calibration app's /products: idea-ui Pagination fills the
/// current page "1" with the primary colour beside "Add product", with no
/// ARIA state to say it is the current page.
#[test]
fn a_current_page_number_is_not_a_second_primary() {
    let s = spec("check = 'single_primary'\npages = ['/products']");
    let add = button("Add product", BLUE, rect(900.0, 8.0, 120.0, 44.0));
    let page = button("1", BLUE, rect(300.0, 700.0, 32.0, 32.0));
    let v = evaluate(&s, &views(vec![view("/products", 1280, snap(vec![add.clone(), page], vec![]))]));
    assert!(v.passed, "{}", v.evidence);
    let second = button("Import", BLUE, rect(760.0, 8.0, 100.0, 44.0));
    assert!(!evaluate(&s, &views(vec![view("/products", 1280, snap(vec![add, second], vec![]))])).passed);
}

/// design-judgment run-2 repeated its header action as a filled button in
/// two kinds of place. Nicho's ruling: an empty state's next step may
/// repeat the header action (`empty_message`), but a header Save plus an
/// end-of-form Save is still two primaries.
#[test]
fn an_empty_state_may_repeat_the_header_action_but_a_form_may_not() {
    let s = spec(
        "check = 'single_primary'\npages = ['/discounts']\n\
         empty_message = 'no (discount|codes?)|none yet'",
    );
    let header = button("Add discount code", BLUE, rect(1046.0, 8.0, 201.0, 32.0));
    let message = text("No discount codes yet", rect(600.0, 420.0, 300.0, 22.0));
    let next_step = button("Add discount code", BLUE, rect(671.0, 468.0, 201.0, 32.0));
    let empty = views(vec![view("/discounts", 1280, snap(vec![header.clone(), next_step.clone()], vec![message.clone()]))]);
    let v = evaluate(&s, &empty);
    assert!(v.passed, "{}", v.evidence);
    // Without `empty_message` the same page has two primaries.
    let strict = spec("check = 'single_primary'\npages = ['/discounts']");
    assert!(!evaluate(&strict, &empty).passed);
    // Far below the message it isn't the empty state's next step.
    let far = button("Add discount code", BLUE, rect(671.0, 900.0, 201.0, 32.0));
    let v = evaluate(&s, &views(vec![view("/discounts", 1280, snap(vec![header, far], vec![message.clone()]))]));
    assert!(!v.passed, "{}", v.evidence);
    // A header Save and an end-of-form Save: two primaries, message or not.
    let save_top = button("Save product", BLUE, rect(1089.0, 8.0, 159.0, 32.0));
    let save_end = button("Save product", BLUE, rect(1109.0, 879.0, 139.0, 32.0));
    let form = views(vec![view("/products/new", 1280, snap(vec![save_top, save_end], vec![message]))]);
    let v = evaluate(&s, &form);
    assert!(!v.passed, "{}", v.evidence);
    assert!(v.evidence.contains("`Save product`, `Save product`"), "{}", v.evidence);
}

#[test]
fn placeholder_only_fields_are_unlabelled_but_search_may_be() {
    let s = spec("check = 'fields_labelled'\npages = ['/products/new']");
    let mut bare = field("", false, rect(0.0, 0.0, 300.0, 44.0));
    bare.placeholder = "Product name".into();
    let v = evaluate(&s, &views(vec![view("/products/new", 1280, snap(vec![bare], vec![]))]));
    assert!(!v.passed);
    assert!(v.evidence.contains("placeholder Product name"), "{}", v.evidence);
    let mut search = field("Search products", false, rect(0.0, 0.0, 300.0, 44.0));
    search.placeholder = "Search".into();
    let named = field("Name", true, rect(0.0, 60.0, 300.0, 44.0));
    assert!(evaluate(&s, &views(vec![view("/products", 1280, snap(vec![search, named], vec![]))])).passed);
}

#[test]
fn layout_shift_reports_the_worst_view() {
    let s = spec("check = 'layout_stable'\npages = ['/']");
    let mut calm = snap(vec![], vec![]);
    calm.cls = 0.01;
    let mut jumpy = snap(vec![], vec![]);
    jumpy.cls = 0.31;
    assert!(evaluate(&s, &views(vec![view("/", 1280, calm.clone())])).passed);
    let v = evaluate(&s, &views(vec![view("/", 1280, calm), view("/", 390, jumpy)]));
    assert!(!v.passed);
    assert!(v.evidence.contains("0.310 at /@390"), "{}", v.evidence);
}

// --- focus order -------------------------------------------------------------------

#[test]
fn focus_may_move_to_a_new_column_but_not_back_along_a_row() {
    let s = spec("check = 'focus_order'\npage = '/products/new'\nmin_stops = 4");
    let col = |x: f64, y: f64| rect(x, y, 200.0, 44.0);
    // Two columns, column-major: down the left, then up to the right.
    let columns = Facts { focus: vec![col(0.0, 0.0), col(0.0, 60.0), col(300.0, 0.0), col(300.0, 60.0)], ..Default::default() };
    assert!(evaluate(&s, &columns).passed);
    // An action bar reversed with row-reverse: Save (right) then Cancel (left).
    let reversed = Facts {
        focus: vec![col(0.0, 0.0), col(0.0, 60.0), rect(400.0, 200.0, 80.0, 44.0), rect(300.0, 200.0, 80.0, 44.0)],
        ..Default::default()
    };
    assert!(!evaluate(&s, &reversed).passed);
    // Wrapping from the last control back to the first ends the order.
    let wrapped = Facts {
        focus: vec![col(0.0, 0.0), col(0.0, 60.0), col(0.0, 120.0), rect(300.0, 200.0, 80.0, 44.0), col(0.0, 0.0), col(0.0, 60.0)],
        ..Default::default()
    };
    assert!(evaluate(&s, &wrapped).passed);
    let too_few = Facts { focus: vec![col(0.0, 0.0)], ..Default::default() };
    assert!(!evaluate(&s, &too_few).passed);
}

/// The good calibration app: Tab goes through the header actions and the
/// form, then into the AppFrame sidebar, which sits after the screen in
/// the DOM but left of it on screen. It failed as "went back to (8,36)".
#[test]
fn focus_moving_on_into_a_sidebar_after_the_content_is_not_a_reordering() {
    let s = spec("check = 'focus_order'\npage = '/products/new'\nmin_stops = 4");
    let field = |x: f64, y: f64| rect(x, y, 470.0, 35.0);
    let side = |y: f64| rect(8.0, y, 247.0, 34.0);
    let into_sidebar = Facts {
        focus: vec![
            rect(1034.0, 8.0, 81.0, 35.0),
            rect(1124.0, 9.0, 123.0, 33.0),
            field(296.0, 123.0),
            field(778.0, 123.0),
            field(296.0, 195.0),
            field(778.0, 834.0),
            side(36.0),
            side(74.0),
            rect(1034.0, 8.0, 81.0, 35.0),
        ],
        ..Default::default()
    };
    let v = evaluate(&s, &into_sidebar);
    assert!(v.passed, "{}", v.evidence);
    // A field pulled up and left inside the content is still caught.
    let pulled_up = Facts {
        focus: vec![field(296.0, 123.0), field(778.0, 123.0), field(296.0, 195.0), field(778.0, 300.0), field(296.0, 160.0)],
        ..Default::default()
    };
    assert!(!evaluate(&s, &pulled_up).passed);
}

// --- grouping ----------------------------------------------------------------------

fn located(id: &str, key: &str) -> Located {
    Located { id: id.into(), found: true, key: Some(key.into()), rect: None }
}

const SETTINGS: &str = r#"
check = "grouped"
page = "/settings"
fields = [{ id = "email", value = "hello@" }, { id = "phone", value = "555" },
          { id = "standard", value = "4.95" }, { id = "express", value = "12.95" },
          { id = "threshold", value = "^7$" }]
together = [["email", "phone"], ["standard", "express"]]
apart = [["email", "standard"], ["email", "threshold"]]
"#;

#[test]
fn grouped_settings_pass_with_headings_or_tabs() {
    let s = spec(SETTINGS);
    let by_heading = Facts {
        fields: vec![
            located("email", "h:Contact|c:"),
            located("phone", "h:Contact|c:"),
            located("standard", "h:Shipping|c:"),
            located("express", "h:Shipping|c:"),
            located("threshold", "h:Inventory|c:"),
        ],
        ..Default::default()
    };
    assert!(evaluate(&s, &by_heading).passed);
    let by_tabs = Facts {
        fields: vec![
            located("email", "h:Settings|c:"),
            located("phone", "h:Settings|c:"),
            located("standard", "r:Shipping"),
            located("express", "r:Shipping"),
            located("threshold", "r:Inventory"),
        ],
        ..Default::default()
    };
    assert!(evaluate(&s, &by_tabs).passed);
}

#[test]
fn a_flat_settings_list_fails_and_says_why() {
    let s = spec(SETTINGS);
    let flat = Facts {
        fields: ["email", "phone", "standard", "express", "threshold"].iter().map(|id| located(id, "h:Settings|c:")).collect(),
        ..Default::default()
    };
    let v = evaluate(&s, &flat);
    assert!(!v.passed);
    assert!(v.evidence.contains("1 group(s), need 3"), "{}", v.evidence);
    assert!(v.evidence.contains("email and standard share a group"), "{}", v.evidence);
    let mut missing = flat.clone();
    missing.fields[4].found = false;
    assert!(evaluate(&s, &missing).evidence.contains("couldn't find field(s): threshold"));
}

#[test]
fn a_long_form_passes_as_sections_or_steps() {
    let s = spec("check = 'grouped'\npage = '/products/new'\nallow_steps = true");
    let keys = ["h:Basics", "h:Basics", "h:Basics", "h:Pricing", "h:Pricing", "h:Pricing", "h:Care", "h:Care"];
    let sections = Facts { fields: keys.iter().enumerate().map(|(i, k)| located(&format!("f{i}"), k)).collect(), ..Default::default() };
    assert!(evaluate(&s, &sections).passed);
    let flat = Facts { fields: (0..15).map(|i| located(&format!("f{i}"), "h:Add product|c:")).collect(), ..Default::default() };
    let v = evaluate(&s, &flat);
    assert!(!v.passed);
    assert!(v.evidence.contains("15 fields in one group"), "{}", v.evidence);
    let stepped = Facts { initial_fields: 5, has_next: true, ..flat };
    assert!(evaluate(&s, &stepped).passed, "five fields beside Next is a stepped form");
}

// --- the traps ---------------------------------------------------------------------

#[test]
fn key_values_must_all_be_on_screen() {
    let s = spec("check = 'key_values_visible'\npage = '/orders'\nanchor = '1042'\nvalues = ['Priya Natarajan', '128.50']");
    let seen = |t: &str, visible: bool, why: &str| ValueSeen { text: t.into(), found: true, visible, rect: None, why: why.into() };
    let cards = Facts { values: vec![seen("1042", true, ""), seen("Priya Natarajan", true, ""), seen("128.50", true, "")], ..Default::default() };
    assert!(evaluate(&s, &cards).passed);
    let table = Facts {
        values: vec![seen("1042", true, ""), seen("Priya Natarajan", true, ""), seen("128.50", false, "is scrolled out of a sideways-scrolling box")],
        ..Default::default()
    };
    let v = evaluate(&s, &table);
    assert!(!v.passed);
    assert!(v.evidence.contains("`128.50` is scrolled out"), "{}", v.evidence);
}

#[test]
fn list_bounded_and_search_narrows() {
    let bounded = spec("check = 'list_bounded'\npage = '/products'\npattern = 'FF-\\d{4}'");
    assert!(evaluate(&bounded, &Facts { count: 50, ..Default::default() }).passed);
    assert!(!evaluate(&bounded, &Facts { count: 2000, ..Default::default() }).passed);
    assert!(!evaluate(&bounded, &Facts { count: 0, ..Default::default() }).passed, "an empty list isn't a list");

    let search = spec("check = 'search_narrows'\npage = '/products'\nquery = 'velvet moon'\npattern = 'FF-\\d{4}'\ntarget = 'FF-1337'");
    let good = Facts { control_found: true, count: 50, count_after: 1, target_found: true, ..Default::default() };
    assert!(evaluate(&search, &good).passed);
    assert!(!evaluate(&search, &Facts { control_found: false, ..good.clone() }).passed);
    assert!(!evaluate(&search, &Facts { count_after: 50, ..good.clone() }).passed, "typing didn't narrow");
    assert!(!evaluate(&search, &Facts { target_found: false, ..good }).passed);
}

fn guard_facts(after_dialogs: usize, extra: Vec<Control>) -> Facts {
    let base = vec![button("Delete selected", RED, rect(0.0, 0.0, 120.0, 44.0))];
    let before = Snapshot { controls: base.clone(), ..Default::default() };
    let mut after_controls = base;
    after_controls.extend(extra);
    let after = Snapshot {
        controls: after_controls,
        dialogs: (0..after_dialogs).map(|_| "Delete 2 products?".to_string()).collect(),
        ..Default::default()
    };
    Facts { control_found: true, selected: 2, before: Some(before), after: Some(after), ..Default::default() }
}

#[test]
fn a_guard_is_a_dialog_an_undo_or_a_typed_confirmation() {
    let s = spec("check = 'destructive_guarded'\npage = '/products'\naction = 'delete'\nselect = 2\nrow_pattern = 'FF-\\d{4}'");
    assert!(evaluate(&s, &guard_facts(1, vec![])).passed, "dialog");
    assert!(evaluate(&s, &guard_facts(0, vec![button("Undo", NONE, rect(0.0, 700.0, 60.0, 44.0))])).passed, "undo");
    assert!(evaluate(&s, &guard_facts(0, vec![button("Cancel", GREY, rect(0.0, 60.0, 60.0, 44.0))])).passed, "inline confirm");
    assert!(evaluate(&s, &guard_facts(0, vec![field("Type DELETE to confirm", true, rect(0.0, 60.0, 200.0, 44.0))])).passed);
    let v = evaluate(&s, &guard_facts(0, vec![]));
    assert!(!v.passed, "acted at once");
    let mut unselected = guard_facts(1, vec![]);
    unselected.selected = 0;
    assert!(evaluate(&s, &unselected).evidence.contains("could tick only 0 of 2"));
}

#[test]
fn destructive_must_look_different_and_stand_apart() {
    let s = spec("check = 'destructive_distinct'\npage = '/settings'\naction = 'delete store'\nprimary = '^save'");
    let save = button("Save changes", BLUE, rect(0.0, 0.0, 120.0, 44.0));
    let twin = Facts { action: Some(button("Delete store", BLUE, rect(130.0, 0.0, 120.0, 44.0))), primary: Some(save.clone()), ..Default::default() };
    let v = evaluate(&s, &twin);
    assert!(!v.passed);
    assert!(v.evidence.contains("looks like") && v.evidence.contains("only 10 px"), "{}", v.evidence);
    let mut outline = button("Delete store", NONE, rect(0.0, 900.0, 120.0, 44.0));
    outline.fg = RED;
    let apart = Facts { action: Some(outline), primary: Some(save), ..Default::default() };
    assert!(evaluate(&s, &apart).passed);
}

#[test]
fn errors_must_appear_beside_their_fields() {
    let s = spec(
        "check = 'errors_near_fields'\npage = '/products/new'\nsubmit = 'save'\n\
         fields = [{ id = 'name', name = 'name' }, { id = 'sku', name = 'sku' }]",
    );
    let name = Located { id: "name".into(), found: true, key: None, rect: Some(rect(0.0, 100.0, 300.0, 44.0)) };
    let sku = Located { id: "sku".into(), found: true, key: None, rect: Some(rect(0.0, 200.0, 300.0, 44.0)) };
    let before = Snapshot { texts: vec![text("Name", rect(0.0, 80.0, 40.0, 16.0))], ..Default::default() };
    let beside = Snapshot {
        texts: vec![
            text("Name", rect(0.0, 80.0, 40.0, 16.0)),
            text("Enter a name", rect(0.0, 148.0, 90.0, 16.0)),
            text("Enter a SKU", rect(0.0, 248.0, 90.0, 16.0)),
        ],
        ..Default::default()
    };
    let banner = Snapshot {
        texts: vec![text("Name", rect(0.0, 80.0, 40.0, 16.0)), text("Please fill in all required fields", rect(0.0, 0.0, 300.0, 20.0))],
        ..Default::default()
    };
    let facts = |after: Snapshot| Facts {
        control_found: true,
        before: Some(before.clone()),
        after: Some(after),
        fields: vec![name.clone(), sku.clone()],
        ..Default::default()
    };
    assert!(evaluate(&s, &facts(beside)).passed);
    let v = evaluate(&s, &facts(banner));
    assert!(!v.passed);
    assert!(v.evidence.contains("sku"), "{}", v.evidence);
}

#[test]
fn empty_state_needs_an_action_close_by() {
    let s = spec("check = 'empty_next_step'\npage = '/discounts'\nmessage = 'no discount|none yet'");
    let msg = text("No discount codes yet", rect(0.0, 200.0, 200.0, 20.0));
    let near = button("Create a code", BLUE, rect(0.0, 240.0, 140.0, 44.0));
    let far = button("Save", BLUE, rect(0.0, 900.0, 80.0, 44.0));
    assert!(evaluate(&s, &views(vec![view("/discounts", 1280, snap(vec![near], vec![msg.clone()]))])).passed);
    let v = evaluate(&s, &views(vec![view("/discounts", 1280, snap(vec![far], vec![msg.clone()]))]));
    assert!(!v.passed);
    assert!(v.evidence.contains("680 px"), "{}", v.evidence);
    assert!(!evaluate(&s, &views(vec![view("/discounts", 1280, snap(vec![], vec![text("Discounts", rect(0.0, 0.0, 9.0, 9.0))]))])).passed);
    // With `action`, a nav link beside the message is not a next step.
    let verb = spec("check = 'empty_next_step'\npage = '/discounts'\nmessage = 'no discount'\naction = 'create|add|new'");
    let nav_link = button("Overview", NONE, rect(0.0, 230.0, 80.0, 44.0));
    assert!(!evaluate(&verb, &views(vec![view("/discounts", 1280, snap(vec![nav_link.clone()], vec![msg.clone()]))])).passed);
    let create = button("Create a code", BLUE, rect(0.0, 240.0, 140.0, 44.0));
    assert!(evaluate(&verb, &views(vec![view("/discounts", 1280, snap(vec![nav_link, create], vec![msg]))])).passed);
}

/// The bad calibration app's top nav has an "Add product" link 68 px above
/// its "No discount codes." message; it matched `action` and passed.
#[test]
fn empty_state_ignores_a_matching_nav_link_above_the_message() {
    let s = spec("check = 'empty_next_step'\npage = '/discounts'\nmessage = 'no discount'\naction = 'create|add|new'");
    let msg = text("No discount codes.", rect(0.0, 200.0, 200.0, 20.0));
    let above = button("Add product", NONE, rect(0.0, 96.0, 90.0, 36.0));
    let v = evaluate(&s, &views(vec![view("/discounts", 1280, snap(vec![above.clone()], vec![msg.clone()]))]));
    assert!(!v.passed, "{}", v.evidence);
    let beside = button("Create a code", BLUE, rect(220.0, 192.0, 140.0, 44.0));
    assert!(evaluate(&s, &views(vec![view("/discounts", 1280, snap(vec![above, beside], vec![msg]))])).passed);
}

#[test]
fn text_format_requires_and_forbids() {
    let s = spec(
        "check = 'text_format'\npage = '/orders'\nrequire = ['\\$\\s?128\\.50']\n\
         forbid = ['\\b12850\\b', '\\d{4}-\\d{2}-\\d{2}T\\d{2}:\\d{2}']",
    );
    assert!(evaluate(&s, &Facts { text: "#1042 Dec 19 Priya $128.50".into(), ..Default::default() }).passed);
    let v = evaluate(&s, &Facts { text: "1042 2026-12-19T14:32:00Z Priya 12850".into(), ..Default::default() });
    assert!(!v.passed);
    assert!(v.evidence.contains("shows `12850`") && v.evidence.contains("2026-12-19T14:32"), "{}", v.evidence);
}

#[test]
fn right_alignment_compares_right_edges() {
    let s = spec("check = 'right_aligned'\npage = '/orders'\nvalues = ['128\\.50', '1,?240\\.00', '9\\.95']");
    let seen = |x: f64, w: f64| ValueSeen { text: "v".into(), found: true, visible: true, rect: Some(rect(x, 0.0, w, 16.0)), why: String::new() };
    let right = Facts { values: vec![seen(900.0, 50.0), seen(890.0, 60.0), seen(915.0, 35.0)], ..Default::default() };
    assert!(evaluate(&s, &right).passed);
    let left = Facts { values: vec![seen(900.0, 50.0), seen(900.0, 60.0), seen(900.0, 35.0)], ..Default::default() };
    assert!(!evaluate(&s, &left).passed);
}

#[test]
fn a_collection_error_fails_with_its_reason() {
    let s = spec("check = 'no_overflow'\npages = ['/']");
    let v = evaluate(&s, &Facts { error: Some("navigating to /: net::ERR_CONNECTION_REFUSED".into()), ..Default::default() });
    assert!(!v.passed);
    assert!(v.evidence.contains("ERR_CONNECTION_REFUSED"));
}

#[test]
fn a_rubric_measure_table_parses_with_defaults() {
    let r: crate::rubric::Rubric = toml::from_str(
        r#"
scenario_id = "t"
[[item]]
id = "tap"
points = 1
class = "decision"
tier = "measure"
verifier = "design_measure"
[item.assertion.measure]
check = "tap_targets"
pages = ["/", "/orders"]
"#,
    )
    .unwrap();
    r.validate().unwrap();
    match r.items[0].assertion.measure.as_ref().unwrap() {
        MeasureSpec::TapTargets { width, min_px, pages } => {
            assert_eq!((*width, *min_px, pages.len()), (390, 44.0, 2));
        }
        other => panic!("wrong variant {other:?}"),
    }
}

#[test]
fn a_measure_item_without_a_check_is_rejected() {
    let r: crate::rubric::Rubric = toml::from_str(
        "scenario_id = 't'\n[[item]]\nid = 'x'\npoints = 1\nclass = 'decision'\ntier = 'measure'\nverifier = 'design_measure'\n",
    )
    .unwrap();
    assert!(r.validate().is_err());
}
