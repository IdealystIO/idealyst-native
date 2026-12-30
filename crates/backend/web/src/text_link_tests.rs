//! Browser tests for link runs in styled text (`TextRun::link`): the
//! `<a>` markup and which clicks reach the text's link handler. Run as
//! `tests.rs`'s module docs describe (`cargo test --target
//! wasm32-unknown-unknown -- text_link`).

use std::cell::RefCell;
use std::rc::Rc;

use runtime_shared::{RunUnderline, TextRun, TextRunStyle};
use runtime_vocabulary::caps::TextOps;
use wasm_bindgen_test::*;
use web_glue::JsCast;

use crate::WebBackend;

wasm_bindgen_test_configure!(run_in_browser);

/// A mounted styled text "see [docs] now" whose middle run links to
/// `https://example.com/docs`, plus the targets its link handler saw.
fn linked_text() -> (WebBackend, web_glue::dom::Element, Rc<RefCell<Vec<String>>>) {
    crate::tests::install_mount();
    let mut backend = WebBackend::new("#app");
    let runs = vec![
        TextRun::plain("see "),
        TextRun::styled("docs", TextRunStyle { underline: Some(RunUnderline::solid()), ..Default::default() })
            .with_link("https://example.com/docs"),
        TextRun::plain(" now"),
    ];
    let node = backend.create_styled_text(&runs, &Default::default());
    let seen = Rc::new(RefCell::new(Vec::new()));
    let s = seen.clone();
    backend.set_text_link_handler(&node, Rc::new(move |t: &str| s.borrow_mut().push(t.to_string())));
    let doc = web_glue::dom::window().unwrap().document().unwrap();
    doc.get_element_by_id("app").unwrap().append_child(&node).unwrap();
    (backend, node.unchecked_into(), seen)
}

fn anchor_of(outer: &web_glue::dom::Element) -> web_glue::dom::Element {
    outer.query_selector("a").unwrap().expect("the link run renders as an <a>")
}

/// A link run is a real `<a href target=_blank rel=noopener>` whose look is
/// the run's own style (the reset first), and the other runs stay spans.
#[wasm_bindgen_test]
fn text_link_run_renders_a_real_anchor() {
    let (_b, outer, _seen) = linked_text();
    let a = anchor_of(&outer);
    assert_eq!(a.get_attribute("href").as_deref(), Some("https://example.com/docs"));
    assert_eq!(a.get_attribute("target").as_deref(), Some("_blank"));
    assert_eq!(a.get_attribute("rel").as_deref(), Some("noopener"));
    assert_eq!(a.text_content().as_deref(), Some("docs"));
    let style = a.get_attribute("style").unwrap();
    assert!(style.starts_with(css::LINK_RUN_RESET_STYLE), "{style}");
    assert!(style.contains("text-decoration-line: underline"), "{style}");
    assert_eq!(outer.query_selector_all("span").unwrap().length(), 2, "the plain runs stay spans");
}

/// A plain primary click goes to the handler with the run's target, and
/// is default-prevented so the browser doesn't also open a tab.
#[wasm_bindgen_test]
fn text_link_plain_click_calls_the_handler() {
    let (_b, outer, seen) = linked_text();
    let a = anchor_of(&outer);
    let ev = click(false, 0);
    a.dispatch_event(&ev).unwrap();
    assert_eq!(*seen.borrow(), vec!["https://example.com/docs".to_string()]);
    assert!(ev.default_prevented(), "the app's click must not also navigate");
}

/// A modified or middle click is the browser's (new tab, new window): the
/// handler doesn't run and nothing is prevented.
#[wasm_bindgen_test]
fn text_link_modified_and_middle_clicks_stay_the_browsers() {
    let (_b, outer, seen) = linked_text();
    let a = anchor_of(&outer);
    // Read what our listener (on the outer span) did, then keep the test
    // page in place: `#app` sees the click after it, while it bubbles, and
    // stops the browser opening a tab for it.
    let prevented_by_us = Rc::new(RefCell::new(Vec::new()));
    let p = prevented_by_us.clone();
    let app = web_glue::dom::window().unwrap().document().unwrap().get_element_by_id("app").unwrap();
    let _guard = crate::glue_dom::listen(&app, "click", Default::default(), move |ev| {
        p.borrow_mut().push(ev.default_prevented());
        ev.prevent_default();
    });
    for ev in [click(true, 0), click(false, 1)] {
        a.dispatch_event(&ev).unwrap();
    }
    assert!(seen.borrow().is_empty(), "a modified/middle click reached the handler");
    assert_eq!(*prevented_by_us.borrow(), vec![false, false], "the browser's default must stay");
}

/// A click on a plain run is not a link activation.
#[wasm_bindgen_test]
fn text_link_click_outside_a_link_does_nothing() {
    let (_b, outer, seen) = linked_text();
    let span = outer.query_selector("span").unwrap().unwrap();
    span.dispatch_event(&click(false, 0)).unwrap();
    assert!(seen.borrow().is_empty());
}

/// The handler sits on the outer span, so it survives a rebuild of the
/// runs (`update_styled_text`), and a link the update adds works.
#[wasm_bindgen_test]
fn text_link_handler_survives_update_styled_text() {
    let (mut b, outer, seen) = linked_text();
    let node: web_glue::dom::Node = outer.clone().unchecked_into();
    b.update_styled_text(&node, &[TextRun::plain("now "), TextRun::new("here").with_link("https://example.com/new")]);
    anchor_of(&outer).dispatch_event(&click(false, 0)).unwrap();
    assert_eq!(*seen.borrow(), vec!["https://example.com/new".to_string()]);
}

/// A run whose target a link must not open by default (`javascript:`)
/// gets no `href`, so neither a modified click nor the browser's own
/// handling can run it; a click and Enter still reach the handler with the
/// target as written, which decides.
#[wasm_bindgen_test]
fn regression_a_script_link_run_is_inert_to_the_browser() {
    crate::tests::install_mount();
    let mut backend = WebBackend::new("#app");
    let runs = vec![TextRun::plain("run "), TextRun::new("this").with_link("javascript:alert(1)")];
    let node = backend.create_styled_text(&runs, &Default::default());
    let seen = Rc::new(RefCell::new(Vec::new()));
    let s = seen.clone();
    backend.set_text_link_handler(&node, Rc::new(move |t: &str| s.borrow_mut().push(t.to_string())));
    let doc = web_glue::dom::window().unwrap().document().unwrap();
    doc.get_element_by_id("app").unwrap().append_child(&node).unwrap();
    let outer: web_glue::dom::Element = node.unchecked_into();
    let a = anchor_of(&outer);
    assert_eq!(a.get_attribute("href"), None, "a javascript: run must have no href");
    assert_eq!(a.get_attribute(css::LINK_TARGET_ATTR).as_deref(), Some("javascript:alert(1)"));
    assert_eq!(a.get_attribute("tabindex").as_deref(), Some("0"), "it stays focusable");

    let ev = click(false, 0);
    a.dispatch_event(&ev).unwrap();
    assert!(ev.default_prevented());
    let init = web_glue::dom::KeyboardEventInit::new();
    init.set_bubbles(true);
    init.set_cancelable(true);
    init.set_key("Enter");
    let enter: web_glue::dom::Event =
        web_glue::dom::KeyboardEvent::new_with_keyboard_event_init_dict("keydown", &init).unwrap().unchecked_into();
    a.dispatch_event(&enter).unwrap();
    assert!(enter.default_prevented());
    assert_eq!(*seen.borrow(), vec!["javascript:alert(1)".to_string(); 2]);
}

/// A bubbling, cancelable `click` — `ctrl` held or not, `button` 0
/// (primary) or 1 (middle).
fn click(ctrl: bool, button: i16) -> web_glue::dom::Event {
    let init = web_glue::dom::MouseEventInit::new();
    init.set_bubbles(true);
    init.set_cancelable(true);
    init.set_ctrl_key(ctrl);
    init.set_button(button);
    web_glue::dom::MouseEvent::new_with_mouse_event_init_dict("click", &init)
        .expect("construct click")
        .unchecked_into()
}
