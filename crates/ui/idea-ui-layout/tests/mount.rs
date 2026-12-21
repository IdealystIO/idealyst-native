//! Mount coverage on `host_mock::Harness`: each layout draws the form
//! its width calls for.

use std::cell::Cell;
use std::rc::Rc;

use host_mock::Harness;
use idea_ui::{install_idea_theme, light_theme, Typography};
use idea_ui_layout::{
    Action, ActionMenu, Blank, HeaderWayBack, InspectorPhone, ListLoading, ListPhase, ListStates, Page, PageFrame, PageHeader, PageVariant,
    PinnedPane, SplitMode, SplitView,
};
use runtime_core::{signal, ui, viewport_size, Element, IconData, Ref, ScrollViewHandle, Signal, ViewportSize};

const PHONE: f32 = 390.0;
const TABLET: f32 = 820.0;
const DESKTOP: f32 = 1440.0;

struct Mounted {
    h: Harness,
    _realized: runtime_scene::Realized<host_mock::Node>,
}

impl Mounted {
    fn log(&self) -> String {
        self.h.take_log().join("\n")
    }
}

/// Mount `build`'s tree in a window `width` wide.
fn mount_at(width: f32, build: impl FnOnce() -> Element) -> Mounted {
    host_mock::pump::install_scheduler();
    let h = Harness::new();
    let tree = h.world.enter(|| {
        install_idea_theme(light_theme());
        viewport_size().set(ViewportSize::new(width, 800.0));
        build()
    });
    h.flush();
    let realized = h.mount(tree);
    h.flush();
    Mounted { h, _realized: realized }
}

fn noop() -> Rc<dyn Fn()> {
    Rc::new(|| {})
}

const GLYPH: IconData = icons_lucide::PLUS;

fn header() -> Element {
    ui! {
        PageHeader(
            title = "Ramp 4".to_string(),
            actions = vec![Action::new("Add heading", noop()).icon(GLYPH).primary(), Action::new("Export", noop())],
            menu = vec![Action::new("Archive", noop())],
        )
    }
}

/// What the sheet form mounts as it opens and the anchored form does not:
/// the sheet is a `Modal`.
const SHEET_MARK: &str = "presence_placeholder";

/// Regression: a phone header with nothing to fold (a primary alone, no
/// record menu) drew an empty ⋮ anyway. Its node took the row's gap, so
/// the primary stopped a gap short of the gutter, off the toolbar's edge
/// (LumiTask, 2026-11-27: 382 vs 390 of 402).
#[test]
fn regression_a_phone_header_with_nothing_to_fold_has_no_menu() {
    let m = mount_at(PHONE, || {
        ui! {
            PageHeader(
                title = "Home".to_string(),
                actions = vec![Action::new("Add", noop()).icon(GLYPH).primary()],
            )
        }
    });
    let log = m.log();
    assert!(log.contains("\"Home\""), "{log}");
    let pressables = m.h.shared.press_by_node.borrow().len();
    assert_eq!(pressables, 1, "the primary's glyph alone, no ⋮ with nothing in it:\n{log}");
}

#[test]
fn a_phone_header_collapses_its_primary_and_folds_the_rest_into_one_sheet() {
    let m = mount_at(PHONE, header);
    let closed = m.log();
    assert!(closed.contains("\"Ramp 4\""), "{closed}");
    assert!(!closed.contains("\"Add heading\""), "the primary is its glyph alone on a phone:\n{closed}");
    assert!(!closed.contains("\"Export\""), "a second verb has no button on a phone:\n{closed}");
    assert!(!closed.contains(SHEET_MARK), "a closed menu mounts no sheet:\n{closed}");

    // Pressable 0 is the primary's glyph, 1 the one ⋮.
    (m.h.press_handler(1))();
    m.h.flush();
    let open = m.log();
    assert!(open.contains(SHEET_MARK), "the phone's menu is a sheet:\n{open}");
    assert!(open.contains("\"Export\""), "the folded verb is in the menu:\n{open}");
    assert!(open.contains("\"Archive\""), "so is the record's menu:\n{open}");
    assert!(!open.contains("\"Add heading\""), "the primary never folds into the menu:\n{open}");
}

/// A verb kept on a phone is not also in the ⋮; the verbs that fold are.
#[test]
fn a_kept_verb_is_not_in_the_phone_menu() {
    let m = mount_at(PHONE, || {
        ui! {
            PageHeader(
                title = "Tasks".to_string(),
                actions = vec![
                    Action::new("Search", noop()).icon(icons_lucide::SEARCH).keep_on_phone(),
                    Action::new("Add task", noop()).icon(GLYPH).primary(),
                    Action::new("Export", noop()),
                ],
            )
        }
    });
    let _ = m.log();
    // Pressable 0 is the kept Search glyph, 1 the primary, 2 the ⋮.
    (m.h.press_handler(2))();
    m.h.flush();
    let open = m.log();
    assert!(open.contains("\"Export\""), "the folded verb is in the menu:\n{open}");
    assert!(!open.contains("\"Search\""), "the kept verb is not:\n{open}");
}

/// The log of a phone header's ⋮ once opened, with a toggle verb that
/// folded into it (past the row's glyph room) `on` or off.
fn folded_toggle_menu(on: bool) -> String {
    let m = mount_at(PHONE, || {
        ui! {
            PageHeader(
                title = "Session".to_string(),
                actions = vec![
                    Action::new("Preview", noop()).icon(icons_lucide::X).glyph(),
                    Action::new("Details", noop()).icon(icons_lucide::CHECK).glyph().selected(on),
                    Action::new("Send", noop()).icon(GLYPH).primary(),
                ],
            )
        }
    });
    let _ = m.log();
    // Pressable 0 is the kept Preview glyph, 1 the primary, 2 the ⋮.
    (m.h.press_handler(2))();
    m.h.flush();
    m.log()
}

/// ade #964: a toggle verb folded into a menu still says it is on: its
/// row carries a check while `selected` reads true, and none while false.
#[test]
fn regression_964_a_folded_toggle_shows_a_check_while_on() {
    let on = folded_toggle_menu(true);
    let off = folded_toggle_menu(false);
    assert!(on.contains("\"Details\"") && off.contains("\"Details\""), "the toggle folds into the ⋮:\n{on}");
    let icons = |log: &str| log.matches("icon").count();
    assert!(icons(&on) > icons(&off), "the on row draws one more glyph, its check:\nON\n{on}\nOFF\n{off}");
}

/// LumiTask #64: a header verb could run only one handler, so two creating
/// verbs ("New type", "Add unit") could not become one "+ Add" with a menu.
/// `Action::menu` opens its verbs under the button, wide or on a phone.
#[test]
fn regression_a_header_menu_verb_opens_its_verbs() {
    for width in [PHONE, TABLET, DESKTOP] {
        let ran = Rc::new(Cell::new(0));
        let count = ran.clone();
        let m = mount_at(width, move || {
            let add_unit: Rc<dyn Fn()> = Rc::new(move || count.set(count.get() + 1));
            ui! {
                PageHeader(
                    title = "Equipment".to_string(),
                    actions = vec![
                        Action::menu("Add", vec![Action::new("Unit", add_unit), Action::new("Type", noop())])
                            .icon(GLYPH)
                            .primary(),
                    ],
                )
            }
        });
        let closed = m.log();
        assert!(!closed.contains("\"Unit\""), "{width}: closed until pressed:\n{closed}");
        // The header's only pressable is the primary.
        (m.h.press_handler(0))();
        m.h.flush();
        let open = m.log();
        assert!(open.contains("\"Unit\"") && open.contains("\"Type\""), "{width}: its verbs open:\n{open}");
        assert_eq!(open.contains(SHEET_MARK), width == PHONE, "{width}: a sheet on a phone only:\n{open}");
        m.h.press_labelled("Unit");
        m.h.flush();
        assert_eq!(ran.get(), 1, "{width}: an entry runs its verb");
    }
}

/// Folded into a phone's ⋮, a menu verb's entries stand in its place.
#[test]
fn a_folded_menu_verb_lists_its_verbs_in_the_phone_menu() {
    let m = mount_at(PHONE, || {
        ui! {
            PageHeader(
                title = "Equipment".to_string(),
                actions = vec![
                    Action::new("Export", noop()),
                    Action::menu("Import", vec![Action::new("From CSV", noop()), Action::new("From Excel", noop())]),
                ],
            )
        }
    });
    let _ = m.log();
    // No primary and no kept verbs: pressable 0 is the ⋮.
    (m.h.press_handler(0))();
    m.h.flush();
    let open = m.log();
    assert!(open.contains("\"From CSV\"") && open.contains("\"From Excel\""), "{open}");
    assert!(!open.contains("\"Import\""), "the menu verb itself is not a row:\n{open}");
}

#[test]
fn a_wide_header_labels_its_verbs_and_keeps_the_record_menu_anchored() {
    for width in [TABLET, DESKTOP] {
        let m = mount_at(width, header);
        let closed = m.log();
        assert!(closed.contains("\"Add heading\""), "{width}:\n{closed}");
        assert!(closed.contains("\"Export\""), "{width}:\n{closed}");

        // Pressable 0 is the record's ⋮, right after the title.
        (m.h.press_handler(0))();
        m.h.flush();
        let open = m.log();
        assert!(!open.contains(SHEET_MARK), "{width}: an anchored menu, not a sheet:\n{open}");
        assert!(open.contains("\"Archive\""), "{width}:\n{open}");
        assert!(!open.contains("\"Export\""), "{width}: a verb with a button is not also in the menu:\n{open}");
    }
}

#[test]
fn an_action_menu_entry_closes_the_surface_and_runs_once_at_either_form() {
    for width in [PHONE, DESKTOP] {
        let ran = Rc::new(Cell::new(0));
        let count = ran.clone();
        let m = mount_at(width, move || {
            let run: Rc<dyn Fn()> = Rc::new(move || count.set(count.get() + 1));
            ui! { ActionMenu(actions = vec![Action::new("Rename", run)]) }
        });
        m.log();
        (m.h.press_handler(0))();
        m.h.flush();
        let open = m.log();
        assert!(open.contains("\"Rename\""), "{width}:\n{open}");
        m.h.press_labelled("Rename");
        m.h.flush();
        assert_eq!(ran.get(), 1, "{width}");
    }
}

#[test]
fn a_menu_entry_does_nothing_while_its_verb_is_disabled() {
    let ran = Rc::new(Cell::new(0));
    let count = ran.clone();
    let m = mount_at(PHONE, move || {
        let run: Rc<dyn Fn()> = Rc::new(move || count.set(count.get() + 1));
        ui! { ActionMenu(actions = vec![Action::new("Delete", run).disabled(true)]) }
    });
    (m.h.press_handler(0))();
    m.h.flush();
    m.h.press_labelled("Delete");
    m.h.flush();
    assert_eq!(ran.get(), 0);
}

/// The pressable whose subtree shows `label`.
fn pressable_showing(h: &Harness, label: &str) -> host_mock::Node {
    let quoted = format!("text {label:?}");
    let text = h
        .shared
        .kinds
        .borrow()
        .iter()
        .find(|(_, kind)| **kind == quoted)
        .map(|(n, _)| *n)
        .unwrap_or_else(|| panic!("no text {label:?} mounted"));
    let mut node = text;
    while !h.kind_of(node).is_some_and(|k| k.starts_with("pressable")) {
        node = *h.shared.parent.borrow().get(&node).unwrap_or_else(|| panic!("{label:?} is not in a pressable"));
    }
    node
}

/// LumiTask #2880 (ade's session menu): `ActionMenu` drew a disabled
/// Action's row fully enabled (only its press was guarded), and a list
/// could not be grouped. A disabled or busy verb's row is disabled, a
/// busy one spins at its end, and a section draws its heading under a
/// rule, at either form.
#[test]
fn regression_an_action_menu_draws_disabled_busy_and_grouped_entries() {
    for width in [PHONE, DESKTOP] {
        let m = mount_at(width, || {
            ui! {
                ActionMenu(actions = vec![
                    Action::new("Rename", noop()),
                    Action::new("Copy", noop()).busy(true),
                    Action::section("Session", vec![
                        Action::new("Stop its turn", noop()).disabled(true),
                        Action::new("End session", noop()),
                    ]),
                ])
            }
        });
        m.log();
        (m.h.press_handler(0))();
        m.h.flush();
        let open = m.log();
        let disabled = |label: &str| {
            let node = pressable_showing(&m.h, label);
            open.contains(&format!("set_disabled n{node} true"))
        };
        assert!(disabled("Stop its turn"), "{width}: a disabled verb's row is disabled:\n{open}");
        assert!(disabled("Copy"), "{width}: a busy verb's row is disabled:\n{open}");
        assert!(!disabled("Rename") && !disabled("End session"), "{width}: the others are not:\n{open}");
        assert!(open.contains("activity_indicator"), "{width}: the busy row spins:\n{open}");
        assert!(open.contains("\"Session\""), "{width}: the section's heading:\n{open}");
    }
}

#[test]
fn an_action_menu_with_no_entries_draws_no_trigger() {
    let m = mount_at(DESKTOP, || ui! { ActionMenu(actions = Vec::<Action>::new()) });
    let log = m.log();
    assert!(!log.contains("pressable"), "{log}");
}

fn way_back() -> Element {
    ui! { HeaderWayBack(crumbs = vec![idea_ui::Crumb::linked("Projects", noop())], on_back = Some(noop())) }
}

/// ade #980: a phone-width window off iOS and Android drew the trail
/// folded into "…", two presses to go back. It draws the back arrow, one
/// press that pops; from 640 up the trail, its crumbs named. Crossing 640
/// swaps them.
#[test]
fn regression_980_a_phone_width_way_back_is_one_press_on_the_arrow() {
    let popped = Rc::new(Cell::new(0));
    let m = mount_at(PHONE, || {
        let popped = popped.clone();
        ui! {
            HeaderWayBack(
                crumbs = vec![idea_ui::Crumb::linked("Projects", noop())],
                on_back = Some(Rc::new(move || popped.set(popped.get() + 1)) as Rc<dyn Fn()>),
            )
        }
    });
    let phone = m.log();
    assert!(!phone.contains("\"Projects\""), "no trail at phone width:\n{phone}");
    assert_eq!(m.h.shared.press_by_node.borrow().len(), 1, "the arrow alone:\n{phone}");
    (m.h.press_handler(0))();
    assert_eq!(popped.get(), 1, "one press pops");

    let wide = mount_at(DESKTOP, way_back).log();
    assert!(wide.contains("\"Projects\""), "the trail names its crumbs from 640 up:\n{wide}");

    m.h.world.enter(|| viewport_size().set(ViewportSize::new(DESKTOP, 800.0)));
    m.h.flush();
    let crossed = m.log();
    assert!(crossed.contains("\"Projects\""), "widening swaps the arrow for the trail:\n{crossed}");
}

fn page(variant: PageVariant) -> Element {
    ui! {
        Page(
            variant = variant,
            header = ui! { PageHeader(title = "Materials".to_string()) },
            body = ui! { Typography(content = "BODY".to_string()) },
        )
    }
}

/// Only a `Content` page has a page scroller. A scroller round a
/// bounded body rubber-bands the header and competes with the inner
/// scroller's pan, so `Table` and `Blank` mount none.
#[test]
fn only_a_content_page_mounts_a_page_scroller() {
    for width in [PHONE, DESKTOP] {
        assert_eq!(mount_at(width, || page(PageVariant::Content)).h.scroll_view_count(), 1, "{width}");
        assert_eq!(mount_at(width, || page(PageVariant::Table)).h.scroll_view_count(), 0, "{width}");
        assert_eq!(mount_at(width, || page(PageVariant::Blank)).h.scroll_view_count(), 0, "{width}");
    }
}

/// The opacity of each header rule as it is styled: the 1 px, absolutely
/// placed strip a scrolling page lays along its header block's foot.
fn rule_line(h: &Harness) {
    h.set_style_line(|node, rules| {
        let one_px = matches!(rules.height, Some(runtime_core::Tokenized::Literal(runtime_core::Length::Px(px))) if px == 1.0);
        if one_px && rules.position == Some(runtime_core::Position::Absolute) {
            let opacity = rules.opacity.as_ref().map(|o| o.resolve());
            format!("header_rule n{node} opacity={opacity:?}")
        } else {
            format!("apply_style n{node}")
        }
    });
}

/// CrewForge #436: a Content page's header and the content scrolling
/// under it ran together; a Table page has its head row's rule. The rule
/// shows only once the page has left the top, and the screen's own
/// `on_scroll` still hears every offset.
#[test]
fn regression_436_a_content_page_rules_its_header_only_while_scrolled() {
    host_mock::pump::install_scheduler();
    let h = Harness::new();
    rule_line(&h);
    let heard = Rc::new(Cell::new(0.0_f32));
    let tree = h.world.enter(|| {
        install_idea_theme(light_theme());
        viewport_size().set(ViewportSize::new(PHONE, 800.0));
        let heard = heard.clone();
        ui! {
            Page(
                header = ui! { PageHeader(title = "Shift".to_string()) },
                body = ui! { Typography(content = "BODY".to_string()) },
                on_scroll = Some(Rc::new(move |_x: f32, y: f32| heard.set(y)) as Rc<dyn Fn(f32, f32)>),
            )
        }
    });
    h.flush();
    let _realized = h.mount(tree);
    h.flush();
    let rule = |log: &str| log.lines().filter(|l| l.starts_with("header_rule")).last().map(str::to_string);
    let top = h.take_log().join("\n");
    assert!(rule(&top).is_some_and(|l| l.ends_with("opacity=Some(0.0)")), "no rule at the top:\n{top}");

    let scroll = h.scroll_handler(0).expect("a Content page listens to its scroller");
    scroll(0.0, 24.0);
    h.flush();
    let down = h.take_log().join("\n");
    assert!(rule(&down).is_some_and(|l| l.ends_with("opacity=Some(1.0)")), "the rule shows once scrolled:\n{down}");
    assert_eq!(heard.get(), 24.0, "the screen's on_scroll still hears the offset");

    scroll(0.0, 48.0);
    h.flush();
    let further = h.take_log().join("\n");
    assert!(rule(&further).is_none(), "scrolling on does not restyle the rule:\n{further}");

    scroll(0.0, -12.0);
    h.flush();
    let bounce = h.take_log().join("\n");
    assert!(rule(&bounce).is_some_and(|l| l.ends_with("opacity=Some(0.0)")), "a bounce above the top is the top:\n{bounce}");
}

/// The rule is a Content page's: a bounded page has no page scroller,
/// and its table draws its own head rule.
#[test]
fn a_bounded_page_draws_no_header_rule() {
    for variant in [PageVariant::Table, PageVariant::Blank] {
        host_mock::pump::install_scheduler();
        let h = Harness::new();
        rule_line(&h);
        let tree = h.world.enter(|| {
            install_idea_theme(light_theme());
            viewport_size().set(ViewportSize::new(DESKTOP, 800.0));
            page(variant)
        });
        h.flush();
        let _realized = h.mount(tree);
        h.flush();
        let log = h.take_log().join("\n");
        assert!(!log.contains("header_rule"), "{variant:?}:\n{log}");
    }
}

#[test]
fn a_page_draws_its_header_toolbar_body_and_overlays() {
    let m = mount_at(DESKTOP, || {
        ui! {
            Page(
                header = ui! { PageHeader(title = "Materials".to_string()) },
                toolbar = Some(ui! { Typography(content = "TOOLBAR".to_string()) }),
                body = ui! { Typography(content = "BODY".to_string()) },
            ) {
                Typography(content = "OVERLAY".to_string())
            }
        }
    });
    let log = m.log();
    for part in ["\"Materials\"", "\"TOOLBAR\"", "\"BODY\"", "\"OVERLAY\""] {
        assert!(log.contains(part), "{part}:\n{log}");
    }
}

fn states(phase: ListPhase, is_empty: bool, narrowed: bool) -> Element {
    ui! {
        ListStates(
            phase = phase,
            is_empty = is_empty,
            narrowed = narrowed,
            blank = Blank::new("No materials yet").action(Action::new("Add a material", noop())),
            no_match = "No materials match.".to_string(),
            failed_title = "Couldn't load the materials".to_string(),
            on_retry = Some(noop()),
            rows = || ui! { Typography(content = "ROWS".to_string()) },
        )
    }
}

#[test]
fn a_list_shows_its_rows_or_the_one_state_that_explains_their_absence() {
    let blank = mount_at(PHONE, || states(ListPhase::Ready, true, false)).log();
    assert!(blank.contains("\"No materials yet\"") && blank.contains("\"Add a material\""), "{blank}");

    // The filters removed every record: the line, and no action. The
    // toolbar above is the way back.
    let empty = mount_at(PHONE, || states(ListPhase::Ready, true, true)).log();
    assert!(empty.contains("\"No materials match.\""), "{empty}");
    assert!(!empty.contains("\"Add a material\""), "{empty}");

    let failed = mount_at(PHONE, || states(ListPhase::Failed("You are offline.".into()), true, false)).log();
    for part in ["\"Couldn't load the materials\"", "\"You are offline.\"", "\"Retry\""] {
        assert!(failed.contains(part), "{part}:\n{failed}");
    }

    let rows = mount_at(PHONE, || states(ListPhase::Ready, false, false)).log();
    assert!(rows.contains("\"ROWS\"") && !rows.contains("\"No materials yet\""), "{rows}");

    let loading = mount_at(PHONE, || states(ListPhase::Loading, true, false)).log();
    assert!(!loading.contains("\"ROWS\"") && !loading.contains("\"No materials yet\""), "{loading}");
}

/// #3679: a table's first load can keep its header row and show one
/// spinner under it instead of placeholder rows. Under
/// `ListLoading::Spinner` the rows are built during the load (a table with
/// no data draws its header) and the `loading` slot is not; the default
/// still draws the slot.
#[test]
fn spinner_loading_keeps_the_header_and_skips_the_placeholder() {
    let build = |mode: ListLoading| {
        move || {
            ui! {
                ListStates(
                    phase = ListPhase::Loading,
                    loading_mode = mode,
                    loading = || ui! { Typography(content = "GHOST ROWS".to_string()) },
                    rows = || ui! { Typography(content = "HEADER".to_string()) },
                )
            }
        }
    };
    let spinner = mount_at(DESKTOP, build(ListLoading::Spinner)).log();
    assert!(spinner.contains("\"HEADER\""), "the rows' header shows during the load:\n{spinner}");
    assert!(!spinner.contains("\"GHOST ROWS\""), "no placeholder rows:\n{spinner}");
    let (header, spin) = (spinner.find("\"HEADER\"").unwrap(), spinner.find("activity_indicator"));
    assert!(spin.is_some_and(|at| at > header), "one spinner, under the header:\n{spinner}");

    let placeholder = mount_at(DESKTOP, build(ListLoading::Placeholder)).log();
    assert!(placeholder.contains("\"GHOST ROWS\"") && !placeholder.contains("\"HEADER\""), "{placeholder}");
    assert!(!placeholder.contains("activity_indicator"), "the slot replaces the spinner:\n{placeholder}");
}

/// In the #2785 challenge runs every agent read `ListStates` and then
/// hand-built the states, because the screen's words didn't fit: the
/// retry button always said "Retry", the no-results state took no
/// "Clear search", and the lines were fixed at build time, so they
/// couldn't name the team or quote the search. Each now takes the
/// screen's words, live.
#[test]
fn regression_list_states_take_the_screens_own_live_words() {
    host_mock::pump::install_scheduler();
    let h = Harness::new();
    let cleared = Rc::new(Cell::new(0));
    let clears = cleared.clone();
    let (tree, phase, rows, search, team) = h.world.enter(|| {
        install_idea_theme(light_theme());
        let phase: Signal<ListPhase> = signal(ListPhase::Ready);
        let rows: Signal<Vec<u32>> = signal(Vec::new());
        let search: Signal<String> = signal("zed".to_string());
        let team: Signal<String> = signal("Research".to_string());
        let clear: Rc<dyn Fn()> = Rc::new(move || clears.set(clears.get() + 1));
        let tree = ui! {
            ListStates(
                phase = phase,
                is_empty = runtime_core::rx!(rows.get().is_empty()),
                narrowed = runtime_core::rx!(!search.get().is_empty()),
                blank = Blank::new(runtime_core::rx!(format!("No one in {} yet.", team.get()))),
                no_match = runtime_core::rx!(format!("No members match “{}”.", search.get())),
                no_match_action = Some(Action::new("Clear search", clear).test_id("clear-search")),
                failed_title = runtime_core::rx!(format!("Couldn't load the {} team.", team.get())),
                on_retry = Some(noop()),
                retry_label = "Try again".to_string(),
                rows = || ui! { Typography(content = "ROWS".to_string()) },
            )
        };
        (tree, phase, rows, search, team)
    });
    let _realized = h.mount(tree);
    h.flush();
    let log = h.take_log().join("\n");
    assert!(log.contains("\"No members match “zed”.\""), "{log}");
    assert!(log.contains("\"Clear search\""), "the no-results state carries its action:\n{log}");
    (h.press_handler(0))();
    assert_eq!(cleared.get(), 1, "the action runs the screen's handler");

    // The line follows the search without leaving the state.
    h.world.enter(|| search.set("ze".to_string()));
    h.flush();
    let log = h.take_log().join("\n");
    assert!(log.contains("\"No members match “ze”.\""), "{log}");

    // The blank state names the team, and follows it.
    h.world.enter(|| search.set(String::new()));
    h.flush();
    assert!(h.take_log().join("\n").contains("\"No one in Research yet.\""));
    h.world.enter(|| team.set("Ops".to_string()));
    h.flush();
    assert!(h.take_log().join("\n").contains("\"No one in Ops yet.\""));

    // Failed with no reason: the title alone and the screen's retry words.
    h.world.enter(|| phase.set(ListPhase::Failed(String::new())));
    h.flush();
    let log = h.take_log().join("\n");
    assert!(log.contains("\"Couldn't load the Ops team.\"") && log.contains("\"Try again\""), "{log}");
    assert!(!log.contains("\"Retry\""), "{log}");

    let _ = rows;
}

/// One row changing must not rebuild the list: the rows are built when
/// the list goes from having none to having some, not on each write to
/// what `is_empty` reads.
#[test]
fn a_write_that_leaves_the_state_alone_does_not_rebuild_the_rows() {
    host_mock::pump::install_scheduler();
    let h = Harness::new();
    let built = Rc::new(Cell::new(0));
    let count = built.clone();
    let (tree, rows) = h.world.enter(|| {
        install_idea_theme(light_theme());
        let rows: Signal<Vec<u32>> = signal(vec![1]);
        let tree = ui! {
            ListStates(
                phase = ListPhase::Ready,
                is_empty = runtime_core::rx!(rows.get().is_empty()),
                rows = move || {
                    count.set(count.get() + 1);
                    ui! { Typography(content = "ROWS".to_string()) }
                },
            )
        };
        (tree, rows)
    });
    let _realized = h.mount(tree);
    h.flush();
    assert_eq!(built.get(), 1);
    h.world.enter(|| rows.set(vec![1, 2, 3]));
    h.flush();
    assert_eq!(built.get(), 1, "a longer list is still the rows state");
    h.world.enter(|| rows.set(Vec::new()));
    h.flush();
    let log = h.take_log().join("\n");
    assert!(log.contains("\"Nothing here yet\""), "an emptied list is blank:\n{log}");
}

/// Crossing a split's width restyles its regions and remounts neither,
/// so a half-typed field survives a rotation.
#[test]
fn a_split_view_restyles_across_its_width_and_remounts_nothing() {
    host_mock::pump::install_scheduler();
    let h = Harness::new();
    let tree = h.world.enter(|| {
        install_idea_theme(light_theme());
        viewport_size().set(ViewportSize::new(DESKTOP, 800.0));
        ui! {
            SplitView(mode = SplitMode::Nav, first = ui! { Typography(content = "LIST".to_string()) }, second = ui! { Typography(content = "DESTINATION".to_string()) })
        }
    });
    h.flush();
    let _realized = h.mount(tree);
    h.flush();
    let mounted = h.take_log().join("\n");
    assert!(mounted.contains("\"LIST\"") && mounted.contains("\"DESTINATION\""), "{mounted}");
    h.world.enter(|| viewport_size().set(ViewportSize::new(PHONE, 800.0)));
    h.flush();
    let crossed = h.take_log().join("\n");
    assert!(!crossed.contains("create "), "nothing is remounted:\n{crossed}");
    assert!(crossed.contains("apply_style"), "the regions restyle:\n{crossed}");
}

/// `side_scrolls = false` mounts no scroller for the side region, in
/// every mode; the default mounts one.
#[test]
fn a_side_region_that_does_not_scroll_mounts_no_scroller() {
    for mode in [SplitMode::Nav, SplitMode::Detail, SplitMode::Inspector] {
        for (scrolls, count) in [(true, 1), (false, 0)] {
            let m = mount_at(DESKTOP, || {
                ui! {
                    SplitView(
                        mode = mode,
                        side_scrolls = scrolls,
                        first = ui! { Typography(content = "A".to_string()) },
                        second = ui! { Typography(content = "B".to_string()) },
                    )
                }
            });
            assert_eq!(m.h.scroll_view_count(), count, "{mode:?} side_scrolls = {scrolls}");
        }
    }
}

/// ade #979: one split's pane is 320 for details and 600 for a preview.
/// A new `width` restyles the pane and remounts neither region.
#[test]
fn regression_979_a_new_pane_width_restyles_and_remounts_nothing() {
    host_mock::pump::install_scheduler();
    let h = Harness::new();
    let width: Signal<Option<f32>> = h.world.enter(|| signal(None));
    let tree = h.world.enter(|| {
        install_idea_theme(light_theme());
        viewport_size().set(ViewportSize::new(DESKTOP, 800.0));
        ui! {
            SplitView(
                mode = SplitMode::Inspector,
                width = width,
                first = ui! { Typography(content = "CANVAS".to_string()) },
                second = ui! { Typography(content = "PANE".to_string()) },
            )
        }
    });
    h.flush();
    let _realized = h.mount(tree);
    h.flush();
    let mounted = h.take_log().join("\n");
    assert!(mounted.contains("Px(320.0)"), "the default width:\n{mounted}");
    h.world.enter(|| width.set(Some(600.0)));
    h.flush();
    let widened = h.take_log().join("\n");
    assert!(!widened.contains("create "), "nothing is remounted:\n{widened}");
    assert!(widened.contains("Px(600.0)"), "the pane restyles to the new width:\n{widened}");
}

mod flow {
    use super::*;
    use idea_ui_layout::{ActionBar, Dialog, Flow, FlowStep};

    fn wizard() -> Element {
        ui! {
            Flow(
                header = ui! { PageHeader(title = "New project".to_string()) },
                steps = vec![FlowStep::new("Basics"), FlowStep::new("Shifts").subtitle("When the crews work")],
                current = 1_usize,
                body = ui! { Typography(content = "STEP BODY".to_string()) },
                actions = ui! {
                    ActionBar(
                        primary = Some(Action::new("Create project", noop())),
                        secondary = vec![Action::new("Back", noop())],
                        pinned = true,
                    )
                },
            )
        }
    }

    /// The step, its heading and its actions are the same elements at
    /// every width; only the step list's form differs, by stylesheet.
    #[test]
    fn a_flow_draws_its_step_heading_and_pinned_actions_at_every_width() {
        for width in [PHONE, TABLET, DESKTOP] {
            let log = mount_at(width, wizard).log();
            for part in [
                "\"New project\"",
                "\"Shifts\"",
                "\"When the crews work\"",
                "\"Step 2 of 2\"",
                "\"Step 2 of 2 · Shifts\"",
                "\"STEP BODY\"",
                "\"Create project\"",
                "\"Back\"",
            ] {
                assert!(log.contains(part), "{width}: {part}\n{log}");
            }
        }
    }

    /// Mount verbosely, with each `apply_style` line naming the colour
    /// the node is given.
    fn mount_logged(width: f32, build: impl FnOnce() -> Element) -> (Mounted, String) {
        host_mock::pump::install_scheduler();
        let h = Harness::new();
        h.record_all();
        h.set_style_line(|node, rules| format!("apply_style n{node} color={:?}", rules.color));
        let tree = h.world.enter(|| {
            install_idea_theme(light_theme());
            viewport_size().set(ViewportSize::new(width, 800.0));
            build()
        });
        h.flush();
        let realized = h.mount(tree);
        h.flush();
        let log = h.take_log().join("\n");
        (Mounted { h, _realized: realized }, log)
    }

    /// Each node's parent, from the log's inserts.
    fn parents(log: &str) -> std::collections::HashMap<String, String> {
        let mut up = std::collections::HashMap::new();
        for line in log.lines() {
            let (parent, rest) = if let Some(rest) = line.strip_prefix("insert ") {
                rest.split_once(" <- ").unwrap()
            } else if let Some(rest) = line.strip_prefix("insert_at ") {
                rest.split_once(" <- ").unwrap()
            } else if let Some(rest) = line.strip_prefix("insert_many ") {
                rest.split_once(" <- ").unwrap()
            } else {
                continue;
            };
            for child in rest.trim_matches(|c| c == '[' || c == ']').split(", ") {
                let child = child.split_whitespace().next().unwrap_or_default();
                up.insert(child.to_string(), parent.to_string());
            }
        }
        up
    }

    /// The node a text was created as.
    fn text_node(log: &str, text: &str) -> String {
        log.lines()
            .find(|l| l.starts_with("create ") && l.ends_with(&format!(" text {text:?}")))
            .and_then(|l| l.split_whitespace().nth(1))
            .unwrap_or_else(|| panic!("no text {text:?}:\n{log}"))
            .to_string()
    }

    /// The scroll views above `node`, nearest first.
    fn scrollers_above(log: &str, node: &str) -> Vec<String> {
        let up = parents(log);
        let scrollers: std::collections::HashSet<String> = log
            .lines()
            .filter(|l| l.starts_with("create ") && l.ends_with(" scroll_view"))
            .filter_map(|l| l.split_whitespace().nth(1).map(str::to_string))
            .collect();
        let mut at = node.to_string();
        let mut found = Vec::new();
        while let Some(parent) = up.get(&at) {
            if scrollers.contains(parent) {
                found.push(parent.clone());
            }
            at = parent.clone();
        }
        found
    }

    fn three_steps() -> Vec<FlowStep> {
        vec![
            FlowStep::new("Basics").status(Some("Ramp 4".to_string())),
            FlowStep::new("Shifts"),
            FlowStep::new("Crew").optional(),
        ]
    }

    /// LumiTask #580: from `Md` the step list rode up with the step for
    /// the first stretch of a scroll, then stuck. It was a sticky child of
    /// the step's scroller. It is now a column of its own: the step's
    /// scroller is never above it.
    #[test]
    fn regression_580_the_step_list_is_not_inside_the_steps_scroller() {
        for width in [TABLET, DESKTOP] {
            let (_m, log) = mount_logged(width, wizard);
            let step = scrollers_above(&log, &text_node(&log, "STEP BODY"));
            let list = scrollers_above(&log, &text_node(&log, "Basics"));
            let step_scroller = step.first().expect("the step scrolls");
            assert!(!list.contains(step_scroller), "{width}: the list is inside the step's scroller:\n{log}");
        }
    }

    /// LumiTask #579: a done step's check drew in the text colour on the
    /// text-coloured badge, so the badge was a blank dark circle. The
    /// check is drawn in the badge's foreground, the surface colour.
    #[test]
    fn regression_579_done_check_is_drawn_in_the_badge_foreground() {
        let (m, log) = mount_logged(DESKTOP, wizard);
        let surface = m.h.world.enter(|| idea_ui::tokens().color.surface().resolve().0);
        let checks: Vec<&str> = log.lines().filter(|l| l.starts_with("create_icon_color ")).collect();
        assert!(
            checks.iter().any(|l| l.ends_with(&format!(" {surface}"))),
            "the done check is drawn in {surface}:\n{}",
            checks.join("\n"),
        );
    }

    /// Each row says its state: a done row carries a check and its
    /// answer, the row on show and the rows ahead their numbers, the rows
    /// ahead muted, and an optional step its tag.
    #[test]
    fn each_step_row_draws_its_state() {
        let (_m, log) = mount_logged(DESKTOP, || {
            ui! {
                Flow(
                    header = ui! { PageHeader(title = "New project".to_string()) },
                    steps = three_steps(),
                    current = 1_usize,
                    body = ui! { Typography(content = "STEP BODY".to_string()) },
                    actions = ui! { ActionBar(primary = Some(Action::new("Next", noop())), pinned = true) },
                )
            }
        });
        let color_of = |text: &str| {
            let node = text_node(&log, text);
            log.lines()
                .filter(|l| l.starts_with(&format!("apply_style {node} ")))
                .last()
                .unwrap_or_else(|| panic!("{text} is styled:\n{log}"))
                .to_string()
        };
        // The done row: a check, no number, and its answer.
        assert!(!log.contains("text \"1\""), "a done step draws a check, not its number:\n{log}");
        assert!(log.contains("text \"Ramp 4\""), "a done step shows its answer:\n{log}");
        // The row on show and the row ahead: their numbers.
        assert!(log.contains("text \"2\"") && log.contains("text \"3\""), "{log}");
        // Ahead is muted; behind and on show are not.
        assert!(color_of("Crew").contains("muted"), "the step ahead is muted: {}", color_of("Crew"));
        assert!(!color_of("Basics").contains("muted"), "a done step is not: {}", color_of("Basics"));
        assert!(!color_of("3").is_empty() && color_of("3").contains("muted"), "{}", color_of("3"));
        // The optional step's tag.
        assert!(log.contains("text \"Optional\""), "the optional step is tagged:\n{log}");
        assert_eq!(log.matches("text \"Optional\"").count(), 1, "only the optional step is tagged");
    }

    fn walk_in_dialog(steps: Vec<FlowStep>) -> Element {
        use idea_ui_layout::{DialogFrame, DialogPhone, FlowHost, PhoneActions};
        let open = signal(true);
        let close: Rc<dyn Fn()> = Rc::new(move || open.set(false));
        let body_close = close.clone();
        ui! {
            Dialog(
                open = open,
                frame = DialogFrame::Bare,
                phone = DialogPhone::FullScreen,
                on_close = close.clone(),
                body = move || {
                    let steps = steps.clone();
                    ui! {
                        Flow(
                            host = FlowHost::Dialog { title: "Check in".to_string(), on_close: body_close.clone() },
                            steps = steps,
                            current = 1_usize,
                            body = ui! { Typography(content = "STEP BODY".to_string()) },
                            actions = ui! {
                                ActionBar(
                                    primary = Some(Action::new("Next", noop())),
                                    secondary = vec![Action::new("Back", noop())],
                                    pinned = true,
                                    phone = PhoneActions::Row,
                                )
                            },
                        )
                    }
                },
            )
        }
    }

    /// In a bare dialog a flow draws the dialog's head row, the step line
    /// at every width (a card has no room for the list), the step in one
    /// scroller, which is its own and not the dialog's, and its verbs
    /// outside it.
    #[test]
    fn a_dialog_hosted_flow_draws_the_head_row_the_line_and_one_scroller_at_every_width() {
        for width in [PHONE, TABLET, DESKTOP] {
            let (_m, log) = mount_logged(width, || walk_in_dialog(three_steps()));
            for part in ["\"Check in\"", "\"Step 2 of 3 · Shifts\"", "\"STEP BODY\"", "\"Next\"", "\"Back\""] {
                assert!(log.contains(part), "{width}: {part}\n{log}");
            }
            assert!(!log.contains("text \"Basics\""), "{width}: no step list beside the step:\n{log}");
            assert!(!log.contains("text \"Step 2 of 3\""), "{width}: no count over a heading:\n{log}");
            let above = scrollers_above(&log, &text_node(&log, "STEP BODY"));
            assert_eq!(above.len(), 1, "{width}: the step scrolls once, in the flow's scroller:\n{log}");
            let verbs = scrollers_above(&log, &text_node(&log, "Next"));
            assert!(verbs.is_empty(), "{width}: the verbs never scroll:\n{log}");
            let head = scrollers_above(&log, &text_node(&log, "Check in"));
            assert!(head.is_empty(), "{width}: the head row never scrolls:\n{log}");
        }
    }

    /// A flow with no steps draws no step line: a one-screen receipt or
    /// hold in the same frame as the walk.
    #[test]
    fn a_flow_with_no_steps_draws_no_line() {
        let (_m, log) = mount_logged(PHONE, || walk_in_dialog(Vec::new()));
        assert!(log.contains("\"Check in\"") && log.contains("\"STEP BODY\""), "{log}");
        assert!(!log.contains("Step "), "no step line:\n{log}");
    }

    /// A step with no description draws no text for one.
    #[test]
    fn a_step_without_a_description_draws_no_line_for_it() {
        let log = mount_at(PHONE, || {
            ui! {
                Flow(
                    header = ui! { PageHeader(title = "New project".to_string()) },
                    steps = vec![FlowStep::new("Basics"), FlowStep::new("Shifts")],
                    current = 1_usize,
                    body = ui! { Typography(content = "STEP BODY".to_string()) },
                    actions = ui! { ActionBar(primary = Some(Action::new("Next", noop()))) },
                )
            }
        })
        .log();
        assert!(log.contains("\"STEP BODY\""), "{log}");
        // A reactive text is created empty and filled in; one never filled
        // is a blank line on the screen.
        for line in log.lines().filter(|l| l.ends_with(" text \"\"")) {
            let node = line.split_whitespace().nth(1).unwrap_or_default();
            let filled = log
                .lines()
                .any(|l| l.starts_with(&format!("update_text {node} ")) && !l.ends_with(" \"\""));
            assert!(filled, "{node} stays empty:\n{log}");
        }
    }
}

mod action_bar {
    use super::*;
    use idea_ui_layout::{ActionBar, PhoneActions};

    /// Mount a Back / Skip / Next bar `width` wide, logging each node's
    /// direction and grow.
    fn walk(width: f32, phone: PhoneActions) -> String {
        host_mock::pump::install_scheduler();
        let h = Harness::new();
        h.set_style_line(|node, rules| {
            let grow = rules.flex_grow.as_ref().map(|t| *t.value()).unwrap_or(0.0);
            format!("apply_style n{node} dir={:?} grow={grow}", rules.flex_direction)
        });
        let tree = h.world.enter(|| {
            install_idea_theme(light_theme());
            viewport_size().set(ViewportSize::new(width, 800.0));
            ui! {
                ActionBar(
                    primary = Some(Action::new("Next", noop())),
                    secondary = vec![Action::new("Skip", noop()), Action::new("Back", noop())],
                    phone = phone,
                )
            }
        });
        h.flush();
        let _realized = h.mount(tree);
        h.flush();
        h.take_log().join("\n")
    }

    /// The bar's own line: the last node styled, the row that holds the
    /// verbs' seats.
    fn bar_line(log: &str) -> String {
        log.lines().filter(|l| l.starts_with("apply_style")).last().unwrap_or_default().to_string()
    }

    #[test]
    fn a_phone_stacks_its_verbs_unless_asked_for_a_row() {
        let stacked = walk(PHONE, PhoneActions::Stacked);
        assert!(bar_line(&stacked).contains("dir=Some(Column)"), "stacked:\n{stacked}");
        assert!(!stacked.contains("grow=2"), "a stack shares no width:\n{stacked}");

        let row = walk(PHONE, PhoneActions::Row);
        assert!(bar_line(&row).contains("dir=Some(Row)"), "row:\n{row}");
        // The primary's seat takes two shares, each other verb's one, of
        // the verbs' group, which fills the row.
        assert_eq!(row.matches("grow=2").count(), 1, "{row}");
        assert_eq!(row.matches("grow=1").count(), 3, "two seats and the group:\n{row}");
    }

    /// A pinned bar stays at the screen's foot under the keyboard: it
    /// gives up its height while the keyboard is up and takes it back
    /// when the keyboard goes.
    #[test]
    fn a_pinned_bar_does_not_ride_on_the_keyboard() {
        host_mock::pump::install_scheduler();
        let h = Harness::new();
        h.record_all();
        h.set_style_line(|node, rules| format!("apply_style n{node} max_height={:?}", rules.max_height));
        let tree = h.world.enter(|| {
            install_idea_theme(light_theme());
            viewport_size().set(ViewportSize::new(PHONE, 800.0));
            ui! { ActionBar(primary = Some(Action::new("Next", noop())), pinned = true) }
        });
        h.flush();
        let _realized = h.mount(tree);
        h.flush();
        let resting = h.take_log().join("\n");
        assert!(!resting.contains("max_height=Some"), "no keyboard, full height:\n{resting}");

        let keyboard = |height: f32| {
            runtime_vocabulary::keyboard::push(runtime_shared::KeyboardInset::new(
                height,
                runtime_shared::keyboard::WEB_KEYBOARD_ESTIMATE,
            ));
            h.flush();
            h.take_log().join("\n")
        };
        let up = keyboard(300.0);
        assert!(up.contains("max_height=Some"), "keyboard up, the bar folds away:\n{up}");
        // The bottom inset is padding, which holds a box open against a
        // zero height: the fold must clip a view outside the padded one.
        assert!(resting.contains("apply_safe_area_padding"), "the bar clears the home indicator:\n{resting}");
        let folded = up.lines().find(|l| l.contains("max_height=Some")).and_then(|l| l.split_whitespace().nth(1)).unwrap();
        assert!(
            !resting.contains(&format!("apply_safe_area_padding {folded}")),
            "the folding view is not the one padded by the safe area:\n{resting}",
        );
        let down = keyboard(0.0);
        assert!(down.contains("max_height=None"), "keyboard down, the bar is back:\n{down}");
    }

    /// From `Sm` the verbs take their own width whichever arrangement a
    /// phone was given.
    #[test]
    fn a_wide_bar_is_one_unshared_row_either_way() {
        for phone in [PhoneActions::Stacked, PhoneActions::Row] {
            let log = walk(TABLET, phone);
            assert!(bar_line(&log).contains("dir=Some(Row)"), "{phone:?}:\n{log}");
            assert!(!log.contains("grow=2") && !log.contains("grow=1"), "{phone:?}:\n{log}");
        }
    }
}

mod app_frame {
    use super::*;
    use idea_ui_layout::{AppFrame, FrameSurface, SidebarCollapse, SidebarItem, SidebarState, SidebarToggle};

    /// A frame round one page, its sidebar holding one destination.
    fn framed(surface: FrameSurface, sidebar: SidebarState) -> Element {
        ui! {
            AppFrame(
                sidebar = vec![ui! {
                    SidebarItem(sidebar = sidebar, icon = Some(GLYPH), label = "Projects".to_string(), on_press = noop())
                }],
                state = sidebar,
                surface = surface,
            ) {
                Page(
                    header = ui! {
                        PageHeader(title = "Workers".to_string(), leading = Some(ui! { SidebarToggle(sidebar = sidebar) }))
                    },
                    body = ui! { Typography(content = "BODY".to_string()) },
                )
            }
        }
    }

    /// Build inside the world, where a `SidebarState`'s signals live.
    fn mount_framed(width: f32, surface: FrameSurface, collapse: SidebarCollapse) -> (Mounted, SidebarState) {
        let state = Rc::new(Cell::new(None));
        let out = state.clone();
        let m = mount_at(width, move || {
            let sidebar = SidebarState::new(collapse);
            out.set(Some(sidebar));
            framed(surface, sidebar)
        });
        (m, state.get().expect("built"))
    }

    /// The look is a restyle of one tree: both draw the sidebar once and
    /// the screen once, at every width.
    #[test]
    fn either_surface_draws_the_sidebar_and_the_screen_once() {
        for surface in [FrameSurface::Flat, FrameSurface::Raised] {
            for width in [PHONE, TABLET, DESKTOP] {
                let log = mount_framed(width, surface, SidebarCollapse::Off).0.log();
                for part in ["\"Projects\"", "\"Workers\"", "\"BODY\""] {
                    assert_eq!(log.matches(part).count(), 1, "{surface:?} at {width}: {part}\n{log}");
                }
            }
        }
    }

    /// Switching the look restyles the frame in place: the screen
    /// mounted in it is not rebuilt, so nothing typed in it is lost.
    #[test]
    fn a_live_surface_restyles_the_frame_and_remounts_nothing() {
        host_mock::pump::install_scheduler();
        let h = Harness::new();
        let (tree, surface) = h.world.enter(|| {
            install_idea_theme(light_theme());
            viewport_size().set(ViewportSize::new(DESKTOP, 800.0));
            let surface = signal(FrameSurface::Flat);
            let tree = ui! {
                AppFrame(
                    sidebar = vec![ui! { Typography(content = "DESTINATIONS".to_string()) }],
                    surface = runtime_core::rx!(surface.get()),
                ) {
                    Typography(content = "SCREEN".to_string())
                }
            };
            (tree, surface)
        });
        h.flush();
        let _realized = h.mount(tree);
        h.flush();
        h.take_log();
        h.world.enter(|| surface.set(FrameSurface::Raised));
        h.flush();
        let log = h.take_log().join("\n");
        assert!(!log.contains("create "), "nothing is remounted:\n{log}");
        assert!(log.contains("apply_style"), "the frame restyles:\n{log}");
    }

    /// A sidebar that does not collapse is always there on a desktop,
    /// so its toggle would do nothing and is not drawn.
    #[test]
    fn a_desktop_sidebar_that_does_not_collapse_draws_no_toggle() {
        let pressables = |log: &str| log.lines().filter(|l| l.starts_with("create ") && l.ends_with(" pressable")).count();
        let fixed = pressables(&mount_framed(DESKTOP, FrameSurface::Flat, SidebarCollapse::Off).0.log());
        let collapsing = pressables(&mount_framed(DESKTOP, FrameSurface::Flat, SidebarCollapse::Icons).0.log());
        assert_eq!(collapsing, fixed + 1, "the toggle is the one pressable collapsing adds");
        for width in [PHONE, TABLET] {
            let drawer = pressables(&mount_framed(width, FrameSurface::Flat, SidebarCollapse::Off).0.log());
            assert_eq!(drawer, fixed + 1, "{width}: a drawer always has its ☰");
        }
    }

    /// One press means two things: open the drawer where the sidebar is
    /// one, collapse it where it is pinned.
    #[test]
    fn the_toggle_opens_the_drawer_below_desktop_and_collapses_the_sidebar_on_it() {
        for (width, opens_drawer) in [(PHONE, true), (TABLET, true), (DESKTOP, false)] {
            let (m, sidebar) = mount_framed(width, FrameSurface::Flat, SidebarCollapse::Icons);
            m.h.world.enter(|| sidebar.toggle());
            m.h.flush();
            let (drawer, collapsed) = m.h.world.enter(|| (sidebar.drawer.get(), sidebar.collapsed.get()));
            assert_eq!(drawer, opens_drawer, "{width}");
            assert_eq!(collapsed, !opens_drawer, "{width}");
        }
    }

    /// The desktop control says which of the two a press does; the ☰ is
    /// "Menu". The CrewForge report (11-19): all three answered to "Menu".
    #[test]
    fn the_toggle_is_named_for_what_a_press_does() {
        let (m, sidebar) = mount_framed(DESKTOP, FrameSurface::Flat, SidebarCollapse::Icons);
        assert!(m.h.a11y_by_label("Collapse sidebar").is_some());
        assert!(m.h.a11y_by_label("Expand sidebar").is_none() && m.h.a11y_by_label("Menu").is_none());
        m.h.world.enter(|| sidebar.collapsed.set(true));
        m.h.flush();
        assert!(m.h.a11y_by_label("Expand sidebar").is_some());

        let (phone, _) = mount_framed(PHONE, FrameSurface::Flat, SidebarCollapse::Icons);
        assert!(phone.h.a11y_by_label("Menu").is_some());
        assert!(phone.h.a11y_by_label("Collapse sidebar").is_none());
    }

    /// The icon rail is the same rows, narrowed: collapsing restyles
    /// them and builds nothing, so the glyph cannot move or change size
    /// and the label has something to fade from. The CrewForge report
    /// (11-19): the rail swapped each row for an icon button, so the
    /// label vanished and the glyph jumped on the first frame.
    #[test]
    fn regression_collapsing_to_the_rail_restyles_the_rows_and_builds_nothing() {
        let state = Rc::new(Cell::new(None));
        let out = state.clone();
        let m = mount_at(DESKTOP, move || {
            let sidebar = SidebarState::new(SidebarCollapse::Icons);
            out.set(Some(sidebar));
            ui! { SidebarItem(sidebar = sidebar, icon = Some(GLYPH), label = "Projects".to_string(), on_press = noop()) }
        });
        let sidebar: SidebarState = state.get().expect("built");
        let open = m.log();
        assert!(open.contains("\"Projects\"") && open.contains(" icon"), "open: glyph and label:\n{open}");
        m.h.world.enter(|| sidebar.collapsed.set(true));
        m.h.flush();
        let rail = m.log();
        assert!(m.h.world.enter(|| sidebar.is_rail()));
        assert!(!rail.contains("create "), "nothing is rebuilt for the rail:\n{rail}");
        assert!(rail.contains("apply_style"), "the row is restyled:\n{rail}");
        m.h.world.enter(|| sidebar.collapsed.set(false));
        m.h.flush();
        let back = m.log();
        assert!(!back.contains("create "), "nor on the way back:\n{back}");
    }

    /// The row's tooltip is its label, and only the rail needs it: with
    /// the label on show a hover draws no bubble. Timers are pumped, so a
    /// hover rests past the tooltip's show delay.
    #[test]
    fn a_sidebar_item_says_its_name_on_hover_only_in_the_rail() {
        host_mock::pump::install_scheduler();
        let state = Rc::new(Cell::new(None));
        let out = state.clone();
        let m = mount_at(DESKTOP, move || {
            let sidebar = SidebarState::new(SidebarCollapse::Icons);
            out.set(Some(sidebar));
            ui! { SidebarItem(sidebar = sidebar, icon = Some(GLYPH), label = "Projects".to_string(), on_press = noop()) }
        });
        let sidebar: SidebarState = state.get().expect("built");
        let hover = |entering: bool| {
            let handlers: Vec<_> = m.h.shared.hover_handlers.borrow().iter().map(|(_, h)| h.clone()).collect();
            for handler in handlers {
                handler(entering);
            }
            m.h.flush();
            host_mock::pump::pump_timers();
            m.h.flush();
        };
        m.log();
        hover(true);
        let open = m.log();
        assert_eq!(open.matches("\"Projects\"").count(), 0, "no bubble beside a label that is on show:\n{open}");
        hover(false);
        m.h.world.enter(|| sidebar.collapsed.set(true));
        m.h.flush();
        m.log();
        hover(true);
        let rail = m.log();
        assert_eq!(rail.matches("\"Projects\"").count(), 1, "the rail's row names itself:\n{rail}");
    }

    /// The rail is a desktop form only: below it the sidebar is a
    /// drawer, and an open drawer is the full sidebar with its labels,
    /// whatever `collapsed` was left at.
    #[test]
    fn the_icon_rail_does_not_apply_below_desktop() {
        for width in [PHONE, TABLET] {
            let (m, sidebar) = mount_framed(width, FrameSurface::Flat, SidebarCollapse::Icons);
            m.log();
            m.h.world.enter(|| sidebar.collapsed.set(true));
            m.h.flush();
            assert!(!m.h.world.enter(|| sidebar.is_rail()), "{width}");
            let after = m.log();
            assert!(!after.contains("create "), "{width}: the items are not rebuilt as glyphs:\n{after}");
        }
    }

    /// A counted destination: the number at the open row's end and a
    /// dot on the glyph for the rail, nothing at zero.
    #[test]
    fn a_sidebar_item_shows_its_count_as_a_number_or_a_rail_dot() {
        use idea_ui::tone;
        use idea_ui_layout::SidebarCount;
        let handles = Rc::new(Cell::new(None));
        let out = handles.clone();
        let m = mount_at(DESKTOP, move || {
            let sidebar = SidebarState::new(SidebarCollapse::Icons);
            let open: Signal<i64> = signal(3);
            out.set(Some((sidebar, open)));
            ui! {
                SidebarItem(
                    sidebar = sidebar,
                    icon = Some(GLYPH),
                    label = "Tasks".to_string(),
                    count = Some(SidebarCount::new(open, tone::Danger)),
                    on_press = noop(),
                )
            }
        });
        let (sidebar, open): (SidebarState, Signal<i64>) = handles.get().expect("built");
        let row = m.log();
        assert!(row.contains("\"Tasks\"") && row.contains("\"3\""), "the open row carries the number:\n{row}");

        m.h.world.enter(|| open.set(0));
        m.h.flush();
        m.h.world.enter(|| open.set(12));
        m.h.flush();
        let back = m.log();
        assert!(back.contains("\"12\""), "hidden at zero, back with the next count:\n{back}");

        // The dot is mounted with the number and shown by the rail's
        // restyle: collapsing builds nothing.
        m.h.world.enter(|| sidebar.collapsed.set(true));
        m.h.flush();
        let rail = m.log();
        assert!(!rail.contains("create "), "the rail restyles the count, it does not rebuild it:\n{rail}");
    }

    /// `.variant()` and `.size()` reach the open row's tag (#2981): a
    /// solid small count draws the round caption pill in the tone's
    /// fill, the default the soft body-sized tag.
    #[test]
    fn a_sidebar_count_takes_a_variant_and_a_size() {
        use idea_ui::{tone, variant, TagSize, ToneRef};
        use idea_ui_layout::SidebarCount;
        let mount = |count: SidebarCount| {
            host_mock::pump::install_scheduler();
            let h = Harness::new();
            h.record_all();
            h.set_style_line(|node, rules| {
                format!(
                    "apply_style n{node} min_width={:?} line_height={:?} background={:?}",
                    rules.min_width.as_ref().map(|t| t.resolve()),
                    rules.line_height.as_ref().map(|t| t.resolve()),
                    rules.background.as_ref().map(|c| c.resolve().0)
                )
            });
            let tree = h.world.enter(|| {
                install_idea_theme(light_theme());
                viewport_size().set(ViewportSize::new(DESKTOP, 800.0));
                ui! {
                    SidebarItem(
                        sidebar = SidebarState::new(SidebarCollapse::Icons),
                        icon = Some(GLYPH),
                        label = "Overview".to_string(),
                        count = Some(count),
                        on_press = noop(),
                    )
                }
            });
            h.flush();
            let _realized = h.mount(tree);
            h.flush();
            let fill = h.world.enter(|| {
                idea_theme::extensible::with_idea_theme(|t| ToneRef::from(tone::Info).fill_bg(t)).resolve().0
            });
            (h.take_log().join("\n"), format!("background=Some({fill:?})"))
        };

        // The rail's dot is always in the tone's fill; a solid tag is a
        // second node in it.
        let (small, fill) = mount(SidebarCount::new(2, tone::Info).variant(variant::Solid).size(TagSize::Sm));
        assert!(small.contains("min_width=Some(Px(18.0))"), "the small count is a round pill:\n{small}");
        assert!(small.contains("line_height=Some(16.0)"), "on the caption's 16px line:\n{small}");
        assert!(small.matches(&fill).count() >= 2, "the tag is filled in the tone, as the dot is:\n{small}");

        let (plain, fill) = mount(SidebarCount::new(2, tone::Info));
        assert!(!plain.contains("min_width=Some(Px(18.0))"), "the default is the plain tag:\n{plain}");
        assert!(plain.contains("line_height=Some(18.0)"), "on the tag's 18px line:\n{plain}");
        assert_eq!(plain.matches(&fill).count(), 1, "only the dot takes the fill; the tag is soft:\n{plain}");
    }

    #[test]
    fn a_sidebar_item_closes_the_drawer_and_goes() {
        let went = Rc::new(Cell::new(false));
        let flag = went.clone();
        let state = Rc::new(Cell::new(None));
        let out = state.clone();
        let m = mount_at(PHONE, move || {
            let sidebar = SidebarState::new(SidebarCollapse::Icons);
            sidebar.drawer.set(true);
            out.set(Some(sidebar));
            let go: Rc<dyn Fn()> = Rc::new(move || flag.set(true));
            ui! { SidebarItem(sidebar = sidebar, label = "Projects".to_string(), on_press = go) }
        });
        let sidebar: SidebarState = state.get().expect("built");
        m.h.press_labelled("Projects");
        m.h.flush();
        assert!(went.get());
        assert!(!m.h.world.enter(|| sidebar.drawer.get()));
    }
}

mod header_nav {
    use super::*;
    use idea_ui::Crumb;
    use idea_ui_layout::{HeaderTrail, HeaderWayBack, WayBack};

    fn crumbs() -> Vec<Crumb> {
        vec![Crumb::linked("Projects", noop()), Crumb::linked("North Ramp", noop())]
    }

    fn pushed(form: WayBack, went_back: Rc<Cell<u32>>) -> Element {
        let back: Rc<dyn Fn()> = Rc::new(move || went_back.set(went_back.get() + 1));
        ui! {
            PageHeader(
                title = "Settings".to_string(),
                nav = Some(ui! { HeaderWayBack(crumbs = crumbs(), on_back = Some(back), form = form) }),
            )
        }
    }

    /// The way back on the web and the desktop: every ancestor named
    /// and linked, and no arrow.
    #[test]
    fn a_trail_names_every_ancestor_and_draws_no_back_arrow() {
        let m = mount_at(DESKTOP, || pushed(WayBack::Trail, Rc::default()));
        let log = m.log();
        for part in ["\"Projects\"", "\"North Ramp\"", "\"Settings\""] {
            assert!(log.contains(part), "{part}:\n{log}");
        }
        // The two crumbs are the only pressables: no back arrow, no menus.
        assert_eq!(log.matches(" pressable").count(), 2, "{log}");
    }

    /// The kit's trail folds on a phone: the ancestors are one "…" and
    /// the row is the title's.
    #[test]
    fn a_phone_trail_folds_its_ancestors_into_one_menu() {
        let m = mount_at(PHONE, || pushed(WayBack::Trail, Rc::default()));
        let closed = m.log();
        assert!(closed.contains("\"Settings\""), "{closed}");
        assert!(!closed.contains("\"Projects\"") && !closed.contains("\"North Ramp\""), "{closed}");
        (m.h.press_handler(0))();
        m.h.flush();
        let open = m.log();
        assert!(open.contains("\"Projects\"") && open.contains("\"North Ramp\""), "{open}");
    }

    /// Folding is the trail's default, not the header's rule: an app
    /// that wants every crumb on a phone turns it off.
    #[test]
    fn a_trail_told_not_to_fold_draws_every_ancestor_on_a_phone() {
        let log = mount_at(PHONE, || ui! { HeaderTrail(crumbs = crumbs(), fold_on_phone = false) }).log();
        assert!(log.contains("\"Projects\"") && log.contains("\"North Ramp\""), "{log}");
    }

    /// The way back on iOS and Android: an arrow that pops, and no
    /// trail taking the title's room.
    #[test]
    fn the_arrow_form_draws_the_arrow_and_no_trail() {
        let went_back = Rc::new(Cell::new(0));
        let count = went_back.clone();
        let m = mount_at(PHONE, move || pushed(WayBack::Arrow, count));
        let log = m.log();
        assert!(log.contains("\"Settings\""), "{log}");
        assert!(!log.contains("\"Projects\""), "{log}");
        (m.h.press_handler(0))();
        m.h.flush();
        assert_eq!(went_back.get(), 1);
    }

    /// The host mock is no phone OS, so `Auto` is the trail.
    #[test]
    fn auto_follows_the_platform() {
        let log = mount_at(DESKTOP, || pushed(WayBack::Auto, Rc::default())).log();
        assert!(log.contains("\"Projects\""), "{log}");
    }

    /// The header is slots: what stands in `nav` and in the title's
    /// seat is whatever the app passes.
    #[test]
    fn the_nav_and_title_slots_take_any_element() {
        let log = mount_at(PHONE, || {
            ui! {
                PageHeader(
                    title = "IGNORED".to_string(),
                    nav = Some(ui! { Typography(content = "OWN NAV".to_string()) }),
                    title_content = Some(ui! { Typography(content = "OWN TITLE".to_string()) }),
                )
            }
        })
        .log();
        assert!(log.contains("\"OWN NAV\"") && log.contains("\"OWN TITLE\""), "{log}");
        assert!(!log.contains("\"IGNORED\""), "the slot replaces the title's text:\n{log}");
    }
}

mod toolbar {
    use super::*;
    use idea_ui::Tab;
    use idea_ui_layout::{Toolbar, ToolbarButton, ToolbarSearch, ToolbarTabs};

    #[test]
    fn a_toolbar_draws_its_start_end_and_below_slots() {
        let log = mount_at(DESKTOP, || {
            ui! {
                Toolbar(
                    start = Some(ui! { Typography(content = "START".to_string()) }),
                    end = Some(ui! { Typography(content = "END".to_string()) }),
                    below = Some(ui! { Typography(content = "BELOW".to_string()) }),
                )
            }
        })
        .log();
        for part in ["\"START\"", "\"END\"", "\"BELOW\""] {
            assert!(log.contains(part), "{part}:\n{log}");
        }
    }

    fn filter(count: usize) -> Element {
        ui! { ToolbarButton(label = "Filter".to_string(), icon = Some(GLYPH), count = count) }
    }

    /// A toolbar control collapses to its glyph on a phone; it never
    /// takes a shorter label.
    #[test]
    fn a_toolbar_button_is_labelled_when_wide_and_a_glyph_on_a_phone() {
        let wide = mount_at(DESKTOP, || filter(0)).log();
        assert!(wide.contains("\"Filter\""), "{wide}");
        let counted = mount_at(TABLET, || filter(2)).log();
        assert!(counted.contains("\"Filter · 2\""), "{counted}");
        let phone = mount_at(PHONE, || filter(2)).log();
        assert!(!phone.contains("Filter"), "{phone}");
        assert!(phone.contains(" icon"), "{phone}");
    }

    #[test]
    fn a_toolbar_button_with_no_glyph_keeps_its_label_on_a_phone() {
        let log = mount_at(PHONE, || ui! { ToolbarButton(label = "Columns".to_string()) }).log();
        assert!(log.contains("\"Columns\""), "{log}");
    }

    #[test]
    fn inline_search_is_the_field_and_the_glyph_opens_one() {
        let inline = mount_at(PHONE, || ui! { ToolbarSearch(inline = true) }).log();
        assert!(inline.contains("text_input"), "{inline}");

        let m = mount_at(PHONE, || ui! { ToolbarSearch() });
        let closed = m.log();
        assert!(!closed.contains("text_input"), "{closed}");
        (m.h.press_handler(0))();
        m.h.flush();
        let open = m.log();
        assert!(open.contains("text_input"), "{open}");
        // Under the glyph, not in a sheet: a sheet's scrim would cover the
        // list the search narrows. A sheet is a `Modal`, which keeps
        // itself clear of the keyboard.
        assert!(!open.contains("mark_keyboard_avoiding"), "a phone's search stays under its glyph:\n{open}");
    }

    /// Regression (LumiTask #290): the opened search sat in a popover
    /// panel. The surface had its padding, border and fill stripped, but
    /// kept its corner radius, shadow and 180px width floor, so a squarer
    /// shadowed box stuck out round the pill-shaped field. Now the field's
    /// own box (its adorned shell) is the only one with a shadow, and
    /// nothing round it keeps the popover's width floor. Holds at a desktop width and on a phone,
    /// where the search stays under its glyph.
    #[test]
    fn regression_the_opened_search_draws_one_box_the_field() {
        for width in [DESKTOP, PHONE] {
            host_mock::pump::install_scheduler();
            let h = Harness::new();
            h.set_style_line(|node, rules| {
                let radius = rules.border_top_left_radius.is_some();
                let floor = rules.min_width.is_some();
                format!("style n{node} shadow={} radius={radius} floor={floor}", rules.shadow.is_some())
            });
            let tree = h.world.enter(|| {
                install_idea_theme(light_theme());
                viewport_size().set(ViewportSize::new(width, 800.0));
                ui! { ToolbarSearch() }
            });
            h.flush();
            let _realized = h.mount(tree);
            h.flush();
            h.take_log();
            (h.press_handler(0))();
            h.flush();
            let log = h.take_log().join("\n");
            let input = log
                .lines()
                .find(|l| l.starts_with("create n") && l.contains("text_input"))
                .and_then(|l| l.strip_prefix("create n")?.split_whitespace().next())
                .unwrap_or_else(|| panic!("the field opened at {width}:\n{log}"))
                .to_string();
            let shadowed: Vec<&str> = log.lines().filter(|l| l.contains("shadow=true")).collect();
            assert!(!shadowed.is_empty(), "the field is lifted at {width}:\n{log}");
            // The field's box is its adorned shell: one node casts the
            // shadow, and it is not the flat input inside it.
            assert_eq!(shadowed.len(), 1, "one box at {width}:\n{log}");
            assert!(!shadowed[0].starts_with(&format!("style n{input} ")), "the inner input is flat at {width}:\n{log}");
            // Nothing round the field keeps the popover's width floor.
            for line in log.lines().filter(|l| l.contains("floor=true")) {
                assert!(line.starts_with(&format!("style n{input} ")), "a panel's width floor at {width}: {line}\n{log}");
            }
        }
    }

    /// Ctrl-F (⌘F on a Mac) opens the glyph's field and takes the key
    /// from the browser's find; an app holding `open` works it too; a
    /// search told to leave the chord alone does.
    #[test]
    fn the_find_chord_and_an_outside_signal_open_the_search() {
        use runtime_core::{AppKeyEvent, KeyOutcome};
        use runtime_shared::key_input::deliver;
        let find = |ctrl: bool, meta: bool| {
            let mut down = AppKeyEvent::down("f", "KeyF");
            (down.ctrl, down.meta) = (ctrl, meta);
            let outcome = deliver(&down);
            let mut up = down.clone();
            up.phase = runtime_core::KeyPhase::Up;
            deliver(&up);
            outcome
        };

        let handle = Rc::new(Cell::new(None));
        let out = handle.clone();
        let m = mount_at(DESKTOP, move || {
            let open = signal(false);
            out.set(Some(open));
            ui! { ToolbarSearch(open = Some(open)) }
        });
        let open: Signal<bool> = handle.get().expect("built");
        assert!(!m.log().contains("text_input"));
        assert_eq!(find(false, false), KeyOutcome::Default, "a bare f is typing");
        assert_eq!(find(true, false), KeyOutcome::PreventDefault, "the browser's find does not open");
        m.h.flush();
        assert!(m.h.world.enter(|| open.get()));
        assert!(m.log().contains("text_input"), "Ctrl-F opened the field");

        m.h.world.enter(|| open.set(false));
        m.h.flush();
        m.log();
        assert_eq!(find(false, true), KeyOutcome::PreventDefault, "⌘F is the same chord");
        m.h.flush();
        assert!(m.log().contains("text_input"));

        m.h.world.enter(|| open.set(false));
        m.h.flush();
        m.log();
        m.h.world.enter(|| open.set(true));
        m.h.flush();
        assert!(m.log().contains("text_input"), "the app's own signal opens it");
        drop(m);

        let quiet = mount_at(DESKTOP, || ui! { ToolbarSearch(find_shortcut = false) });
        quiet.log();
        assert_eq!(find(true, false), KeyOutcome::Default, "left to the browser");
        quiet.h.flush();
        assert!(!quiet.log().contains("text_input"));
    }

    /// Ctrl-F goes to a search that already holds a term to replace it:
    /// the term is selected, whether the field is inline, closed under its
    /// glyph, or already open. Opening it by the glyph leaves the term be.
    #[test]
    fn the_find_chord_selects_the_term_already_there() {
        let find = || {
            let mut down = runtime_core::AppKeyEvent::down("f", "KeyF");
            down.ctrl = true;
            runtime_shared::key_input::deliver(&down);
            let mut up = down.clone();
            up.phase = runtime_core::KeyPhase::Up;
            runtime_shared::key_input::deliver(&up);
        };
        // The calls the field's handle took, in order.
        let calls = || -> Vec<&'static str> {
            host_mock::take_handle_log()
                .iter()
                .filter_map(|l| ["select_all", "focus"].into_iter().find(|call| l.starts_with(&format!("{call} "))))
                .collect()
        };

        let inline = mount_at(DESKTOP, || ui! { ToolbarSearch(value = signal("ramp".to_string()), inline = true) });
        calls();
        find();
        inline.h.flush();
        assert_eq!(calls(), ["focus", "select_all"]);
        drop(inline);

        let handle = Rc::new(Cell::new(None));
        let out = handle.clone();
        let m = mount_at(DESKTOP, move || {
            let open = signal(false);
            out.set(Some(open));
            ui! { ToolbarSearch(value = signal("ramp".to_string()), open = Some(open)) }
        });
        let open: Signal<bool> = handle.get().expect("built");
        calls();
        find();
        m.h.flush();
        assert_eq!(calls(), ["focus"], "nothing to select until focus lands");
        (m.h.text_input_focus_handler(0))(true);
        assert_eq!(calls(), ["select_all"]);
        (m.h.text_input_focus_handler(0))(true);
        assert!(calls().is_empty(), "focus coming back on its own keeps the caret");

        find();
        m.h.flush();
        assert_eq!(calls(), ["focus", "select_all"], "the open field");

        m.h.world.enter(|| open.set(false));
        m.h.flush();
        m.h.world.enter(|| open.set(true));
        m.h.flush();
        calls();
        (m.h.text_input_focus_handler(1))(true);
        assert!(calls().is_empty(), "opened without the chord");

        // By the chord, closed before focus landed, then by the glyph.
        let close = || {
            m.h.world.enter(|| open.set(false));
            m.h.flush();
        };
        close();
        find();
        m.h.flush();
        close();
        m.h.world.enter(|| open.set(true));
        m.h.flush();
        calls();
        (m.h.text_input_focus_handler(3))(true);
        assert!(calls().is_empty(), "the chord's opening is over");
    }

    /// A compact control is its glyph at every width, the count a number
    /// on its corner and nothing at zero.
    #[test]
    fn a_compact_toolbar_button_is_a_glyph_with_its_count_at_every_width() {
        for width in [PHONE, DESKTOP] {
            let handle = Rc::new(Cell::new(None));
            let out = handle.clone();
            let m = mount_at(width, move || {
                let on: Signal<usize> = signal(0);
                out.set(Some(on));
                ui! { ToolbarButton(label = "Filter".to_string(), icon = Some(GLYPH), count = on, compact = true) }
            });
            let on: Signal<usize> = handle.get().expect("built");
            let none = m.log();
            assert!(!none.contains("\"Filter") && none.contains(" icon"), "{width}: a glyph, no label:\n{none}");
            assert!(!none.contains("\"0\""), "{width}: nothing at zero:\n{none}");
            m.h.world.enter(|| on.set(3));
            m.h.flush();
            let three = m.log();
            assert!(three.contains("\"3\""), "{width}: the count is a number:\n{three}");
        }
    }

    #[test]
    fn search_writes_the_screens_term_and_reports_the_edit() {
        host_mock::pump::install_scheduler();
        let h = Harness::new();
        let seen = Rc::new(Cell::new(0));
        let count = seen.clone();
        let (tree, value) = h.world.enter(|| {
            install_idea_theme(light_theme());
            let value = signal(String::new());
            let after: Rc<dyn Fn(String)> = Rc::new(move |_| count.set(count.get() + 1));
            (ui! { ToolbarSearch(value = value, inline = true, on_change = Some(after)) }, value)
        });
        let _realized = h.mount(tree);
        h.flush();
        (h.text_input_change(0))("ramp".to_string());
        h.flush();
        assert_eq!(h.world.enter(|| value.get()), "ramp");
        assert_eq!(seen.get(), 1);
    }

    #[test]
    fn toolbar_tabs_draw_every_tab_and_report_a_pick() {
        let picked = Rc::new(Cell::new(false));
        let flag = picked.clone();
        let m = mount_at(DESKTOP, move || {
            let tabs = signal(vec![Tab::new("work", "Work"), Tab::new("crew", "Crew"), Tab::new("log", "Log")]);
            let on_change: Rc<dyn Fn(String)> = Rc::new(move |id| flag.set(id == "crew"));
            ui! { ToolbarTabs(tabs = tabs, active = "work".to_string(), on_change = on_change) }
        });
        let log = m.log();
        for part in ["\"Work\"", "\"Crew\"", "\"Log\""] {
            assert!(log.contains(part), "{part}:\n{log}");
        }
        m.h.press_labelled("Crew");
        m.h.flush();
        assert!(picked.get());
    }

    /// REGRESSION: the pill row's clip was a fixed 28 px line (and 2 px
    /// of slack), not tied to the pills, so an app whose controls are
    /// taller (CrewForge's 34 px pills) got every pill's bottom cut off
    /// and could not restyle the private sheet. The line is the tallest
    /// pill's measured height.
    #[test]
    fn regression_taller_pills_are_clipped_at_a_fixed_line() {
        use std::cell::RefCell;
        use std::collections::HashMap;

        use runtime_core::{Length, ViewportRect};

        const PILL_H: f32 = 34.0;
        host_mock::pump::install_scheduler();
        let h = Harness::new();
        // Every node's last applied pixel height.
        let heights: Rc<RefCell<HashMap<host_mock::Node, f32>>> = Rc::new(RefCell::new(HashMap::new()));
        {
            let heights = heights.clone();
            h.set_style_line(move |node, rules| {
                if let Some(Length::Px(px)) = rules.height.as_ref().map(|t| *t.value()) {
                    heights.borrow_mut().insert(node, px);
                }
                format!("apply_style n{node}")
            });
        }
        let tree = h.world.enter(|| {
            install_idea_theme(light_theme());
            viewport_size().set(ViewportSize::new(DESKTOP, 800.0));
            let tabs = signal(vec![Tab::new("work", "Work"), Tab::new("crew", "Crew")]);
            let on_change: Rc<dyn Fn(String)> = Rc::new(|_| {});
            ui! { ToolbarTabs(tabs = tabs, active = "work".to_string(), on_change = on_change) }
        });
        h.flush();
        let _realized = h.mount(tree);
        h.flush();
        let clipped = |at: f32| heights.borrow().values().any(|px| (*px - at).abs() < 0.01);
        assert!(clipped(30.0), "the unmeasured line is idea-ui's pill: {:?}", heights.borrow());
        // Lay every node out as a pill would be: 34 tall, with room for
        // all of them.
        let nodes: Vec<host_mock::Node> = h.shared.kinds.borrow().keys().copied().collect();
        for n in nodes {
            h.place(n, ViewportRect { x: 0.0, y: 0.0, width: 200.0, height: PILL_H });
        }
        host_mock::pump::pump_frames();
        h.flush();
        host_mock::pump::pump_timers();
        h.flush();
        assert!(clipped(PILL_H + 2.0), "the line follows the pills: {:?}", heights.borrow());
    }
}

mod sheet_rows {
    use super::*;
    use idea_ui_layout::SheetPickRow;

    /// One of a set: the chosen row carries the check, the others keep
    /// its slot empty, and a press reports the pick.
    #[test]
    fn a_pick_row_marks_the_one_chosen_and_reports_a_press() {
        let picked = Rc::new(Cell::new(false));
        let flag = picked.clone();
        let handle = Rc::new(Cell::new(None));
        let out = handle.clone();
        let m = mount_at(PHONE, move || {
            let dark = signal(false);
            out.set(Some(dark));
            let pick: Rc<dyn Fn()> = Rc::new(move || flag.set(true));
            ui! { SheetPickRow(label = "Dark".to_string(), selected = dark, on_press = pick) }
        });
        let dark: Signal<bool> = handle.get().expect("built");
        let unpicked = m.log();
        assert!(unpicked.contains("\"Dark\""), "{unpicked}");
        assert!(!unpicked.contains(" icon"), "no check until it is the one chosen:\n{unpicked}");
        m.h.world.enter(|| dark.set(true));
        m.h.flush();
        let chosen = m.log();
        assert!(chosen.contains(" icon"), "the check:\n{chosen}");
        (m.h.press_handler(0))();
        assert!(picked.get());
    }
}

mod blocks {
    use super::*;
    use idea_ui_layout::{LabelValue, Section, SplitMode, SplitView};

    /// A hint is a `?` beside the title and an action stands in the
    /// heading; a blank hint draws nothing.
    #[test]
    fn a_section_heading_carries_its_hint_and_its_action() {
        let plain = mount_at(DESKTOP, || ui! { Section(title = "Rotations".to_string(), hint = Some("  ".to_string())) }).log();
        assert!(plain.contains("\"Rotations\"") && !plain.contains(" icon"), "{plain}");
        let full = mount_at(DESKTOP, || {
            ui! {
                Section(
                    title = "Rotations".to_string(),
                    hint = Some("A rotation repeats until its end date.".to_string()),
                    action = Some(ui! { Typography(content = "ADD".to_string()) }),
                ) {
                    Typography(content = "BODY".to_string())
                }
            }
        })
        .log();
        for part in ["\"Rotations\"", " icon", "\"ADD\"", "\"BODY\""] {
            assert_eq!(full.matches(part).count(), 1, "{part}:\n{full}");
        }
    }

    #[test]
    fn a_label_value_carries_its_hint() {
        let plain = mount_at(DESKTOP, || ui! { LabelValue(label = "Waste".to_string(), value = Some("5%".to_string())) }).log();
        assert!(!plain.contains(" icon"), "{plain}");
        let hinted = mount_at(DESKTOP, || {
            ui! { LabelValue(label = "Waste".to_string(), value = Some("5%".to_string()), hint = Some("Added before pricing.".to_string())) }
        })
        .log();
        assert!(hinted.contains("\"Waste\"") && hinted.contains("\"5%\"") && hinted.contains(" icon"), "{hinted}");
    }

    /// The card form is a restyle of the same pane: both regions mount
    /// once at every width.
    #[test]
    fn a_carded_inspector_mounts_both_regions_once() {
        for width in [PHONE, TABLET, DESKTOP] {
            let log = mount_at(width, || {
                ui! {
                    SplitView(
                        mode = SplitMode::Inspector,
                        card = true,
                        first = ui! { Typography(content = "CANVAS".to_string()) },
                        second = ui! { Typography(content = "PANE".to_string()) },
                    )
                }
            })
            .log();
            for part in ["\"CANVAS\"", "\"PANE\""] {
                assert_eq!(log.matches(part).count(), 1, "{width}: {part}\n{log}");
            }
        }
    }
}

/// Mount an Inspector split at `width` with its regions' style lines
/// recorded: which node collapses to nothing (a hidden region) and
/// which takes the dock's capped height. Returns the `open` signal,
/// starting at `open`.
fn inspector_at(width: f32, phone: InspectorPhone, open: bool) -> (Mounted, Signal<bool>) {
    host_mock::pump::install_scheduler();
    let h = Harness::new();
    h.set_style_line(|node, rules| format!("apply_style n{node} max_height={:?} opacity={:?}", rules.max_height, rules.opacity));
    let (tree, open) = h.world.enter(|| {
        install_idea_theme(light_theme());
        viewport_size().set(ViewportSize::new(width, 800.0));
        let open = signal(open);
        let tree = ui! {
            SplitView(
                mode = SplitMode::Inspector,
                phone = phone,
                first = ui! { Typography(content = "CANVAS".to_string()) },
                second = ui! { Typography(content = "PANE".to_string()) },
                open = open,
                on_close = Some(noop()),
            )
        };
        (tree, open)
    });
    h.flush();
    let realized = h.mount(tree);
    h.flush();
    (Mounted { h, _realized: realized }, open)
}

/// The nodes a style line made invisible: a hidden region, or the ✕ row
/// of a pane that is not in front.
fn collapsed(log: &str) -> Vec<String> {
    log.lines()
        .filter(|l| l.starts_with("apply_style") && l.contains("opacity=Some(Literal(0.0))"))
        .filter_map(|l| l.split_whitespace().nth(1).map(str::to_string))
        .collect()
}

const DOCK_CAP: &str = "max_height=Some(Literal(Percent(45.0)))";

/// CrewForge #441: a live document is the page OR its fields on a phone.
/// Under `InspectorPhone::Swap` the canvas shows while closed and the
/// pane, with its ✕, while open: the hidden region flips from the pane
/// to the canvas and back, and neither remounts.
#[test]
fn a_swapping_inspector_trades_the_canvas_for_the_pane_on_a_phone() {
    let (m, open) = inspector_at(PHONE, InspectorPhone::Swap, false);
    let h = &m.h;
    let closed = h.take_log().join("\n");
    assert!(!closed.contains(DOCK_CAP), "no dock under a swap:\n{closed}");
    assert_eq!(closed.matches("\"CANVAS\"").count(), 1, "{closed}");
    assert_eq!(closed.matches("\"PANE\"").count(), 1, "{closed}");
    let hidden_closed = collapsed(&closed);
    // The pane and its ✕ row are both collapsed; the canvas is not.
    assert_eq!(hidden_closed.len(), 2, "{closed}");

    h.world.enter(|| open.set(true));
    h.flush();
    let opened = h.take_log().join("\n");
    assert!(!opened.contains("\"CANVAS\"") && !opened.contains("\"PANE\""), "a restyle, not a remount:\n{opened}");
    let hidden_open = collapsed(&opened);
    // Only the canvas collapses now: the pane and its ✕ are in front.
    assert_eq!(hidden_open.len(), 1, "{opened}");
    assert!(!hidden_closed.contains(&hidden_open[0]), "the canvas, not the pane, is hidden:\n{opened}");

    h.world.enter(|| open.set(false));
    h.flush();
    let back = h.take_log().join("\n");
    assert_eq!(collapsed(&back).len(), 2, "closing hides the pane and its ✕ again:\n{back}");
}

/// Without `phone`, an Inspector still docks its pane under the canvas
/// on a phone, capped, whatever `open` says.
#[test]
fn an_inspector_docks_on_a_phone_by_default() {
    let (m, open) = inspector_at(PHONE, InspectorPhone::default(), false);
    let h = &m.h;
    let closed = h.take_log().join("\n");
    assert!(closed.contains(DOCK_CAP), "{closed}");
    // Only the ✕ row collapses: both regions are on show.
    assert_eq!(collapsed(&closed).len(), 1, "{closed}");
    h.world.enter(|| open.set(true));
    h.flush();
    let opened = h.take_log().join("\n");
    let hidden = collapsed(&closed);
    assert!(collapsed(&opened).iter().all(|n| hidden.contains(n)), "open hides nothing in a dock:\n{opened}");
}

/// The swap is the phone's alone: from `Sm` a swapping Inspector is the
/// same tablet overlay and wide pane as a docking one.
#[test]
fn a_swapping_inspector_is_unchanged_from_a_tablet_up() {
    for width in [TABLET, DESKTOP] {
        let swap = inspector_at(width, InspectorPhone::Swap, true).0.log();
        let dock = inspector_at(width, InspectorPhone::Dock, true).0.log();
        assert_eq!(swap, dock, "{width}");
    }
}

/// Records each `(x, y)` a scroller reports.
fn scroll_log() -> (Rc<std::cell::RefCell<Vec<(f32, f32)>>>, Rc<dyn Fn(f32, f32)>) {
    let seen = Rc::new(std::cell::RefCell::new(Vec::new()));
    let push = seen.clone();
    (seen, Rc::new(move |x, y| push.borrow_mut().push((x, y))))
}

/// CrewForge: a list that reorders by drag in a `PinnedPane` could not
/// reach the pane's scroller, so a drag could neither scroll it near an
/// edge nor tell its drag context it scrolled; and the page's scroller,
/// which moves the pane until it pins, reported to no one. Both
/// scrollers are now in reach: the page's and the pane's `on_scroll`
/// each hear their own scroller, and the pane's handle moves the pane's.
#[test]
fn a_pinned_pane_and_its_page_hand_out_their_scrollers() {
    let (page_seen, on_page) = scroll_log();
    let (pane_seen, on_pane) = scroll_log();
    let pane: Ref<ScrollViewHandle> = Ref::new();
    let frame = Cell::new(None);
    let m = mount_at(DESKTOP, || {
        let made = PageFrame::new();
        frame.set(Some(made));
        let frame = made;
        ui! {
            Page(
                header = ui! { PageHeader(title = "Bid".to_string()) },
                frame = Some(frame),
                on_scroll = Some(on_page.clone()),
                body = ui! {
                    PinnedPane(frame = frame, scroller = Some(pane), on_scroll = Some(on_pane.clone())) {
                        Typography(content = "SCOPES".to_string())
                    }
                },
            )
        }
    });
    assert_eq!(m.h.scroll_view_count(), 2, "the page's scroller and the pane's");
    // Created outside in: the page's first.
    (m.h.scroll_handler(0).expect("the page's on_scroll reaches its scroller"))(0.0, 120.0);
    (m.h.scroll_handler(1).expect("the pane's on_scroll reaches its scroller"))(0.0, 40.0);
    assert_eq!(*page_seen.borrow(), [(0.0, 120.0)]);
    assert_eq!(*pane_seen.borrow(), [(0.0, 40.0)]);

    host_mock::take_handle_log();
    pane.with(|h| h.scroll_to(0.0, 64.0)).expect("the pane's handle is bound");
    frame.get().expect("built").scroll_to(30.0);
    let moved = host_mock::take_handle_log();
    let node = |line: &str| line.rsplit(' ').next().map(str::to_string);
    assert!(moved.len() == 2 && moved[0].starts_with("scroll_to 0 64 "), "{moved:?}");
    assert_ne!(node(&moved[0]), node(&moved[1]), "the pane's handle moves the pane, not the page: {moved:?}");
}

/// No `on_scroll`, no handler: a pane's scroller without one stays
/// silent rather than carrying a no-op. A Content page's own scroller
/// always listens: its header rule follows the offset.
#[test]
fn a_pane_without_on_scroll_installs_no_handler() {
    let m = mount_at(DESKTOP, || {
        let frame = PageFrame::new();
        ui! {
            Page(
                header = ui! { PageHeader(title = "Bid".to_string()) },
                frame = Some(frame),
                body = ui! { PinnedPane(frame = frame) { Typography(content = "SCOPES".to_string()) } },
            )
        }
    });
    assert_eq!(m.h.scroll_view_count(), 2);
    assert!(m.h.scroll_handler(0).is_some(), "the page's scroller drives its header rule");
    assert!(m.h.scroll_handler(1).is_none());
}

/// The same reach for a split's self-scrolling region, in every mode:
/// Nav's list, Detail's panel, Inspector's pane.
#[test]
fn a_split_view_hands_out_its_side_scroller() {
    for mode in [SplitMode::Nav, SplitMode::Detail, SplitMode::Inspector] {
        let (seen, on_scroll) = scroll_log();
        let side: Ref<ScrollViewHandle> = Ref::new();
        let m = mount_at(DESKTOP, || {
            ui! {
                SplitView(
                    mode = mode,
                    first = ui! { Typography(content = "FIRST".to_string()) },
                    second = ui! { Typography(content = "SECOND".to_string()) },
                    open = true,
                    scroller = Some(side),
                    on_scroll = Some(on_scroll.clone()),
                )
            }
        });
        assert_eq!(m.h.scroll_view_count(), 1, "{mode:?}");
        (m.h.scroll_handler(0).expect("on_scroll reaches the side scroller"))(0.0, 30.0);
        assert_eq!(*seen.borrow(), [(0.0, 30.0)], "{mode:?}");
        host_mock::take_handle_log();
        side.with(|h| h.scroll_to(0.0, 10.0)).expect("the side handle is bound");
        assert_eq!(host_mock::take_handle_log().len(), 1, "{mode:?}");
    }
}

/// CrewForge: `Action::tone`, the documented way to mark a destructive
/// verb, never reached an action menu's rows: both forms passed only the
/// label, icon, handler and test id on. A toned entry now draws its label
/// in the tone's ink in the anchored menu and in the phone's sheet.
#[test]
fn an_action_menu_entry_draws_in_its_tone_at_either_form() {
    for width in [PHONE, DESKTOP] {
        host_mock::pump::install_scheduler();
        let h = Harness::new();
        let inked = Rc::new(Cell::new(0));
        let seen = inked.clone();
        h.set_style_line(move |node, rules| {
            let name = rules.color.as_ref().and_then(|c| c.name().map(str::to_string));
            if name.as_deref() == Some("intent-danger-fg") {
                seen.set(seen.get() + 1);
            }
            format!("apply_style n{node}")
        });
        let tree = h.world.enter(|| {
            install_idea_theme(light_theme());
            viewport_size().set(ViewportSize::new(width, 800.0));
            let actions = vec![Action::new("Rename", noop()), Action::new("Delete", noop()).tone(idea_ui::tone::Danger)];
            ui! { ActionMenu(actions = actions) }
        });
        h.flush();
        let _realized = h.mount(tree);
        h.flush();
        (h.press_handler(0))();
        h.flush();
        assert!(inked.get() > 0, "{width}: the toned entry's label takes the danger ink");
    }
}


/// #2979: a resizable split's rule is a handle. A drag sets the side
/// region's width live (here a pane on the right, so moving left widens
/// it), held so the other region keeps `keep_other`, and reports once when
/// it ends; a double press resets; a focused handle steps with the arrow
/// keys and jumps with Home. Below the beside width the keys do nothing.
#[test]
fn a_resizable_split_drags_resets_and_steps_its_side_width() {
    use idea_ui_layout::{SplitResize, SPLIT_RESIZE_KEEP_OTHER, SPLIT_RESIZE_MIN, SPLIT_RESIZE_STEP};
    use runtime_core::{AppKeyEvent, TouchPhase, TouchPoint};
    use std::cell::RefCell;

    host_mock::pump::install_scheduler();
    let h = Harness::new();
    let ended: Rc<RefCell<Vec<f32>>> = Rc::default();
    let mut width = None;
    let tree = h.world.enter(|| {
        install_idea_theme(light_theme());
        viewport_size().set(ViewportSize::new(DESKTOP, 800.0));
        let w = signal(320.0_f32);
        width = Some(w);
        let sink = ended.clone();
        let resize = SplitResize::new(w).on_end(move |w| sink.borrow_mut().push(w));
        ui! {
            SplitView(
                mode = SplitMode::Detail,
                first = ui! { Typography(content = "RECORD".to_string()) },
                second = ui! { Typography(content = "PANEL".to_string()) },
                resize = Some(resize),
            )
        }
    });
    let width = width.expect("built");
    h.flush();
    let _realized = h.mount(tree);
    h.flush();
    // The split lays out at the window's width.
    host_mock::fire_layouts(DESKTOP, 800.0);
    h.flush();
    let read = || h.world.enter(|| width.peek());

    let grip = {
        let handlers = h.shared.touch_handlers.borrow();
        assert_eq!(handlers.len(), 1, "the handle's strip is the one touch target");
        handlers[0].0
    };
    let at = |x: f32| TouchPoint::new(x, 10.0);
    h.touch(grip, TouchPhase::Began, at(1000.0), 0);
    h.touch(grip, TouchPhase::Moved, at(900.0), 10);
    assert_eq!(read(), 420.0, "moving left widens the pane on the right");
    assert!(ended.borrow().is_empty(), "nothing reported mid-drag");
    h.touch(grip, TouchPhase::Moved, at(-400.0), 20);
    assert_eq!(read(), DESKTOP - SPLIT_RESIZE_KEEP_OTHER, "the record keeps its room");
    h.touch(grip, TouchPhase::Ended, at(-400.0), 30);
    assert_eq!(*ended.borrow(), vec![DESKTOP - SPLIT_RESIZE_KEEP_OTHER], "reported once, at the end");

    // A double press puts the starting width back.
    h.touch(grip, TouchPhase::Began, at(0.0), 1_000);
    h.touch(grip, TouchPhase::Ended, at(0.0), 1_050);
    h.touch(grip, TouchPhase::Began, at(0.0), 1_200);
    h.touch(grip, TouchPhase::Ended, at(0.0), 1_250);
    assert_eq!(read(), 320.0);
    assert_eq!(ended.borrow().last(), Some(&320.0));

    // Focused (Tab), the arrows step and Home goes to the narrowest.
    let handle = *h.shared.parent.borrow().get(&grip).expect("the strip is in the handle");
    assert!(h.kind_of(handle).is_some_and(|k| k.starts_with("pressable")), "the handle is a Tab stop");
    let focus = h
        .shared
        .focus_within_handlers
        .borrow()
        .iter()
        .find(|(n, _)| *n == handle)
        .map(|(_, f)| f.clone())
        .expect("the handle hears its focus");
    focus(true);
    h.flush();
    let key = |k: &str| {
        h.world.enter(|| runtime_shared::key_input::deliver(&AppKeyEvent::down(k, k)));
        h.flush();
    };
    key("ArrowLeft");
    assert_eq!(read(), 320.0 + SPLIT_RESIZE_STEP, "the handle moves left: the pane widens");
    key("Home");
    assert_eq!(read(), SPLIT_RESIZE_MIN);
    assert_eq!(ended.borrow().last(), Some(&SPLIT_RESIZE_MIN), "each step is reported");

    // On a phone the panel stacks: no handle, and the keys do nothing.
    h.world.enter(|| viewport_size().set(ViewportSize::new(PHONE, 800.0)));
    h.flush();
    key("ArrowLeft");
    assert_eq!(read(), SPLIT_RESIZE_MIN);
}
