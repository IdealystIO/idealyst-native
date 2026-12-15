//! `Node::move_before`: the state-preserving move, and its refusal (`false`,
//! nothing changed) where the browser cannot make it, so a caller can fall
//! back to `insert_before`.

#![cfg(target_arch = "wasm32")]

use wasm_bindgen_test::{wasm_bindgen_test, wasm_bindgen_test_configure};
use web_glue::JsCast;
use web_glue::dom::*;

wasm_bindgen_test_configure!(run_in_browser);

fn doc() -> Document {
    window().unwrap().document().unwrap()
}

fn has_move_before() -> bool {
    let probe: Element = doc().create_element("div").unwrap();
    web_glue::js::Reflect::has(probe.as_ref(), &web_glue::JsValue::from_str("moveBefore")).unwrap()
}

#[wasm_bindgen_test]
fn move_before_moves_a_connected_node_and_keeps_its_focus() {
    let d = doc();
    let parent: Node = d.create_element("div").unwrap().unchecked_into();
    d.body().unwrap().append_child(&parent).unwrap();
    let a: Node = d.create_element("input").unwrap().unchecked_into();
    let b: Node = d.create_element("div").unwrap().unchecked_into();
    parent.append_child(&a).unwrap();
    parent.append_child(&b).unwrap();
    let input: HtmlElement = a.clone().unchecked_into();
    input.focus().unwrap();

    let moved = parent.move_before(&b, Some(&a));
    assert_eq!(moved, has_move_before(), "moves exactly when the browser has moveBefore");
    if moved {
        assert!(parent.first_child().unwrap().is_same_node(Some(&b)), "b moved before a");
        // Move the focused node itself: focus stays on it.
        assert!(parent.move_before(&a, None));
        assert!(parent.last_child().unwrap().is_same_node(Some(&a)));
        let active = d.active_element().unwrap();
        assert!(active.is_same_node(Some(&a)), "moveBefore keeps the focus");
    } else {
        assert!(parent.first_child().unwrap().is_same_node(Some(&a)), "a refused move changes nothing");
    }
    parent.unchecked_ref::<Element>().remove();
}

#[wasm_bindgen_test]
fn move_before_refuses_a_node_outside_the_document() {
    let d = doc();
    let parent: Node = d.create_element("div").unwrap().unchecked_into();
    d.body().unwrap().append_child(&parent).unwrap();
    let fresh: Node = d.create_element("div").unwrap().unchecked_into();
    assert!(!parent.move_before(&fresh, None), "a detached node is not moved");
    assert!(fresh.parent_node().is_none(), "and is left where it was");
    parent.unchecked_ref::<Element>().remove();
}
