//! LumiTask #3782: the sidebar had no landmark role and its open row no
//! current state, so a screen reader could neither jump to the app's
//! navigation nor tell which destination was open. `AppFrame`'s sidebar is
//! a `Navigation` landmark (web `role="navigation"`), and a `SidebarItem`
//! whose `active` is on carries `CURRENT` (web `aria-current="page"`),
//! following a live `active` in place.

use std::rc::Rc;

use host_mock::Harness;
use idea_ui::{install_idea_theme, light_theme};
use idea_ui_layout::{AppFrame, SidebarItem, SidebarState};
use runtime_core::accessibility::AccessibilityTraits;
use runtime_core::{rx, signal, ui, viewport_size, Role, ViewportSize};
use runtime_vocabulary::robot::Robot;

/// The nodes on screen under the harness's roots.
fn live_nodes(h: &Harness) -> Vec<u32> {
    fn walk(h: &Harness, node: u32, out: &mut Vec<u32>) {
        out.push(node);
        for child in h.children_of(node) {
            walk(h, child, out);
        }
    }
    let mut out = Vec::new();
    for root in h.live_roots() {
        walk(h, root, &mut out);
    }
    out
}

/// Whether `kind` (a node's created kind, `text "Projects"`) is under `node`.
fn holds(h: &Harness, node: u32, kind: &str) -> bool {
    h.children_of(node).into_iter().any(|c| h.kind_of(c).as_deref() == Some(kind) || holds(h, c, kind))
}

#[test]
fn regression_3782_sidebar_is_a_navigation_landmark_and_marks_the_open_screen() {
    host_mock::pump::install_scheduler();
    Robot::new().reset();
    let h = Harness::new();
    let open = Rc::new(std::cell::Cell::new(None));
    let out = open.clone();
    let tree = h.world.enter(|| {
        install_idea_theme(light_theme());
        viewport_size().set(ViewportSize::new(1440.0, 800.0));
        let screen = signal(0u8);
        out.set(Some(screen));
        let sidebar = SidebarState::default();
        let to = |n: u8| -> Rc<dyn Fn()> { Rc::new(move || screen.set(n)) };
        ui! {
            AppFrame(
                state = sidebar,
                sidebar = vec![ui! {
                    SidebarItem(sidebar = sidebar, label = "Projects".to_string(), active = rx!(screen.get() == 0), on_press = to(0))
                    SidebarItem(sidebar = sidebar, label = "Workers".to_string(), active = rx!(screen.get() == 1), on_press = to(1))
                }],
            ) {
                view {}
            }
        }
    });
    h.flush();
    let _realized = h.mount(tree);
    h.flush();

    let landmarks = h.shared.a11y.borrow().values().filter(|(p, _)| p.role == Some(Role::Navigation)).count();
    assert_eq!(landmarks, 1, "the sidebar is one navigation landmark");

    // A row reads its visible label: find its pressable by the text under it.
    let row_current = |h: &Harness, name: &str| -> bool {
        let text = format!("text {name:?}");
        let a11y = h.shared.a11y.borrow();
        let rows: Vec<_> = live_nodes(h)
            .into_iter()
            .filter(|n| h.kind_of(*n).as_deref() == Some("pressable") && holds(h, *n, &text))
            .collect();
        assert_eq!(rows.len(), 1, "one live row reads {name}");
        a11y.get(&rows[0]).is_some_and(|(p, _)| p.traits.contains(AccessibilityTraits::CURRENT))
    };
    assert!(row_current(&h, "Projects"), "the open screen's row is current");
    assert!(!row_current(&h, "Workers"));

    open.get().unwrap().set(1);
    h.flush();
    assert!(!row_current(&h, "Projects"), "leaving a screen clears it");
    assert!(row_current(&h, "Workers"), "and the new row is current");
}
