//! A `Tooltip` or `HoverCard` trigger inside a view that taps through
//! `on_touch` (#683). The trigger's long-press must leave a short press to
//! the row, and a held press must open the bubble or card without tapping
//! the row. Dispatched through host-mock's responder chain
//! (`Harness::touch`), which walks it as every backend does.
//!
//! Timers run through host-mock's pumped scheduler: a pump is "the hold
//! lasted long enough".

use std::cell::Cell;
use std::rc::Rc;

use idea_ui::{install_idea_theme, light_theme, HoverCard, Tooltip};
use runtime_core::{ui, Element, IntoElement};
use runtime_shared::{tap, TapRecognizer};
use runtime_shared::{TouchPhase, TouchPoint};
use runtime_vocabulary::robot::{Query, Robot};

const CARD: &str = "row-card";

struct Mounted {
    h: host_mock::Harness,
    taps: Rc<Cell<u32>>,
    _realized: runtime_scene::Realized<u32>,
}

impl Mounted {
    /// A row whose own `on_touch` taps, holding `trigger`.
    fn row(trigger: impl FnOnce() -> Element) -> Mounted {
        host_mock::pump::install_scheduler();
        Robot::new().reset();
        let h = host_mock::Harness::new();
        let taps = Rc::new(Cell::new(0u32));
        let tree = h.world.enter(|| {
            install_idea_theme(light_theme());
            let on_tap = {
                let taps = taps.clone();
                tap(TapRecognizer::new(), move || taps.set(taps.get() + 1))
            };
            runtime_core::view(vec![trigger()])
                .on_touch(move |ev| on_tap(ev))
                .into_element()
        });
        let realized = h.mount(tree);
        h.flush();
        Mounted { h, taps, _realized: realized }
    }

    /// The live node that shows `label`: where a finger on it lands.
    fn node_showing(&self, label: &str) -> u32 {
        fn walk(h: &host_mock::Harness, label: &str, node: u32) -> Option<u32> {
            let shows = h.shared.live_text.borrow().get(&node).is_some_and(|t| t == label)
                || h.kind_of(node).is_some_and(|k| k.contains(&format!("{label:?}")));
            if shows {
                return Some(node);
            }
            h.children_of(node).into_iter().find_map(|c| walk(h, label, c))
        }
        self.h
            .live_roots()
            .into_iter()
            .find_map(|r| walk(&self.h, label, r))
            .unwrap_or_else(|| panic!("nothing shows {label:?}"))
    }

    fn press(&self, hit: u32, phase: TouchPhase, t_ms: u64) {
        self.h.touch(hit, phase, TouchPoint::new(4.0, 4.0), t_ms);
    }

    /// Fire every queued timer, then commit what they staged.
    fn elapse(&self) {
        host_mock::pump::pump_timers();
        self.h.flush();
    }

    /// Anchored portals on screen: an open tooltip bubble or card.
    fn portals(&self) -> usize {
        fn walk(h: &host_mock::Harness, node: u32, n: &mut usize) {
            if h.kind_of(node).is_some_and(|k| k.starts_with("portal")) {
                *n += 1;
            }
            for c in h.children_of(node) {
                walk(h, c, n);
            }
        }
        let mut n = 0;
        for root in self.h.live_roots() {
            walk(&self.h, root, &mut n);
        }
        n
    }
}

fn tooltip() -> Element {
    ui! {
        Tooltip(text = "Open the session") { text { "icon" } }
    }
}

fn hover_card() -> Element {
    ui! {
        HoverCard(
            content = || ui! { text { "Session details" } },
            card_test_id = Some(CARD),
        ) {
            text { "icon" }
        }
    }
}

#[test]
fn regression_683_short_press_on_a_tooltip_trigger_taps_the_row() {
    let m = Mounted::row(tooltip);
    let icon = m.node_showing("icon");
    m.press(icon, TouchPhase::Began, 0);
    m.press(icon, TouchPhase::Ended, 100);
    assert_eq!(m.taps.get(), 1, "the row's tap must hear a short press on the trigger");
    m.elapse();
    assert_eq!(m.portals(), 0, "a short press opens no bubble");
}

#[test]
fn regression_683_holding_a_tooltip_trigger_opens_the_bubble_without_tapping_the_row() {
    let m = Mounted::row(tooltip);
    let icon = m.node_showing("icon");
    m.press(icon, TouchPhase::Began, 0);
    m.elapse(); // the long-press hold timer
    assert_eq!(m.portals(), 1, "the hold opens the bubble");
    m.press(icon, TouchPhase::Ended, 600);
    assert_eq!(m.taps.get(), 0, "a recognized hold must not tap the row");
}

#[test]
fn regression_683_short_press_on_a_hover_card_trigger_taps_the_row() {
    let m = Mounted::row(hover_card);
    let icon = m.node_showing("icon");
    m.press(icon, TouchPhase::Began, 0);
    m.press(icon, TouchPhase::Ended, 100);
    assert_eq!(m.taps.get(), 1, "the row's tap must hear a short press on the trigger");
    m.elapse();
    assert!(Robot::new().find(Query::test_id(CARD)).is_none(), "a short press opens no card");
}

#[test]
fn regression_683_holding_a_hover_card_trigger_opens_the_card_without_tapping_the_row() {
    let m = Mounted::row(hover_card);
    let icon = m.node_showing("icon");
    m.press(icon, TouchPhase::Began, 0);
    m.elapse(); // the long-press hold timer
    assert!(Robot::new().find(Query::test_id(CARD)).is_some(), "the hold opens the card");
    m.press(icon, TouchPhase::Ended, 600);
    assert_eq!(m.taps.get(), 0, "a recognized hold must not tap the row");
}

/// The guarantee #683 must not loosen: a button inside the trigger still
/// swallows the row's tap.
#[test]
fn a_button_inside_a_tooltip_still_swallows_the_rows_tap() {
    let m = Mounted::row(|| {
        ui! {
            Tooltip(text = "Delete") { button(label = "Delete".to_string(), on_click = || {}) }
        }
    });
    let button = m.node_showing("Delete");
    m.press(button, TouchPhase::Began, 0);
    m.press(button, TouchPhase::Ended, 100);
    assert_eq!(m.taps.get(), 0);
}

/// How ade saw #683: the Robot's click on a Tooltip-wrapped icon inside a
/// tappable row reached nothing. Robot clicks follow the same chain rule.
#[test]
fn regression_683_robot_click_on_a_tooltip_trigger_taps_the_row() {
    let m = Mounted::row(|| {
        ui! {
            Tooltip(text = "Open the session") {
                text(test_id = "row-icon") { "icon" }
            }
        }
    });
    let robot = Robot::new();
    let icon = robot.find(Query::test_id("row-icon")).expect("the icon is on screen");
    m.h.world.enter(|| robot.click(&icon)).expect("the click lands");
    assert_eq!(m.taps.get(), 1, "the row's tap must hear the Robot's click on the trigger");
}
