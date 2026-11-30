//! A `Menu` told `sheet_on_phone = true` opens its rows in a bottom sheet
//! below `Sm`, and beside its trigger from `Sm` up; one not told keeps the
//! anchored panel at every width. A `SubMenu`
//! in a menu's sheet opens its entries in a second sheet over it; a menu
//! row is floored at the phone tap target whatever surface holds it.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use idea_theme::theme::{install_idea_theme, light_theme};
use idea_ui::touch::MIN_TOUCH_TARGET_PX;
use idea_ui::{Button, Menu, MenuEntry, MenuItem, SubMenu};
use runtime_core::{IntoElement,
    signal, ui, viewport_size, AnchorTarget, Element, Length, PressableHandle, Ref, Signal, StyleRules, Tokenized,
    ViewportSize,
};

type Realized = runtime_scene::Realized<host_mock::Node>;

const PHONE: f32 = 390.0;
const DESKTOP: f32 = 1440.0;

fn boot(width: f32, build: impl FnOnce() -> Element) -> (host_mock::Harness, Realized) {
    // A sheet's slide out is a timed hold; the pumped scheduler runs it.
    host_mock::pump::install_scheduler();
    let h = host_mock::Harness::new();
    let tree = h.world.enter(|| {
        install_idea_theme(light_theme());
        viewport_size().set(ViewportSize::new(width, 800.0));
        build()
    });
    let r = h.mount(tree);
    h.flush();
    (h, r)
}

/// What a menu's handlers did, for the assertions.
#[derive(Clone, Default)]
struct Picks {
    renames: Rc<Cell<u32>>,
    archives: Rc<Cell<u32>>,
    flags: Rc<Cell<u32>>,
}

/// An "Actions" button opening a menu: a row, a `SubMenu` with one plain
/// and one checkable entry, and the given header and footer. The row and
/// the plain entry close the menu, as a host's handlers do.
fn menu(width: f32, sheet_on_phone: bool, slots: bool) -> (host_mock::Harness, Realized, Picks, Signal<bool>) {
    let picks = Picks::default();
    let out = RefCell::new(None);
    let p = picks.clone();
    let (h, r) = boot(width, || {
        let open = signal(false);
        *out.borrow_mut() = Some(open);
        let trigger: Ref<PressableHandle> = Ref::new();
        let close: Rc<dyn Fn()> = Rc::new(move || open.set(false));
        let rename: Rc<dyn Fn()> = {
            let (n, close) = (p.renames.clone(), close.clone());
            Rc::new(move || {
                n.set(n.get() + 1);
                close();
            })
        };
        let archive: Rc<dyn Fn()> = {
            let (n, close) = (p.archives.clone(), close.clone());
            Rc::new(move || {
                n.set(n.get() + 1);
                close();
            })
        };
        let flag: Rc<dyn Fn()> = {
            let n = p.flags.clone();
            Rc::new(move || n.set(n.get() + 1))
        };
        let on_open: Rc<dyn Fn()> = Rc::new(move || open.set(true));
        ui! {
            view {
                Button(label = "Actions", on_click = on_open.clone(), bind_to = Some(trigger))
                if open.get() {
                    Menu(
                        target = Some(AnchorTarget::from(trigger)),
                        on_dismiss = Some(close.clone()),
                        sheet_on_phone = sheet_on_phone,
                        header = slots.then(|| runtime_core::text("SEARCH".to_string()).into_element()),
                        footer = slots.then(|| runtime_core::text("CLEAR".to_string()).into_element()),
                    ) {
                        MenuItem(label = "Rename", on_select = rename.clone())
                        SubMenu(
                            label = "Move to",
                            items = vec![
                                MenuEntry::new("Archive", archive.clone()),
                                MenuEntry::checkable("Flagged", false, flag.clone()),
                            ],
                        )
                    }
                }
            }
        }
    });
    let open = out.borrow_mut().take().expect("built");
    (h, r, picks, open)
}

/// Press the trigger and return what opening the menu logged.
fn open_menu(h: &host_mock::Harness) -> String {
    h.take_log();
    h.press_labelled("Actions");
    h.flush();
    h.take_log().join("\n")
}

/// Press what the screen shows as `label`; return what that logged.
fn press(h: &host_mock::Harness, label: &str) -> String {
    h.take_log();
    h.press_labelled(label);
    h.flush();
    h.take_log().join("\n")
}

/// The sheet is a `Modal`, which keeps itself clear of the keyboard; the
/// anchored menu is a pair of bare portals.
fn sheets_in(log: &str) -> usize {
    log.matches("mark_keyboard_avoiding").count()
}

/// Every live root's tree, joined: each sheet's portal is a root of its own.
fn screen(h: &host_mock::Harness) -> String {
    h.live_roots().into_iter().map(|r| h.live_tree(r)).collect::<Vec<_>>().join("\n")
}

/// Run the timers out, including ones a timer queues: a hover-out grace
/// that closes a sheet queues that sheet's slide-out hold.
fn settle(h: &host_mock::Harness) {
    for _ in 0..4 {
        host_mock::pump::pump_timers();
        h.flush();
    }
}

#[test]
fn a_phone_menu_opens_its_rows_in_a_sheet_and_a_row_picks() {
    let (h, _r, picks, _) = menu(PHONE, true, false);
    let log = open_menu(&h);
    assert_eq!(sheets_in(&log), 1, "a sheet on a phone:\n{log}");
    assert!(log.contains("text \"Rename\"") && log.contains("text \"Move to\""), "{log}");
    press(&h, "Rename");
    assert_eq!(picks.renames.get(), 1);
    settle(&h);
    assert!(!screen(&h).contains("\"Rename\""), "the sheet leaves with the menu:\n{}", screen(&h));
}

/// A menu has press-drag and hover flyouts of its own, so the sheet is
/// opt-in: a `Menu` that does not ask for it stays anchored on a phone.
#[test]
fn regression_a_menu_stays_anchored_on_a_phone_unless_it_asks_for_the_sheet() {
    let (h, _r) = boot(PHONE, || {
        let open = signal(false);
        let trigger: Ref<PressableHandle> = Ref::new();
        let on_open: Rc<dyn Fn()> = Rc::new(move || open.set(true));
        let rename: Rc<dyn Fn()> = Rc::new(|| {});
        ui! {
            view {
                Button(label = "Actions", on_click = on_open.clone(), bind_to = Some(trigger))
                if open.get() {
                    Menu(target = Some(AnchorTarget::from(trigger))) {
                        MenuItem(label = "Rename", on_select = rename.clone())
                    }
                }
            }
        }
    });
    let log = open_menu(&h);
    assert_eq!(sheets_in(&log), 0, "no sheet unless asked:\n{log}");
    assert!(log.contains("portal") && log.contains("text \"Rename\""), "{log}");
}

#[test]
fn a_wide_menu_and_one_told_not_to_open_beside_the_trigger() {
    for (width, sheet_on_phone) in [(DESKTOP, true), (PHONE, false)] {
        let (h, _r, _, _) = menu(width, sheet_on_phone, false);
        let log = open_menu(&h);
        assert_eq!(sheets_in(&log), 0, "anchored at {width}, sheet_on_phone = {sheet_on_phone}:\n{log}");
        assert!(log.contains("portal") && log.contains("text \"Rename\""), "{log}");
    }
}

/// A menu sheet closes on its scrim even when the host gave it no
/// `on_dismiss`: a sheet covers the screen, and one that cannot close
/// would trap it.
#[test]
fn a_phone_menu_sheet_without_on_dismiss_closes_on_its_scrim() {
    let (h, _r) = boot(PHONE, || {
        let trigger: Ref<PressableHandle> = Ref::new();
        ui! {
            Menu(target = Some(AnchorTarget::from(trigger)), sheet_on_phone = true) {
                MenuItem(label = "Rename", on_select = Rc::new(|| {}) as Rc<dyn Fn()>)
            }
        }
    });
    assert!(screen(&h).contains("\"Rename\""));
    let dismissals: Vec<_> = h.shared.portal_dismissals.borrow().iter().flatten().cloned().collect();
    assert!(!dismissals.is_empty(), "the sheet listens for its scrim");
    h.world.enter(|| dismissals.iter().for_each(|d| d()));
    h.flush();
    settle(&h);
    assert!(!screen(&h).contains("\"Rename\""), "{}", screen(&h));
}

/// The node in `h`'s live tree that shows `text`, and its ancestors.
fn ancestors_of_text(h: &host_mock::Harness, text: &str) -> Vec<String> {
    let quoted = format!("text {text:?}");
    let node = h
        .shared
        .kinds
        .borrow()
        .iter()
        .find(|(n, k)| **k == quoted && !h.shared.released.borrow().contains(n))
        .map(|(n, _)| *n)
        .unwrap_or_else(|| panic!("{text:?} is not mounted:\n{}", screen(h)));
    let mut out = Vec::new();
    let mut at = node;
    while let Some(parent) = h.shared.parent.borrow().get(&at).copied() {
        out.push(h.kind_of(parent).unwrap_or_default());
        at = parent;
    }
    out
}

/// The header and footer stay put while the rows scroll: in the sheet,
/// as in the anchored panel, they sit outside the scroller the rows are in.
#[test]
fn a_phone_menu_sheet_pins_its_header_and_footer_around_the_scrolling_rows() {
    let (h, _r, _, _) = menu(PHONE, true, true);
    let log = open_menu(&h);
    assert_eq!(sheets_in(&log), 1, "{log}");
    let scrolls = |kinds: &[String]| kinds.iter().any(|k| k.starts_with("scroll"));
    assert!(scrolls(&ancestors_of_text(&h, "Rename")), "the rows scroll:\n{}", screen(&h));
    assert!(!scrolls(&ancestors_of_text(&h, "SEARCH")), "the header is pinned:\n{}", screen(&h));
    assert!(!scrolls(&ancestors_of_text(&h, "CLEAR")), "the footer is pinned:\n{}", screen(&h));
}

#[test]
fn a_submenu_in_a_phone_menu_sheet_opens_its_entries_in_a_second_sheet() {
    let (h, _r, picks, _) = menu(PHONE, true, false);
    open_menu(&h);
    let log = press(&h, "Move to");
    assert_eq!(sheets_in(&log), 1, "a second sheet over the menu's:\n{log}");
    assert!(log.contains("text \"Archive\"") && log.contains("text \"\u{2039}\""), "entries under a back row:\n{log}");
    press(&h, "Archive");
    assert_eq!(picks.archives.get(), 1);
    settle(&h);
    let after = screen(&h);
    assert!(!after.contains("\"Archive\"") && !after.contains("\"Rename\""), "both sheets leave:\n{after}");
}

#[test]
fn the_back_row_of_a_submenu_sheet_returns_to_the_menu() {
    let (h, _r, picks, open) = menu(PHONE, true, false);
    open_menu(&h);
    press(&h, "Move to");
    press(&h, "\u{2039}");
    settle(&h);
    let after = screen(&h);
    assert!(!after.contains("\"Archive\""), "the entries' sheet left:\n{after}");
    assert!(after.contains("\"Rename\""), "the menu's sheet stays:\n{after}");
    assert!(h.world.enter(|| open.get()), "the menu is still open");
    assert_eq!(picks.archives.get(), 0, "going back picks nothing");
    // And the row opens it again.
    let again = press(&h, "Move to");
    assert_eq!(sheets_in(&again), 1, "{again}");
}

#[test]
fn a_checkable_entry_keeps_the_submenu_sheet_up() {
    let (h, _r, picks, _) = menu(PHONE, true, false);
    open_menu(&h);
    press(&h, "Move to");
    press(&h, "Flagged");
    settle(&h);
    assert_eq!(picks.flags.get(), 1);
    assert!(screen(&h).contains("\"Flagged\""), "a toggle stays for the next one:\n{}", screen(&h));
}

/// A pointer over a phone-width window passing across a submenu row must
/// not open the anchored flyout on top of the menu's sheet: hover opens
/// nothing there, and only a press opens the entries' sheet.
#[test]
fn regression_hover_opens_no_flyout_over_a_menu_sheet() {
    let (h, _r, _, _) = menu(PHONE, true, false);
    open_menu(&h);
    let hovers: Vec<_> = h.shared.hover_handlers.borrow().iter().map(|(_, f)| f.clone()).collect();
    assert!(!hovers.is_empty(), "the submenu row tracks hover");
    h.take_log();
    h.world.enter(|| hovers.iter().for_each(|f| f(true)));
    h.flush();
    let log = h.take_log().join("\n");
    assert!(!log.contains("\"Archive\""), "hover opened the flyout:\n{log}");
}

/// The entries' sheet ignores the pointer leaving the submenu row under it:
/// that is not leaving the sheet, and the hover-out grace would otherwise
/// close the sheet a moment after it opened.
#[test]
fn regression_hover_out_of_the_row_leaves_the_submenu_sheet_open() {
    let (h, _r, _, _) = menu(PHONE, true, false);
    open_menu(&h);
    press(&h, "Move to");
    let hovers: Vec<_> = h.shared.hover_handlers.borrow().iter().map(|(_, f)| f.clone()).collect();
    h.world.enter(|| hovers.iter().for_each(|f| {
        f(true);
        f(false);
    }));
    h.flush();
    settle(&h);
    assert!(screen(&h).contains("\"Archive\""), "the entries' sheet closed on hover-out:\n{}", screen(&h));
}

/// The sheet-open record dies with the menu: once a phone menu's sheet has
/// gone, a submenu in an anchored menu opened next opens its flyout, not a
/// sheet with nothing under it.
#[test]
fn regression_a_closed_menu_sheet_leaves_the_next_submenu_a_flyout() {
    let (h, _r, _, open) = menu(PHONE, true, false);
    open_menu(&h);
    h.world.enter(|| open.set(false));
    h.flush();
    settle(&h);
    assert!(!screen(&h).contains("\"Rename\""));

    let (h2, _r2, _, _) = menu(PHONE, false, false);
    open_menu(&h2);
    let log = press(&h2, "Move to");
    assert_eq!(sheets_in(&log), 0, "a flyout, not a sheet:\n{log}");
    assert!(log.contains("text \"Archive\""), "{log}");
}

/// The (min_width, min_height) of the last applied style that sets a
/// `min_height`: a menu row is the only node here that does.
fn row_minimums(applied: &RefCell<Vec<StyleRules>>) -> (Option<Length>, Option<Length>) {
    let lit = |v: &Option<Tokenized<Length>>| match v {
        Some(Tokenized::Literal(l)) => Some(*l),
        _ => None,
    };
    let applied = applied.borrow();
    let rules = applied.iter().rev().find(|r| r.min_height.is_some()).expect("a menu row applies a min_height");
    (lit(&rules.min_width), lit(&rules.min_height))
}

/// A menu row on a phone is a 44 pt tap target, in the sheet and in an
/// anchored panel kept on a phone; from `Md` up it is its natural height.
/// Its own 160 px `min_width` holds at every width: the floor is on the
/// height alone, so its release does not reset the width to `auto`.
#[test]
fn regression_menu_rows_meet_the_phone_tap_target() {
    for (width, sheet_on_phone, floored) in [(PHONE, true, true), (PHONE, false, true), (DESKTOP, true, false)] {
        let (h, _r, _, _) = menu(width, sheet_on_phone, false);
        h.shared.handles_states_natively.set(false);
        let applied = Rc::new(RefCell::new(Vec::<StyleRules>::new()));
        let a = applied.clone();
        h.set_style_line(move |n, r| {
            if r.min_width == Some(Tokenized::Literal(Length::Px(160.0))) {
                a.borrow_mut().push(r.clone());
            }
            format!("apply_style n{n}")
        });
        open_menu(&h);
        let (min_width, min_height) = row_minimums(&applied);
        assert_eq!(min_width, Some(Length::Px(160.0)), "at {width}");
        let want = if floored { Length::Px(MIN_TOUCH_TARGET_PX) } else { Length::Auto };
        assert_eq!(min_height, Some(want), "at {width}, sheet_on_phone = {sheet_on_phone}");
    }
}
