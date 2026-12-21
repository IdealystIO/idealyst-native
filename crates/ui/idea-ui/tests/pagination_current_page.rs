//! LumiTask #3782: Pagination drew the current page's fill but told
//! assistive tech nothing, so a screen reader could not hear which page
//! was open. The current page's cell carries `CURRENT` (web
//! `aria-current="page"`), and it moves with the page.

use std::rc::Rc;

use idea_ui::{install_idea_theme, light_theme, Pagination};
use runtime_core::accessibility::AccessibilityTraits;
use runtime_core::{signal, ui, viewport_size, Signal, ViewportSize};
use runtime_vocabulary::robot::Robot;

/// The nodes on screen under the harness's roots.
fn live_nodes(h: &host_mock::Harness) -> Vec<u32> {
    fn walk(h: &host_mock::Harness, node: u32, out: &mut Vec<u32>) {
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

/// The text of every live cell marked current.
fn current_cells(h: &host_mock::Harness) -> Vec<String> {
    let live = live_nodes(h);
    let a11y = h.shared.a11y.borrow();
    live.iter()
        .filter(|n| a11y.get(n).is_some_and(|(p, _)| p.traits.contains(AccessibilityTraits::CURRENT)))
        .map(|n| h.children_of(*n).iter().filter_map(|c| h.kind_of(*c)).collect::<Vec<_>>().join(" "))
        .collect()
}

#[test]
fn regression_3782_pagination_marks_the_current_page_for_assistive_tech() {
    Robot::new().reset();
    let h = host_mock::Harness::new();
    let page: Rc<std::cell::Cell<Option<Signal<usize>>>> = Rc::default();
    let out = page.clone();
    let tree = h.world.enter(|| {
        install_idea_theme(light_theme());
        viewport_size().set(ViewportSize::new(1280.0, 800.0));
        let p = signal(5usize);
        out.set(Some(p));
        let go: Rc<dyn Fn(usize)> = Rc::new(move |n| p.set(n));
        ui! { view { Pagination(page = p, total = 20, on_change = go) } }
    });
    let _realized = h.mount(tree);
    h.flush();
    assert_eq!(current_cells(&h), vec!["text \"5\"".to_string()], "only page 5 is current");

    page.get().unwrap().set(6);
    h.flush();
    assert_eq!(current_cells(&h), vec!["text \"6\"".to_string()], "the mark moves with the page");
}
