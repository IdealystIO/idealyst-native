//! `ListAnchor::End`, `on_start_reached` and `on_at_end`, spelled the way
//! an author spells them, all the way to the backend.
//!
//! Mounted through the real `realize` path against `host-mock`: the `ui!`
//! lowering → the `GlueFlatList` setter → the prim field → the handler →
//! `VirtualizerOps::configure_virtualizer_anchor`. The mock keeps the
//! settings it was handed, so a test can check them and fire the
//! observers to stand in for the reader moving. The scrolling rules
//! themselves are `runtime_shared::primitives::virtualizer_anchor`'s
//! (tested there) and each backend's.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use host_mock::Harness;
use runtime_macros::ui;
use runtime_vocabulary::glue::{text, Element, IntoElement as _, ListAnchor};
use runtime_world::signal;

fn harness() -> Harness {
    let h = Harness::new();
    h.shared.splice.set(true);
    h
}

fn lines(h: &Harness, prefix: &str) -> Vec<String> {
    h.shared.log.borrow().iter().filter(|l| l.starts_with(prefix)).cloned().collect()
}

#[test]
fn an_end_anchored_flat_list_hands_its_settings_to_the_backend() {
    let h = harness();
    let starts = Rc::new(Cell::new(0u32));
    let pinned = Rc::new(RefCell::new(Vec::new()));
    let (s, p) = (starts.clone(), pinned.clone());
    let tree: Element = h.world.enter(|| {
        let items = signal(vec![1u32, 2, 3]);
        ui! {
            flat_list(
                data = items,
                render = |_i, n: &u32| text(format!("{n}")).into(),
                anchor = ListAnchor::End,
                on_start_reached = move || s.set(s.get() + 1),
                start_reached_threshold = 600.0,
                on_at_end = move |at_end| p.borrow_mut().push(at_end),
            )
        }
    });
    let _realized = h.mount(tree);
    h.flush();

    let got = lines(&h, "virtualizer_anchor ");
    assert_eq!(got.len(), 1, "configured exactly once; log:\n{:?}", h.shared.log.borrow());
    assert!(
        got[0].ends_with("End start=true start_threshold=600 at_end=true"),
        "the author's settings arrive intact: {}",
        got[0]
    );

    // Configured before the data effect's first `virtualizer_data_changed`,
    // so the backend's first fill already knows to open at the end.
    let log = h.shared.log.borrow().clone();
    let configured = log.iter().position(|l| l.starts_with("virtualizer_anchor ")).unwrap();
    let first_data = log.iter().position(|l| l.starts_with("virtualizer_data_changed")).unwrap();
    assert!(configured < first_data, "anchor after the first data change; log:\n{log:?}");

    let anchors = h.shared.virtualizer_anchors.borrow();
    let (_, cfg) = anchors.first().unwrap();
    (cfg.on_start_reached.as_ref().unwrap())();
    (cfg.on_at_end.as_ref().unwrap())(true);
    (cfg.on_at_end.as_ref().unwrap())(false);
    assert_eq!(starts.get(), 1);
    assert_eq!(*pinned.borrow(), vec![true, false]);
}

/// A plain list costs the backend no anchor call.
#[test]
fn a_start_anchored_list_with_no_observers_configures_nothing() {
    let h = harness();
    let tree: Element = h.world.enter(|| {
        let items = signal(vec![1u32, 2, 3]);
        ui! {
            flat_list(data = items, render = |_i, n: &u32| text(format!("{n}")).into())
        }
    });
    let _realized = h.mount(tree);
    h.flush();
    assert!(lines(&h, "virtualizer_anchor ").is_empty(), "{:?}", h.shared.log.borrow());
}

/// The observers alone, on a start-anchored list, still reach the backend:
/// `on_at_end` and `on_start_reached` work in both modes.
#[test]
fn observers_on_a_start_anchored_list_reach_the_backend() {
    let h = harness();
    let tree: Element = h.world.enter(|| {
        let items = signal(vec![1u32, 2, 3]);
        ui! {
            flat_list(
                data = items,
                render = |_i, n: &u32| text(format!("{n}")).into(),
                on_at_end = |_| {},
            )
        }
    });
    let _realized = h.mount(tree);
    h.flush();
    let got = lines(&h, "virtualizer_anchor ");
    assert_eq!(got.len(), 1);
    assert!(got[0].ends_with("Start start=false start_threshold=0 at_end=true"), "{}", got[0]);
}

/// An observer delivered after the list's scope is gone (a scroll event
/// queued behind a route change) does not run author code.
#[test]
fn observers_are_silent_after_the_list_is_torn_down() {
    let h = harness();
    let calls = Rc::new(Cell::new(0u32));
    let c = calls.clone();
    let tree: Element = h.world.enter(|| {
        let items = signal(vec![1u32]);
        ui! {
            flat_list(
                data = items,
                render = |_i, n: &u32| text(format!("{n}")).into(),
                on_at_end = move |_| c.set(c.get() + 1),
            )
        }
    });
    let realized = h.mount(tree);
    h.flush();
    let on_at_end = h.shared.virtualizer_anchors.borrow()[0].1.on_at_end.clone().unwrap();
    on_at_end(true);
    assert_eq!(calls.get(), 1);
    drop(realized);
    h.flush();
    on_at_end(false);
    assert_eq!(calls.get(), 1, "a torn-down list's observer still ran");
}

/// The handle's new methods reach the backend's handle ops.
#[test]
fn the_handle_scrolls_to_the_end_and_reads_at_end() {
    let h = harness();
    let handle: Rc<RefCell<Option<runtime_vocabulary::glue::primitives::flat_list::VirtualizerHandle>>> =
        Rc::new(RefCell::new(None));
    let slot = handle.clone();
    let tree: Element = h.world.enter(|| {
        let items = signal(vec![1u32, 2]);
        runtime_vocabulary::glue::flat_list::<_, _, (), _>(
            items,
            |_i, n: &u32| *n as u64,
            runtime_vocabulary::glue::fixed_size(20.0),
            |_i, n: &u32| text(format!("{n}")).into(),
        )
        .anchor(ListAnchor::End)
        .on_handle(move |hd| *slot.borrow_mut() = Some(hd))
        .into_element()
    });
    let _realized = h.mount(tree);
    h.flush();
    let hd = handle.borrow().clone().expect("handle filled");
    let _ = host_mock::take_handle_log();
    hd.scroll_to_end();
    assert!(hd.is_at_end());
    let log = host_mock::take_handle_log();
    assert!(log.iter().any(|l| l.contains("scroll_to_end")), "{log:?}");
    assert!(log.iter().any(|l| l.contains("is_at_end")), "{log:?}");
}

/// `hold_leading` reaches the backend's handle ops with its key (#2967).
#[test]
fn the_handle_holds_a_row_in_place() {
    let h = harness();
    let handle: Rc<RefCell<Option<runtime_vocabulary::glue::primitives::flat_list::VirtualizerHandle>>> =
        Rc::new(RefCell::new(None));
    let slot = handle.clone();
    let tree: Element = h.world.enter(|| {
        let items = signal(vec![1u32, 2]);
        runtime_vocabulary::glue::flat_list::<_, _, (), _>(
            items,
            |_i, n: &u32| *n as u64,
            runtime_vocabulary::glue::fixed_size(20.0),
            |_i, n: &u32| text(format!("{n}")).into(),
        )
        .anchor(ListAnchor::End)
        .on_handle(move |hd| *slot.borrow_mut() = Some(hd))
        .into_element()
    });
    let _realized = h.mount(tree);
    h.flush();
    let hd = handle.borrow().clone().expect("handle filled");
    let _ = host_mock::take_handle_log();
    hd.hold_leading(2);
    let log = host_mock::take_handle_log();
    assert!(log.iter().any(|l| l.contains("hold_leading 2")), "{log:?}");
}
