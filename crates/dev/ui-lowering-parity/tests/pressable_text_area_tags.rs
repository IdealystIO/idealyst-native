//! The `pressable` and `text_area` `ui!` tags.
//!
//! Before these tags a clickable box with children (a menu row, an image
//! tile, an icon button) could not be written in `ui!`:
//! `pressable(on_click = f) { … }` failed with "missing angle brackets in
//! associated item path" on the first child, so authors dropped to
//! `{ pressable(vec![…], f).with_style(…).into_element() }`. `text_area`
//! had the same gap. Each test mounts the tag on the recording host and
//! checks the props arrive.

use std::cell::Cell;
use std::rc::Rc;

use host_mock::Harness;
use runtime_macros::ui;
use runtime_scene::realize;
use runtime_vocabulary::glue::{Element, PressActivation, Role};
use runtime_world::signal;

fn harness() -> Harness {
    let h = Harness::new();
    h.record_all();
    h
}

fn has_op(ops: &[String], needle: &str) -> bool {
    ops.iter().any(|op| op.contains(needle))
}

/// Mount `build` and flush; the returned value keeps it mounted.
fn mount(h: &Harness, build: impl FnOnce() -> Element) -> impl Sized {
    let realized = h.world.enter(|| realize(&h.backend, &h.registry, build()));
    h.flush();
    realized
}

#[test]
fn regression_3857_pressable_tag_takes_children_and_on_click() {
    let h = harness();
    let pressed = Rc::new(Cell::new(0));
    let p = pressed.clone();
    let _keep = mount(&h, move || ui! {
        pressable(
            on_click = move || p.set(p.get() + 1),
            a11y_role = Role::Button,
            a11y_label = "Open menu",
            test_id = "menu-row",
        ) {
            text { "Menu" }
            text { "›" }
        }
    });
    let ops = h.take_log();
    assert!(has_op(&ops, "pressable"), "a pressable node is created; ops:\n{}", ops.join("\n"));
    // Both children land inside it.
    assert!(has_op(&ops, "text \"Menu\""), "{}", ops.join("\n"));
    assert!(has_op(&ops, "text \"›\""), "{}", ops.join("\n"));

    h.press_labelled("Menu");
    h.flush();
    assert_eq!(pressed.get(), 1, "the press reaches on_click");
}

#[test]
fn regression_3857_pressable_disabled_blocks_the_press() {
    let h = harness();
    let pressed = Rc::new(Cell::new(0));
    let p = pressed.clone();
    let _keep = mount(&h, move || ui! {
        pressable(on_click = move || p.set(p.get() + 1), disabled = true) {
            text { "Tile" }
        }
    });
    h.press_labelled("Tile");
    h.flush();
    assert_eq!(pressed.get(), 0, "a disabled pressable never fires on_click");
}

#[test]
fn regression_3857_pressable_activation_reaches_the_host() {
    let h = harness();
    let _keep = mount(&h, || ui! {
        pressable(on_click = || {}, activation = PressActivation::Down) {
            text { "Menu" }
        }
    });
    let ops = h.take_log();
    assert!(
        has_op(&ops, "pressable_on_down"),
        "`activation = Down` asks the host for a press-on-down node; ops:\n{}",
        ops.join("\n")
    );
}

/// `on_click = method(sig)` lowers to a fire closure, as on `button`.
#[test]
fn regression_3857_pressable_on_click_takes_the_reactive_call_shape() {
    let h = harness();
    let count = h.world.enter(|| signal(0_i32));
    let bump = move |c: i32| c + 1;
    let _keep = mount(&h, move || ui! {
        pressable(on_click = bump(count) => count) {
            text { "Add" }
        }
    });
    h.press_labelled("Add");
    h.flush();
    assert_eq!(h.world.enter(|| count.get()), 1);
}

#[test]
fn regression_3857_text_area_tag_lowers_value_and_setters() {
    let h = harness();
    let value = h.world.enter(|| signal(String::from("hello")));
    let _keep = mount(&h, move || ui! {
        text_area(
            value = value,
            on_change = move |s: String| value.set(s),
            placeholder = "Notes",
            min_rows = 3,
            max_rows = 8,
            wrap = false,
        )
    });
    let ops = h.take_log();
    assert!(
        has_op(&ops, "text_area wrap=false min_rows=Some(3) max_rows=Some(8)"),
        "the row bounds and wrap reach the host; ops:\n{}",
        ops.join("\n")
    );
    (h.text_input_change(0))("edited".into());
    h.flush();
    assert_eq!(h.world.enter(|| value.get()), "edited", "on_change reaches the author");
}
