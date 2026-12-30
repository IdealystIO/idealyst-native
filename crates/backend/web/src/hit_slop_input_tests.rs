//! Hit slop with real components and real input.
//!
//! `primitives/hit_slop.rs` tests every rule with events a script made. Two
//! things those can't show are here: the browser's own event chain after a
//! press (its compatibility mouse events, its focus move, the click it
//! derives and where it aims it), and idea-ui's `Checkbox` and `Radio`,
//! whose labelled row has a tap of its own around the small control.
//!
//! Real input comes from the test driver
//! (`scripts/wasm-test-headless.py`, `data-wasm-input`). Under a driver
//! without it, such as chromedriver, those tests log a line and pass.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use runtime_scene::{realize, Registry};
use runtime_shared::{TouchPhase, TouchResponse};
use runtime_vocabulary::view;
use runtime_world::World;
use wasm_bindgen_test::*;
use web_glue::dom::Element;
use web_glue::{JsCast, JsValue};

use crate::primitives::hit_slop::tests::{doc, fire, synth, tap, Page, SLOP};
use crate::WebBackend;

wasm_bindgen_test_configure!(run_in_browser);

async fn sleep(ms: i32) {
    let promise = web_glue::js::Promise::new(&mut |resolve, _reject| {
        web_glue::dom::window().unwrap().set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, ms).unwrap();
    });
    let _ = web_glue::JsFuture::new(&promise).await;
}

/// Whether the driver sends real input; logs the skip when it does not.
fn real_input() -> bool {
    let window = web_glue::dom::window().unwrap();
    let on = web_glue::js::Reflect::get(window.as_ref(), &JsValue::from_str("__wasmTestInput")).is_ok_and(|v| v.as_bool() == Some(true));
    if !on {
        web_glue::dom::console::log_1(&JsValue::from_str("skipped: this driver sends no real input"));
    }
    on
}

/// Have the driver send `steps` (`mouse down 10 10 up 10 10`) and wait
/// until the page has had them.
async fn input(steps: &str) {
    let root = doc().document_element().unwrap();
    root.set_attribute("data-wasm-input", steps).unwrap();
    for _ in 0..500 {
        sleep(20).await;
        if !root.has_attribute("data-wasm-input") {
            // A touch's click follows its gesture, a little after the release.
            sleep(60).await;
            return;
        }
    }
    panic!("the driver never sent {steps:?}");
}

fn pressed(el: &Element) -> bool {
    el.has_attribute(css::PRESSED_ATTR)
}

/// UC-1 and UC-3 with a finger and a mouse: a press 5 px right of a small
/// pressable in a pressable row. The pressable shows pressed while held and
/// fires once; the row does neither.
#[wasm_bindgen_test]
async fn hit_slop_real_input_presses_the_control_once() {
    if !real_input() {
        return;
    }
    for device in ["touch", "mouse"] {
        let mut page = Page::new();
        let (row, row_n) = page.pressable(50.0, 50.0, 300.0, 120.0, "");
        // At (100, 100) on the page: the row is its containing block.
        let (el, n) = page.pressable(50.0, 50.0, 28.0, 28.0, SLOP);
        row.append_child(&el).unwrap();

        input(&format!("{device} down 133 114")).await;
        assert!(pressed(&el), "{device}: shows pressed while held");
        assert_eq!(n.get(), 0, "{device}: waits for the release");
        input(&format!("{device} up 133 114")).await;
        assert!(!pressed(&el), "{device}: released");
        assert_eq!((n.get(), row_n.get()), (1, 0), "{device}: the control fires once, the row does not");

        input(&format!("{device} down 250 150 up 250 150")).await;
        assert_eq!((n.get(), row_n.get()), (1, 1), "{device}: elsewhere the row fires");
    }
}

/// A press-down pressable fires at the press, and the browser's mouse
/// events and click that follow fire nothing more.
#[wasm_bindgen_test]
async fn hit_slop_real_input_fires_a_press_down_pressable_once() {
    if !real_input() {
        return;
    }
    for device in ["touch", "mouse"] {
        let mut page = Page::new();
        let n = Rc::new(Cell::new(0));
        let n2 = n.clone();
        let node = page.backend.create_pressable_on_down_impl(Rc::new(move || n2.set(n2.get() + 1)), &Default::default());
        page.place(&node, 100.0, 100.0, 28.0, 28.0, SLOP);
        input(&format!("{device} down 114 134")).await;
        assert_eq!(n.get(), 1, "{device}: at the press");
        input(&format!("{device} up 114 134")).await;
        assert_eq!(n.get(), 1, "{device}: and not again");
    }
}

/// BR-12: a mouse that leaves the tap area before it lifts presses nothing,
/// neither the control nor what it lifts over.
#[wasm_bindgen_test]
async fn hit_slop_real_input_lifted_outside_presses_nothing() {
    if !real_input() {
        return;
    }
    let mut page = Page::new();
    let (row, row_n) = page.pressable(50.0, 50.0, 300.0, 120.0, "");
    let (el, n) = page.pressable(50.0, 50.0, 28.0, 28.0, SLOP);
    row.append_child(&el).unwrap();
    input("mouse down 133 114 move 200 140 up 200 140").await;
    assert_eq!((n.get(), row_n.get()), (0, 0));
    assert!(!pressed(&el));
}

/// UC-7: the field takes the focus and keeps it. The browser's own focus
/// move for the press, which would go to what is under the finger, does not
/// take it back.
#[wasm_bindgen_test]
async fn hit_slop_real_input_focuses_a_text_field() {
    if !real_input() {
        return;
    }
    for device in ["touch", "mouse"] {
        let mut page = Page::new();
        let node = page.backend.create_text_input_impl("", None, Rc::new(|_| {}), None, None, false, &Default::default());
        let el = page.place(&node, 100.0, 100.0, 120.0, 30.0, "--iy-hit-t:10px;");
        input(&format!("{device} down 150 95 up 150 95")).await;
        assert!(doc().active_element().is_some_and(|a| a.is_same_node(Some(&el))), "{device}: the field is focused");
    }
}

/// A mouse press focuses the control as a press on its box does: focus
/// without a keyboard ring.
#[wasm_bindgen_test]
async fn hit_slop_real_input_focuses_without_a_ring() {
    if !real_input() {
        return;
    }
    let mut page = Page::new();
    let (el, _n) = page.pressable(100.0, 100.0, 28.0, 28.0, SLOP);
    let state = |el: &Element| (el.matches(":focus").unwrap(), el.matches(":focus-visible").unwrap());
    input("mouse down 114 114 up 114 114").await;
    let on_box = state(&el);
    input("mouse down 300 300 up 300 300").await;
    assert!(!el.matches(":focus").unwrap(), "a press on the page takes the focus away");
    input("mouse down 114 134 up 114 134").await;
    assert_eq!(state(&el), on_box, "(focused, ring) as for a press on the box");
}

/// A drag that starts in the slop of an `on_touch` view: the view keeps the
/// pointer through the capture it asks for from the copied `pointerdown`,
/// and hears the phases and positions it hears for a drag from its box.
#[wasm_bindgen_test]
async fn hit_slop_real_input_drags_an_on_touch_view_from_its_slop() {
    if !real_input() {
        return;
    }
    type Seen = Vec<(TouchPhase, f32, f32)>;
    async fn drag(from_y: f32) -> Seen {
        let mut page = Page::new();
        let node = page.backend.create_view_impl(&Default::default());
        let seen: Rc<RefCell<Seen>> = Rc::default();
        let s = seen.clone();
        page.backend.install_touch_handler_impl(
            &node,
            Rc::new(move |e| {
                s.borrow_mut().push((e.phase, e.window_position.x, e.window_position.y));
                TouchResponse::CONSUMED
            }),
        );
        page.place(&node, 100.0, 100.0, 28.0, 28.0, SLOP);
        input(&format!("mouse down 114 {from_y} move 200 200 move 300 300 up 300 300")).await;
        seen.take()
    }
    let expected = |from_y: f32| {
        vec![
            (TouchPhase::Began, 114.0, from_y),
            (TouchPhase::Moved, 200.0, 200.0),
            (TouchPhase::Moved, 300.0, 300.0),
            (TouchPhase::Ended, 300.0, 300.0),
        ]
    };
    assert_eq!(drag(114.0).await, expected(114.0), "from the box");
    assert_eq!(drag(134.0).await, expected(134.0), "from the slop");
}

/// `build` mounted in the page's top-left corner, 390 px wide.
struct Mounted {
    host: Element,
    world: World,
    _realized: runtime_scene::Realized<web_glue::dom::Node>,
    _backend: Rc<RefCell<WebBackend>>,
}

impl Mounted {
    async fn new(build: impl FnOnce() -> runtime_scene::Element) -> Mounted {
        crate::tests::install_mount();
        crate::scheduler::install_scheduler();
        let app = doc().get_element_by_id("app").unwrap();
        app.set_attribute("style", "position:fixed;left:0;top:0;width:390px;height:400px;margin:0;background:#fff").unwrap();
        let backend = Rc::new(RefCell::new(WebBackend::new("#app")));
        crate::install_global_self(&backend);
        let mut registry: Registry<WebBackend> = Registry::new();
        runtime_vocabulary::register_builtins(&mut registry);
        let registry = Rc::new(registry);
        let world = World::new();
        let realized = world.enter(|| {
            idea_theme::theme::install_idea_theme(idea_theme::theme::light_theme());
            // The test window is a tablet's width, where the tap area is
            // released by default.
            idea_ui::touch::set_touch_target_release(runtime_shared::Breakpoint::Xl);
            realize(&backend, &registry, view().child(build()).build())
        });
        app.append_child(&realized.collect_nodes().pop().expect("one root")).unwrap();
        let mounted = Mounted { host: app, world, _realized: realized, _backend: backend };
        mounted.settle().await;
        mounted
    }

    async fn settle(&self) {
        for _ in 0..4 {
            self.world.flush();
            sleep(20).await;
        }
    }
}

impl Drop for Mounted {
    fn drop(&mut self) {
        idea_ui::touch::set_touch_target_release(idea_ui::touch::TOUCH_TARGET_RELEASE);
    }
}

/// A press near the square or ring of a labelled control, inside its row,
/// by script and by hand: the small control takes it and the control
/// changes once, so the row's own tap has not fired as well. A press on the
/// label changes it once too, through the row.
async fn labelled_control_fires_once(role: &str, build: impl FnOnce() -> runtime_scene::Element, fired: Rc<Cell<u32>>) {
    let page = Mounted::new(build).await;
    let control = page
        .host
        .query_selector(&format!("[role={role}]"))
        .unwrap()
        .unwrap_or_else(|| panic!("no {role}: {}", page.host.inner_html()));
    let r = control.get_bounding_client_rect();
    // 5 px right of the box, on its middle line.
    let (x, y) = ((r.right() + 5.0).round(), (r.top() + r.height() / 2.0).round());
    let under = doc().element_from_point(x as f32, y as f32).expect("the row");
    assert!(!control.contains(Some(&under)) && page.host.contains(Some(&under)), "{role}: the press is past the box, on the row");

    fire(&under, &synth("PointerEvent", "pointerdown", x, y, &[]));
    assert!(pressed(&control), "{role}: the small control takes the press");
    fire(&under, &synth("PointerEvent", "pointercancel", x, y, &[]));
    page.settle().await;
    assert_eq!(fired.get(), 0, "{role}: a cancelled press changes nothing");

    let mut expected = 0;
    let mut check = |what: &str| {
        expected += 1;
        assert_eq!(fired.get(), expected, "{role}: {what} changes it once");
    };
    tap(x, y);
    page.settle().await;
    check("a scripted tap near the box");
    if real_input() {
        for device in ["touch", "mouse"] {
            input(&format!("{device} down {x} {y} up {x} {y}")).await;
            page.settle().await;
            check(&format!("a {device} near the box"));
        }
    }
    tap(r.right() + 40.0, y);
    page.settle().await;
    check("a tap on the label");
}

#[wasm_bindgen_test]
async fn hit_slop_a_labelled_checkbox_toggles_once() {
    let fired = Rc::new(Cell::new(0));
    let f = fired.clone();
    labelled_control_fires_once(
        "checkbox",
        move || {
            let value = runtime_core::signal(false);
            idea_ui::Checkbox(&idea_ui::CheckboxProps {
                label: runtime_core::Reactive::Static(Some("Remember this device".into())),
                value,
                on_change: Rc::new(move |v| {
                    f.set(f.get() + 1);
                    value.set(v);
                }),
                ..Default::default()
            })
        },
        fired,
    )
    .await;
}

#[wasm_bindgen_test]
async fn hit_slop_a_labelled_radio_selects_once() {
    let fired = Rc::new(Cell::new(0));
    let f = fired.clone();
    labelled_control_fires_once(
        "radio",
        move || {
            idea_ui::Radio(&idea_ui::RadioProps {
                label: runtime_core::Reactive::Static(Some("Pay every month".into())),
                on_select: Rc::new(move || f.set(f.get() + 1)),
                ..Default::default()
            })
        },
        fired,
    )
    .await;
}
