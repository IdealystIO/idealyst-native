//! A menu driven from the keyboard (#3184): ArrowDown and ArrowUp move a
//! highlight over the open menu's rows, wrapping, Home and End jump to the
//! ends, and Enter or Space picks the highlighted row. Before `menu_keys` a
//! menu opened from the keyboard (a table cell's pick editor, opened by
//! Enter) took no focus and handled no key, so only a pointer could pick.
//!
//! Driven through the app-level key listeners the backend's key source
//! feeds (`key_input::deliver`), with rows and panel placed on screen by
//! `Harness::place`, as `menu_press_drag.rs` does.

use std::cell::RefCell;
use std::rc::Rc;

use host_mock::{Harness, Node};
use idea_ui::{install_idea_theme, light_theme, Menu, MenuItem};
use runtime_core::{ui, AnchorTarget, AppKeyEvent, Element, KeyPhase, PressableHandle, Ref, ViewportRect};

const ROW_H: f32 = 30.0;
const PANEL: ViewportRect = ViewportRect { x: 100.0, y: 100.0, width: 200.0, height: 300.0 };

fn mount(build: impl FnOnce() -> Element) -> (Harness, runtime_scene::Realized<Node>) {
    runtime_shared::pointer_input::reset_for_tests();
    runtime_shared::held_press::reset_for_tests();
    let h = Harness::new();
    runtime_vocabulary::backend::install_env_services(&h.backend);
    let tree = h.world.enter(|| {
        install_idea_theme(light_theme());
        build()
    });
    let realized = h.mount(tree);
    h.flush();
    (h, realized)
}

/// The pressable whose subtree shows `label`.
fn row(h: &Harness, label: &str) -> Node {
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
    loop {
        if h.kind_of(node).is_some_and(|k| k.starts_with("pressable")) {
            return node;
        }
        node = *h.shared.parent.borrow().get(&node).unwrap_or_else(|| panic!("{label:?} is not in a pressable"));
    }
}

/// Lay the rows out top to bottom inside [`PANEL`] (in the order given,
/// which need not be mount order), and every plain view on the panel.
fn place_rows(h: &Harness, labels: &[&str]) {
    let views: Vec<Node> =
        h.shared.kinds.borrow().iter().filter(|(_, k)| *k == "view").map(|(n, _)| *n).collect();
    for v in views {
        h.place(v, PANEL);
    }
    for (i, label) in labels.iter().enumerate() {
        h.place(
            row(h, label),
            ViewportRect { x: PANEL.x, y: PANEL.y + i as f32 * ROW_H, width: PANEL.width, height: ROW_H },
        );
    }
}

fn key(h: &Harness, key: &str) {
    let code = if key == " " { "Space".to_string() } else { key.to_string() };
    let down = AppKeyEvent::down(key, code.as_str());
    let up = AppKeyEvent { phase: KeyPhase::Up, ..down.clone() };
    h.world.enter(|| {
        runtime_shared::key_input::deliver(&down);
        runtime_shared::key_input::deliver(&up);
    });
    h.flush();
}

fn recorder() -> (Rc<RefCell<Vec<&'static str>>>, impl Fn(&'static str) -> Rc<dyn Fn()>) {
    let log = Rc::new(RefCell::new(Vec::new()));
    let l = log.clone();
    (log, move |name| {
        let l = l.clone();
        Rc::new(move || l.borrow_mut().push(name)) as Rc<dyn Fn()>
    })
}

fn menu(pick: &impl Fn(&'static str) -> Rc<dyn Fn()>, archive_disabled: bool) -> Element {
    let trigger: Ref<PressableHandle> = Ref::new();
    let (rename, archive, delete) = (pick("Rename"), pick("Archive"), pick("Delete"));
    ui! {
        Menu(target = Some(AnchorTarget::from(trigger))) {
            MenuItem(label = "Rename", on_select = rename)
            MenuItem(label = "Archive", on_select = archive, disabled = archive_disabled)
            MenuItem(label = "Delete", on_select = delete)
        }
    }
}

#[test]
fn regression_arrows_and_enter_pick_a_menu_row() {
    let (log, pick) = recorder();
    let (h, realized) = mount(|| menu(&pick, false));
    place_rows(&h, &["Rename", "Archive", "Delete"]);

    key(&h, "ArrowDown");
    key(&h, "ArrowDown");
    assert!(log.borrow().is_empty(), "moving picks nothing");
    key(&h, "Enter");
    assert_eq!(*log.borrow(), ["Archive"]);
    drop(realized);
}

#[test]
fn the_arrows_wrap_and_home_end_and_space_work() {
    let (log, pick) = recorder();
    let (h, realized) = mount(|| menu(&pick, false));
    place_rows(&h, &["Rename", "Archive", "Delete"]);

    key(&h, "ArrowUp"); // from nothing: the last row
    key(&h, "ArrowDown"); // wraps to the first
    key(&h, " ");
    key(&h, "End");
    key(&h, "Enter");
    key(&h, "Home");
    key(&h, "Enter");
    assert_eq!(*log.borrow(), ["Rename", "Delete", "Rename"]);
    drop(realized);
}

#[test]
fn rows_go_in_on_screen_order_and_a_disabled_row_is_passed_over() {
    let (log, pick) = recorder();
    let (h, realized) = mount(|| menu(&pick, true));
    // Laid out in another order than mounted.
    place_rows(&h, &["Delete", "Archive", "Rename"]);

    key(&h, "ArrowDown");
    key(&h, "Enter");
    key(&h, "ArrowDown");
    key(&h, "ArrowDown");
    key(&h, "Enter");
    assert_eq!(*log.borrow(), ["Delete", "Rename"]);
    drop(realized);
}

#[test]
fn enter_with_nothing_highlighted_picks_nothing() {
    let (log, pick) = recorder();
    let (h, realized) = mount(|| menu(&pick, false));
    place_rows(&h, &["Rename", "Archive", "Delete"]);
    key(&h, "Enter");
    assert!(log.borrow().is_empty());
    drop(realized);
}

#[test]
fn a_closed_menu_hears_no_keys() {
    let (log, pick) = recorder();
    let (h, realized) = mount(|| menu(&pick, false));
    place_rows(&h, &["Rename", "Archive", "Delete"]);
    drop(realized);
    h.flush();
    key(&h, "ArrowDown");
    key(&h, "Enter");
    assert!(log.borrow().is_empty());
}

#[test]
fn regression_a_select_menu_is_picked_from_the_keyboard() {
    use idea_ui::{Select, SelectOption};
    let picked: Rc<RefCell<Vec<String>>> = Rc::default();
    let sink = picked.clone();
    let (h, realized) = mount(move || {
        let value = runtime_core::signal(String::new());
        let on_change: Rc<dyn Fn(String)> = Rc::new(move |id| sink.borrow_mut().push(id));
        let options =
            vec![SelectOption::new("meters", "Meters"), SelectOption::new("holes", "Holes"), SelectOption::new("hours", "Hours")];
        ui! { Select(value = value, options = options, on_change = on_change, sheet_on_phone = false) }
    });
    h.press_handler(0)();
    h.flush();
    place_rows(&h, &["Meters", "Holes", "Hours"]);
    key(&h, "ArrowDown");
    key(&h, "ArrowDown");
    key(&h, "Enter");
    assert_eq!(*picked.borrow(), ["holes"]);
    drop(realized);
}

// ---- A SubMenu's own row (#3266) --------------------------------------------

const FLYOUT: ViewportRect = ViewportRect { x: PANEL.x + PANEL.width, y: PANEL.y, width: 200.0, height: 300.0 };

/// Place a mounted flyout beside the menu: every view from its rows up to
/// where its tree meets the menu's goes to [`FLYOUT`], and its rows top to
/// bottom inside it.
fn place_flyout(h: &Harness, menu_row: &str, labels: &[&str]) {
    let parent = |n: Node| h.shared.parent.borrow().get(&n).copied();
    let mut menus = std::collections::HashSet::new();
    let mut n = Some(row(h, menu_row));
    while let Some(node) = n {
        menus.insert(node);
        n = parent(node);
    }
    for (i, label) in labels.iter().enumerate() {
        let r = row(h, label);
        h.place(r, ViewportRect { x: FLYOUT.x, y: FLYOUT.y + i as f32 * ROW_H, width: FLYOUT.width, height: ROW_H });
        let mut n = parent(r);
        while let Some(node) = n.filter(|n| !menus.contains(n)) {
            if h.kind_of(node).is_some_and(|k| k == "view") {
                h.place(node, FLYOUT);
            }
            n = parent(node);
        }
    }
}

fn menu_with_submenu(pick: &impl Fn(&'static str) -> Rc<dyn Fn()>) -> Element {
    use idea_ui::{MenuEntry, SubMenu};
    let trigger: Ref<PressableHandle> = Ref::new();
    let (rename, delete) = (pick("Rename"), pick("Delete"));
    let entries = vec![MenuEntry::new("Inbox", pick("Inbox")), MenuEntry::new("Archive", pick("Archive"))];
    ui! {
        Menu(target = Some(AnchorTarget::from(trigger))) {
            MenuItem(label = "Rename", on_select = rename)
            SubMenu(label = "Move to", items = entries)
            MenuItem(label = "Delete", on_select = delete)
        }
    }
}

/// Before #3266 the arrows passed over a SubMenu's row (it registered no key
/// row), so a keyboard user could never open the submenu: ArrowDown twice
/// lit "Delete", and ArrowRight did nothing.
#[test]
fn regression_arrow_right_opens_a_submenu_row_into_its_first_entry() {
    let (log, pick) = recorder();
    let (h, realized) = mount(|| menu_with_submenu(&pick));
    place_rows(&h, &["Rename", "Move to", "Delete"]);

    key(&h, "ArrowDown");
    key(&h, "ArrowDown"); // the SubMenu row
    key(&h, "ArrowRight");
    place_flyout(&h, "Rename", &["Inbox", "Archive"]);
    key(&h, "ArrowDown"); // the first entry was lit by the open: on to the second
    key(&h, "Enter");
    assert_eq!(*log.borrow(), ["Archive"]);
    drop(realized);
}

#[test]
fn enter_and_space_open_a_submenu_row_too() {
    for open in ["Enter", " "] {
        let (log, pick) = recorder();
        let (h, realized) = mount(|| menu_with_submenu(&pick));
        place_rows(&h, &["Rename", "Move to", "Delete"]);
        key(&h, "ArrowDown");
        key(&h, "ArrowDown");
        key(&h, open);
        assert!(log.borrow().is_empty(), "{open:?} on a SubMenu row opens it, it picks nothing");
        place_flyout(&h, "Rename", &["Inbox", "Archive"]);
        key(&h, "Enter");
        assert_eq!(*log.borrow(), ["Inbox"], "{open:?} opened the flyout with its first entry lit");
        drop(realized);
    }
}

/// ArrowLeft closes the flyout and the highlight is back on the SubMenu
/// row: the next ArrowDown goes on from there, to "Delete".
#[test]
fn arrow_left_closes_the_flyout_and_returns_to_its_row() {
    let (log, pick) = recorder();
    let (h, realized) = mount(|| menu_with_submenu(&pick));
    place_rows(&h, &["Rename", "Move to", "Delete"]);
    key(&h, "ArrowDown");
    key(&h, "ArrowDown");
    key(&h, "ArrowRight");
    place_flyout(&h, "Rename", &["Inbox", "Archive"]);
    key(&h, "ArrowDown");
    key(&h, "ArrowLeft");
    key(&h, "ArrowDown");
    key(&h, "Enter");
    assert_eq!(*log.borrow(), ["Delete"]);
    drop(realized);
}

/// In the menu itself ArrowLeft is not a key the menu takes, and ArrowRight
/// on a plain row does nothing.
#[test]
fn the_side_arrows_do_nothing_on_a_plain_menu_row() {
    let (log, pick) = recorder();
    let (h, realized) = mount(|| menu(&pick, false));
    place_rows(&h, &["Rename", "Archive", "Delete"]);
    key(&h, "ArrowDown");
    key(&h, "ArrowRight");
    key(&h, "ArrowLeft");
    key(&h, "Enter");
    assert_eq!(*log.borrow(), ["Rename"]);
    drop(realized);
}

/// Escape closes the topmost overlay on every backend (the flyout's
/// `on_dismiss`, the last one host-mock recorded), and the highlight lands
/// on the SubMenu row even when the pointer opened the flyout.
#[test]
fn escape_closes_a_pointer_opened_flyout_and_returns_to_its_row() {
    let (log, pick) = recorder();
    let (h, realized) = mount(|| menu_with_submenu(&pick));
    place_rows(&h, &["Rename", "Move to", "Delete"]);
    h.press_labelled("Move to");
    h.flush();
    let escape = h.shared.portal_dismissals.borrow().iter().rev().find_map(|d| d.clone()).expect("the flyout is dismissable");
    escape();
    h.flush();
    key(&h, "ArrowDown");
    key(&h, "Enter");
    assert_eq!(*log.borrow(), ["Delete"], "the highlight was on the SubMenu row");
    drop(realized);
}
