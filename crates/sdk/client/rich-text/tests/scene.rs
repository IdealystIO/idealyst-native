//! `rich_text_editor` mounted through the scene registry on the mock host:
//! the text-area mount every native backend shares, with the widget's text
//! and selection modeled in UTF-16 like a real text view's.

use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;

use host_mock::Harness;
use rich_text::{rich_text_editor, InlineObject, TextAreaHandle};
use runtime_vocabulary::glue::IntoElement;
use runtime_world::signal;

fn references(text: &str) -> Vec<InlineObject> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(open) = text[from..].find('{') {
        let open = from + open;
        let Some(close) = text[open..].find('}') else { break };
        let close = open + close + 1;
        out.push(InlineObject::new(open..close, &text[open + 1..close - 1]));
        from = close;
    }
    out
}

fn text_area_node(h: &Harness) -> u32 {
    let log = h.ops();
    let line = log.iter().find(|l| l.contains("text_area wrap=")).expect("a text area");
    line.split_whitespace().find_map(|w| w.strip_prefix('n').and_then(|n| n.parse().ok())).expect("a node id")
}

#[test]
fn chips_take_one_character_and_edits_map_back_to_the_source() {
    let h = Harness::with_registry(|r| rich_text::register(r));
    h.record_all();
    let src = h.world.enter(|| signal(String::from("{qty} * ")));
    let handle: Rc<RefCell<Option<TextAreaHandle>>> = Rc::default();
    let seen: Rc<RefCell<Vec<Range<usize>>>> = Rc::default();
    let (fill, s) = (handle.clone(), seen.clone());
    let element = rich_text_editor(src, move |v| src.set(v))
        .objects(references)
        .on_selection_change(move |r| s.borrow_mut().push(r))
        .on_handle(move |hd| *fill.borrow_mut() = Some(hd))
        .into_element();
    let _mounted = h.mount(element);
    let node = text_area_node(&h);
    // The widget holds one character for the chip: one step past it is
    // the end of `{qty}` in the source.
    host_mock::move_text_area_selection(node, 1, 1);
    assert_eq!(seen.borrow().last(), Some(&(5..5)));

    // Type a second reference at the end; it becomes a chip once closed.
    host_mock::move_text_area_selection(node, 4, 4);
    host_mock::type_into_text_area(node, "{dens}");
    h.flush();
    assert_eq!(h.world.enter(|| src.get()), "{qty} * {dens}");
    let handle = handle.borrow().clone().expect("bound");
    let end = "{qty} * {dens}".len();
    assert_eq!(handle.selection(), Some(end..end), "the caret after the new chip, in source bytes");
    assert_eq!(seen.borrow().last(), Some(&(end..end)));

    // Backspace: the widget deletes one character, the source the whole reference.
    host_mock::move_text_area_selection(node, 4, 5);
    host_mock::type_into_text_area(node, "");
    h.flush();
    assert_eq!(h.world.enter(|| src.get()), "{qty} * ");

    // The handle replaces in source terms.
    handle.replace_range(0..5, "{rate}");
    h.flush();
    assert_eq!(h.world.enter(|| src.get()), "{rate} * ");
    assert_eq!(handle.value(), "{rate} * ");
}

/// A host whose text view draws no styles (Windows, the mock) shows
/// Markdown as its text: hiding the markup without drawing what it means
/// would lose it, and an edit there edits the Markdown as typed.
#[test]
fn a_host_without_styles_shows_markdown_as_text() {
    let h = Harness::with_registry(|r| rich_text::register(r));
    h.record_all();
    let src = h.world.enter(|| signal(String::from("**bold** and _it_")));
    let handle: Rc<RefCell<Option<TextAreaHandle>>> = Rc::default();
    let fill = handle.clone();
    let element = rich_text_editor(src, move |v| src.set(v))
        .markdown()
        .on_handle(move |hd| *fill.borrow_mut() = Some(hd))
        .into_element();
    let _mounted = h.mount(element);
    let node = text_area_node(&h);
    assert_eq!(host_mock::text_area_value(node).as_deref(), Some("**bold** and _it_"), "the widget holds the Markdown as written");
    host_mock::move_text_area_selection(node, 0, 0);
    host_mock::type_into_text_area(node, "x");
    h.flush();
    assert_eq!(h.world.enter(|| src.get()), "x**bold** and _it_");
}

/// LumiTask #428: the editor never claimed `text_entry_focused()`, so an
/// app's bare-key shortcuts (Enter opening a row, Space ticking it) took
/// the keys typed into it. It claims it while focused, whether or not the
/// author listens to its focus, and lets go when it leaves.
#[test]
fn regression_the_editor_counts_as_a_text_entry_while_focused() {
    let h = Harness::with_registry(|r| rich_text::register(r));
    h.record_all();
    let src = h.world.enter(|| signal(String::from("notes")));
    let heard: Rc<RefCell<Vec<bool>>> = Rc::default();
    let seen = heard.clone();
    let element = rich_text_editor(src, move |v| src.set(v))
        .markdown()
        .on_focus_change(move |f| seen.borrow_mut().push(f))
        .into_element();
    let mounted = h.mount(element);
    let node = text_area_node(&h);
    let focus = h
        .shared
        .focus_handlers
        .borrow()
        .iter()
        .find(|(n, _)| *n == node)
        .map(|(_, f)| f.clone())
        .expect("the editor watches its focus");
    assert!(!runtime_shared::focus::text_entry_focused());
    h.world.enter(|| focus(true));
    assert!(runtime_shared::focus::text_entry_focused(), "focused: shortcuts stand down");
    h.world.enter(|| focus(false));
    assert!(!runtime_shared::focus::text_entry_focused());
    assert_eq!(*heard.borrow(), vec![true, false], "the author still hears it");
    // Removed while focused, with no blur: the claim goes with it.
    h.world.enter(|| focus(true));
    drop(mounted);
    h.flush();
    assert!(!runtime_shared::focus::text_entry_focused());
}

/// #4314: the editor counts as a text entry, so `dismiss_keyboard()` has to
/// be able to blur it as it does a `text_area`.
#[test]
fn regression_4314_dismiss_keyboard_blurs_the_editor() {
    let h = Harness::with_registry(|r| rich_text::register(r));
    h.record_all();
    let src = h.world.enter(|| signal(String::from("notes")));
    let _mounted = h.mount(rich_text_editor(src, move |v| src.set(v)).into_element());
    let node = text_area_node(&h);
    let focus = h.shared.focus_handlers.borrow().iter().find(|(n, _)| *n == node).map(|(_, f)| f.clone());
    h.world.enter(|| focus.expect("the editor watches its focus")(true));
    host_mock::take_handle_log();
    runtime_shared::focus::dismiss_keyboard();
    assert!(host_mock::take_handle_log().contains(&format!("blur n{node}")));
}

/// The editor had no accessible name on any backend: a screen reader read
/// an anonymous text box and a robot could not find it by label. The name
/// reaches the text view the native backends mount.
#[test]
fn regression_rich_text_editor_carries_its_accessible_name() {
    let h = Harness::with_registry(|r| rich_text::register(r));
    let src = h.world.enter(|| signal(String::new()));
    let _named = h.mount(rich_text_editor(src, move |v| src.set(v)).a11y_label("Notes").into_element());
    assert!(h.a11y_by_label("Notes").is_some(), "the text view is named");
}
