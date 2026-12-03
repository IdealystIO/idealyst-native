//! A text area's caret and selection, as byte ranges into its value: the
//! handle's `selection` / `set_selection` / `replace_range` /
//! `caret_anchor`, and `on_selection_change`.
//!
//! The mock holds its widget's text and selection in UTF-16 the way every
//! native control does, so these pin the byte↔UTF-16 conversion end to
//! end, not just in the helpers. The case they are built around is a
//! typeahead: typing `{dens` in a formula editor, the app reads the caret,
//! finds the partial reference before it, replaces it with the picked one
//! and opens its menu at the caret.

use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;

use host_mock::Harness;
use runtime_scene::realize;
use runtime_shared::primitives::text_area::TextAreaHandle;
use runtime_vocabulary::builders::text_area;

fn harness() -> Harness {
    let h = Harness::new();
    h.record_all();
    h
}

type Seen = Rc<RefCell<Vec<Range<usize>>>>;

/// Mount a text area holding `value`, returning its handle, its node and
/// every selection report.
fn mount(h: &Harness, value: &str) -> (TextAreaHandle, u32, Seen, Rc<RefCell<Vec<String>>>, Box<dyn std::any::Any>) {
    let handle: Rc<RefCell<Option<TextAreaHandle>>> = Rc::default();
    let seen: Seen = Rc::default();
    let changes: Rc<RefCell<Vec<String>>> = Rc::default();
    let (fill, s, c) = (handle.clone(), seen.clone(), changes.clone());
    let realized = h.world.enter(|| {
        realize(
            &h.backend,
            &h.registry,
            text_area()
                .value(value.to_owned())
                .on_change(move |v| c.borrow_mut().push(v))
                .on_selection_change(move |r| s.borrow_mut().push(r))
                .on_handle(move |hd| *fill.borrow_mut() = Some(hd))
                .build(),
        )
    });
    let handle = handle.borrow().clone().expect("handle filled at mount");
    (handle, 0, seen, changes, Box::new(realized))
}

#[test]
fn the_selection_reads_as_a_byte_range_past_multi_byte_text() {
    let h = harness();
    // é is 2 bytes / 1 unit; 😀 is 4 bytes / 2 units.
    let (handle, node, _, _, _r) = mount(&h, "é😀 {x");
    host_mock::move_text_area_selection(node, 4, 6);
    assert_eq!(handle.selection(), Some(7..9));
    assert_eq!(&handle.value()[7..9], "{x");
}

#[test]
fn typeahead_replaces_the_partial_reference_and_leaves_the_caret_after_it() {
    let h = harness();
    let (handle, node, _, changes, _r) = mount(&h, "ROUND({adv} * ");
    host_mock::type_into_text_area(node, "{dens");
    let caret = handle.selection().expect("a caret");
    assert_eq!(caret, 19..19);
    let value = handle.value();
    let open = value[..caret.start].rfind('{').unwrap();
    handle.replace_range(open..caret.end, "{project.rock_density}");
    let done = "ROUND({adv} * {project.rock_density}";
    assert_eq!(handle.value(), done);
    assert_eq!(handle.selection(), Some(done.len()..done.len()));
    // One change for the typing, one for the replacement: the edit goes
    // through the change path, so the controlling signal follows it.
    assert_eq!(changes.borrow().last().map(String::as_str), Some(done));
}

#[test]
fn caret_moves_that_change_no_text_are_reported() {
    let h = harness();
    let (_handle, node, seen, changes, _r) = mount(&h, "a😀b");
    host_mock::move_text_area_selection(node, 1, 1);
    host_mock::move_text_area_selection(node, 3, 3);
    assert_eq!(seen.borrow().as_slice(), [1..1, 5..5]);
    assert!(changes.borrow().is_empty(), "no text changed");
}

#[test]
fn a_repeated_report_of_the_same_range_fires_once() {
    let h = harness();
    let (_handle, node, seen, _, _r) = mount(&h, "abc");
    host_mock::move_text_area_selection(node, 1, 2);
    host_mock::move_text_area_selection(node, 1, 2);
    assert_eq!(seen.borrow().as_slice(), [1..2]);
}

#[test]
fn set_selection_is_reported_like_a_user_move() {
    let h = harness();
    let (handle, _, seen, _, _r) = mount(&h, "é😀b");
    handle.set_selection(2..6);
    assert_eq!(handle.selection(), Some(2..6));
    assert_eq!(seen.borrow().last(), Some(&(2..6)));
}

#[test]
fn the_caret_anchor_follows_the_caret() {
    let h = harness();
    let (handle, node, _, _, _r) = mount(&h, "abcdef");
    let anchor = handle.caret_anchor();
    host_mock::move_text_area_selection(node, 2, 2);
    let first = anchor.rect().expect("measured");
    host_mock::move_text_area_selection(node, 5, 5);
    let second = anchor.rect().expect("measured");
    assert!(second.x > first.x, "the anchor re-reads the caret each time: {first:?} then {second:?}");
}
