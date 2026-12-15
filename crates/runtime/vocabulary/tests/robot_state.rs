//! The robot reads a primitive's own state, and acts on a control as a
//! user would: a disabled control refuses, and an action moves the native
//! widget before its change callback reports it.
//!
//! Before this, element JSON carried only `{id, kind, test_id, label}` — a
//! test could not read a field's text, a toggle's checked state or whether
//! a control was disabled without the app exposing a signal — and every
//! robot action called the author's RAW callback, ahead of the disabled
//! gate and the slider's step snap. So a robot could type into a disabled
//! field, flip a disabled toggle and press a disabled button, and a test
//! could never check that "disabled" blocks input.
#![cfg(feature = "robot")]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use host_mock::Harness;
use runtime_scene::realize;
use runtime_shared::__serde_json::{self as serde_json, json};
use runtime_vocabulary::builders::{button, pressable, slider, text_area, text_input, toggle, view};
use runtime_vocabulary::robot::bridge::invoke_command;
use runtime_vocabulary::robot::{ElementState, Query, Robot, RobotError, StateValue};
use runtime_world::signal;

fn harness() -> Harness {
    let h = Harness::new();
    h.record_all();
    h
}

fn sink<T: 'static>() -> (Rc<RefCell<Vec<T>>>, impl Fn(T) + 'static) {
    let got = Rc::new(RefCell::new(Vec::new()));
    let g = got.clone();
    (got, move |v: T| g.borrow_mut().push(v))
}

fn state(robot: &Robot, test_id: &str) -> ElementState {
    let el = robot.find(Query::test_id(test_id)).unwrap_or_else(|| panic!("{test_id} registered"));
    robot.state(&el).expect("element live").unwrap_or_else(|| panic!("{test_id} reports state"))
}

fn ops(h: &Harness, prefix: &str) -> Vec<String> {
    h.ops().into_iter().filter(|l| l.starts_with(prefix)).collect()
}

/// Every robot action on a disabled control fails with `Disabled` and never
/// reaches the author — the robot used to call the raw callbacks, so all of
/// these went through.
#[test]
fn regression_robot_actions_refuse_a_disabled_control() {
    let robot = Robot::new();
    robot.reset();
    let h = harness();
    let (toggled, on_toggle) = sink::<bool>();
    let (slid, on_slide) = sink::<f32>();
    let (typed, on_type) = sink::<String>();
    let (area_typed, on_area) = sink::<String>();
    let presses = Rc::new(Cell::new(0));
    let clicks = Rc::new(Cell::new(0));
    let (p, c) = (presses.clone(), clicks.clone());
    let _realized = h.world.enter(|| {
        realize(
            &h.backend,
            &h.registry,
            view()
                .child(toggle().test_id("t").value(false).on_change(on_toggle).disabled(true).build())
                .child(slider().test_id("s").value(0.0).on_change(on_slide).disabled(true).build())
                .child(text_input().test_id("i").value("").on_change(on_type).disabled(true).build())
                .child(text_area().test_id("a").value("").on_change(on_area).disabled(true).build())
                .child(pressable(move || p.set(p.get() + 1)).test_id("p").disabled(true).build())
                .child(button().test_id("b").label("Go").on_press(move || c.set(c.get() + 1)).disabled(true).build())
                .build(),
        )
    });
    let find = |id: &str| robot.find(Query::test_id(id)).unwrap();

    assert_eq!(robot.set_toggle(&find("t"), true), Err(RobotError::Disabled("set_toggle")));
    assert_eq!(robot.set_slider(&find("s"), 1.0), Err(RobotError::Disabled("set_slider")));
    assert_eq!(robot.type_text(&find("i"), "hi"), Err(RobotError::Disabled("type_text")));
    assert_eq!(robot.type_text(&find("a"), "hi"), Err(RobotError::Disabled("type_text")));
    assert_eq!(robot.focus(&find("i")), Err(RobotError::Disabled("focus")));
    assert_eq!(robot.click(&find("i")), Err(RobotError::Disabled("click")));
    assert_eq!(robot.click(&find("a")), Err(RobotError::Disabled("click")));
    assert_eq!(robot.click(&find("p")), Err(RobotError::Disabled("click")));
    assert_eq!(robot.click(&find("b")), Err(RobotError::Disabled("click")));

    assert!(toggled.borrow().is_empty() && slid.borrow().is_empty());
    assert!(typed.borrow().is_empty() && area_typed.borrow().is_empty());
    assert_eq!((presses.get(), clicks.get()), (0, 0), "no press reached the author");
    for id in ["t", "s", "i", "a", "p", "b"] {
        assert_eq!(state(&robot, id).disabled, Some(true), "{id} reports disabled");
    }
    robot.reset();
}

/// The disabled state follows a live source, and the robot follows it: a
/// control that becomes enabled takes the action.
#[test]
fn a_control_enabled_later_takes_the_robot_action() {
    let robot = Robot::new();
    robot.reset();
    let h = harness();
    let (toggled, on_toggle) = sink::<bool>();
    let (disabled, _realized) = h.world.enter(|| {
        let disabled = signal(true);
        let realized = realize(
            &h.backend,
            &h.registry,
            toggle().test_id("t").value(false).on_change(on_toggle).disabled(move || disabled.get()).build(),
        );
        (disabled, realized)
    });
    let t = robot.find(Query::test_id("t")).unwrap();
    assert_eq!(robot.set_toggle(&t, true), Err(RobotError::Disabled("set_toggle")));

    h.world.enter(|| disabled.set(false));
    h.flush();
    assert_eq!(state(&robot, "t").disabled, Some(false));
    robot.set_toggle(&t, true).expect("an enabled toggle flips");
    assert_eq!(*toggled.borrow(), vec![true]);
    robot.reset();
}

/// State is what the control shows: an uncontrolled toggle shows what it
/// was flipped to (the native switch moves with the robot's flip), a
/// controlled one shows the author's value after each write-back.
#[test]
fn toggle_state_is_what_the_switch_shows() {
    let robot = Robot::new();
    robot.reset();
    let h = harness();
    let (checked, _realized) = h.world.enter(|| {
        let checked = signal(false);
        let realized = realize(
            &h.backend,
            &h.registry,
            view()
                .child(toggle().test_id("free").value(false).on_change(|_| {}).build())
                .child(toggle().test_id("bound").value(move || checked.get()).on_change(|_| {}).build())
                .build(),
        );
        (checked, realized)
    });
    assert_eq!(state(&robot, "free").checked, Some(false));

    h.clear_ops();
    robot.set_toggle(&robot.find(Query::test_id("free")).unwrap(), true).unwrap();
    assert_eq!(state(&robot, "free").checked, Some(true), "uncontrolled: the flip shows");
    assert_eq!(ops(&h, "update_toggle_value"), vec!["update_toggle_value n1 true"], "the switch moved");

    h.world.enter(|| checked.set(true));
    h.flush();
    assert_eq!(state(&robot, "bound").checked, Some(true), "controlled: the write-back shows");
    robot.reset();
}

/// `set_slider` goes through the slider's own change path: clamped to the
/// track, snapped to `step`, the thumb moved — the author sees what a drag
/// would give them, not the raw number the robot was handed.
#[test]
fn regression_set_slider_snaps_and_clamps_like_a_drag() {
    let robot = Robot::new();
    robot.reset();
    let h = harness();
    let (slid, on_slide) = sink::<f32>();
    let _realized = h.world.enter(|| {
        realize(
            &h.backend,
            &h.registry,
            slider().test_id("s").value(0.0).range(0.0, 10.0).step(0.5).on_change(on_slide).build(),
        )
    });
    let s = robot.find(Query::test_id("s")).unwrap();
    h.clear_ops();
    robot.set_slider(&s, 3.3).unwrap();
    robot.set_slider(&s, 42.0).unwrap();
    assert_eq!(*slid.borrow(), vec![3.5, 10.0], "snapped to the step, clamped to max");
    assert_eq!(state(&robot, "s").value, Some(StateValue::Number(10.0)));
    assert_eq!(ops(&h, "update_slider_value"), vec!["update_slider_value n0 3.5", "update_slider_value n0 10"]);
    robot.reset();
}

/// A text field reports its text and focus: typed text, a controlled
/// write-back, and the focus the field's notifier reports — passed on to
/// the author's `on_focus` too.
#[test]
fn text_input_state_reports_text_and_focus() {
    let robot = Robot::new();
    robot.reset();
    let h = harness();
    let (focus_seen, on_focus) = sink::<bool>();
    let (text, _realized) = h.world.enter(|| {
        let text = signal(String::from("start"));
        let realized = realize(
            &h.backend,
            &h.registry,
            view()
                .child(text_input().test_id("free").value("").on_change(|_| {}).on_focus(on_focus).build())
                .child(text_input().test_id("bound").value(move || text.get()).on_change(|_| {}).build())
                .child(text_area().test_id("area").value("").on_change(|_| {}).build())
                .build(),
        );
        (text, realized)
    });
    let free = robot.find(Query::test_id("free")).unwrap();
    h.clear_ops();
    robot.type_text(&free, "hello").unwrap();
    assert_eq!(state(&robot, "free").value, Some(StateValue::Text("hello".into())));
    assert_eq!(ops(&h, "update_text_input_value"), vec!["update_text_input_value n1 \"hello\""], "the field shows it");
    assert_eq!(state(&robot, "bound").value, Some(StateValue::Text("start".into())));
    h.world.enter(|| text.set("changed".into()));
    h.flush();
    assert_eq!(state(&robot, "bound").value, Some(StateValue::Text("changed".into())));

    // Focus: the field's own notifier (the mock fires it by hand, as a
    // native field would when it takes focus).
    assert_eq!(state(&robot, "free").focused, Some(false));
    let notifier = h.shared.focus_handlers.borrow()[0].1.clone();
    notifier(true);
    assert_eq!(state(&robot, "free").focused, Some(true));
    assert_eq!(*focus_seen.borrow(), vec![true], "the author's on_focus still hears it");

    // A text area now takes focus / blur too.
    let area = robot.find(Query::test_id("area")).unwrap();
    robot.focus(&area).expect("text_area focus");
    robot.blur(&area).expect("text_area blur");
    robot.type_text(&area, "lines").unwrap();
    assert_eq!(state(&robot, "area").value, Some(StateValue::Text("lines".into())));
    robot.reset();
}

/// LumiTask #2868 (CrewForge): `click` on an Autocomplete's field in a
/// Drawer answered "action 'click' not available on this element", while
/// the same field in a Dialog took it. A field registered no press, so the
/// click went to whatever ancestor took one: a dialog's surface had one, a
/// drawer's column had none. A click on a field focuses it, as a tap does,
/// wherever it sits, and an ancestor's press does not run.
#[test]
fn regression_click_on_a_text_field_focuses_it_with_or_without_a_pressable_ancestor() {
    let robot = Robot::new();
    robot.reset();
    let h = harness();
    let presses = Rc::new(Cell::new(0));
    let p = presses.clone();
    let _realized = h.world.enter(|| {
        realize(
            &h.backend,
            &h.registry,
            view()
                .child(view().child(text_input().test_id("bare").value("").on_change(|_| {}).build()).build())
                .child(view().child(text_area().test_id("area").value("").on_change(|_| {}).build()).build())
                .child(
                    pressable(move || p.set(p.get() + 1))
                        .child(text_input().test_id("in-pressable").value("").on_change(|_| {}).build())
                        .build(),
                )
                .build(),
        )
    });
    let find = |id: &str| robot.find(Query::test_id(id)).unwrap();
    host_mock::take_handle_log();

    robot.click(&find("bare")).expect("a field with nothing pressable above it takes a click");
    robot.click(&find("area")).expect("so does a text area");
    robot.click(&find("in-pressable")).expect("and a field inside a pressable");
    let focused: Vec<String> = host_mock::take_handle_log().into_iter().filter(|l| l.starts_with("focus ")).collect();
    assert_eq!(focused.len(), 3, "each click focused its field: {focused:?}");
    assert_eq!(presses.get(), 0, "the field took the press; the pressable around it did not run");
    robot.reset();
}

/// REGRESSION (`idealyst test --web`): a browser window without OS focus
/// moves `document.activeElement` on `element.focus()` but fires no `focus`
/// event, so `focused` — replayed from the field's notifier — stayed false
/// for a focused field. The toolkit's own answer
/// (`IntrospectionOps::is_focused`) wins over the notifier; the notifier is
/// the fallback where the backend can't tell. A text area (no notifier)
/// reports `focused` only from the toolkit.
#[test]
fn regression_focused_reads_the_toolkit_over_missed_focus_events() {
    let robot = Robot::new();
    robot.reset();
    let h = harness();
    let _realized = h.world.enter(|| {
        realize(
            &h.backend,
            &h.registry,
            view()
                .child(text_input().test_id("field").value("").on_change(|_| {}).build())
                .child(text_area().test_id("area").value("").on_change(|_| {}).build())
                .build(),
        )
    });
    let field = h.shared.focus_handlers.borrow()[0].0;
    // The view's other child.
    let area = *h.shared.parent.borrow().keys().find(|&&n| n != field).expect("the area is mounted under the view");
    // The toolkit can't tell: the notifier's last word.
    assert_eq!(state(&robot, "field").focused, Some(false));
    assert_eq!(state(&robot, "area").focused, None);
    // Focused with no event delivered: the toolkit's answer.
    h.shared.toolkit_focus.borrow_mut().insert(field, true);
    assert_eq!(state(&robot, "field").focused, Some(true));
    // It wins over a stale notifier the other way too.
    let notifier = h.shared.focus_handlers.borrow()[0].1.clone();
    notifier(true);
    h.shared.toolkit_focus.borrow_mut().insert(field, false);
    assert_eq!(state(&robot, "field").focused, Some(false));
    h.shared.toolkit_focus.borrow_mut().insert(area, true);
    assert_eq!(state(&robot, "area").focused, Some(true));
    robot.reset();
}

/// Over the bridge: `get_state`, and the same state on `find_element` and
/// in the snapshot. A stateless element's JSON is unchanged.
#[test]
fn bridge_reports_state_on_elements_and_through_get_state() {
    let robot = Robot::new();
    robot.reset();
    let h = harness();
    let _realized = h.world.enter(|| {
        realize(
            &h.backend,
            &h.registry,
            view()
                .test_id("root")
                .child(toggle().test_id("t").value(true).on_change(|_| {}).build())
                .build(),
        )
    });
    let found: serde_json::Value =
        serde_json::from_str(&invoke_command("find_element", &json!({"test_id": "t"})).unwrap()).unwrap();
    assert_eq!(found["state"], json!({"checked": true, "disabled": false}));
    let got: serde_json::Value = serde_json::from_str(
        &invoke_command("get_state", &json!({"element_id": found["id"]})).unwrap(),
    )
    .unwrap();
    assert_eq!(got, json!({"checked": true, "disabled": false}));

    let root: serde_json::Value =
        serde_json::from_str(&invoke_command("find_element", &json!({"test_id": "root"})).unwrap()).unwrap();
    assert!(root.get("state").is_none(), "a view has no state field: {root}");
    assert_eq!(
        invoke_command("get_state", &json!({"element_id": root["id"]})).unwrap(),
        "{}"
    );

    let snapshot: serde_json::Value =
        serde_json::from_str(&invoke_command("get_snapshot", &json!({})).unwrap()).unwrap();
    assert_eq!(snapshot[0]["children"][0]["state"]["checked"], json!(true));

    let disabled_err = {
        let _r2 = h.world.enter(|| {
            realize(
                &h.backend,
                &h.registry,
                toggle().test_id("off").value(false).on_change(|_| {}).disabled(true).build(),
            )
        });
        let off: serde_json::Value =
            serde_json::from_str(&invoke_command("find_element", &json!({"test_id": "off"})).unwrap()).unwrap();
        invoke_command("set_toggle", &json!({"element_id": off["id"], "value": true})).unwrap_err()
    };
    assert!(disabled_err.contains("disabled"), "{disabled_err}");
    robot.reset();
}

/// Visibility is what a user could see: hidden by the toolkit (a closed
/// portal, a navigated-away screen, an ancestor's `hidden`) or with an empty
/// box is not visible — before, a robot "visible" check meant "registered",
/// so a closed drawer's links passed it. On-screen is reported apart.
#[test]
fn regression_visibility_follows_the_toolkit_and_the_box() {
    use runtime_shared::primitives::portal::ViewportRect;
    use runtime_vocabulary::robot::Visibility;
    let robot = Robot::new();
    robot.reset();
    let h = harness();
    let _realized = h.world.enter(|| {
        realize(
            &h.backend,
            &h.registry,
            view()
                .test_id("root")
                .child(view().test_id("shown").build())
                .child(view().test_id("hidden").build())
                .child(view().test_id("empty").build())
                .child(view().test_id("offscreen").build())
                .build(),
        )
    });
    runtime_shared::viewport::set_viewport_size(runtime_shared::viewport::ViewportSize { width: 400.0, height: 300.0 });
    let rect = |x, y, w, h| ViewportRect { x, y, width: w, height: h };
    {
        let mut frames = h.shared.frames.borrow_mut();
        frames.insert(0, rect(0.0, 0.0, 400.0, 300.0));
        frames.insert(1, rect(10.0, 10.0, 50.0, 20.0));
        frames.insert(2, rect(10.0, 40.0, 50.0, 20.0));
        frames.insert(3, rect(10.0, 70.0, 0.0, 20.0));
        frames.insert(4, rect(10.0, 900.0, 50.0, 20.0));
    }
    h.shared.hidden.borrow_mut().insert(2);
    let vis = |id: &str| robot.visibility(&robot.find(Query::test_id(id)).unwrap()).unwrap();

    assert_eq!(vis("shown"), Visibility { visible: true, in_viewport: Some(true) });
    assert_eq!(vis("hidden"), Visibility { visible: false, in_viewport: Some(false) });
    assert_eq!(vis("empty").visible, false, "an empty box shows nothing");
    assert_eq!(vis("offscreen"), Visibility { visible: true, in_viewport: Some(false) });

    let json: serde_json::Value =
        serde_json::from_str(&invoke_command("find_element", &json!({"test_id": "hidden"})).unwrap()).unwrap();
    assert_eq!((json["visible"].clone(), json["in_viewport"].clone()), (json!(false), json!(false)));
    robot.reset();
}

/// With no toolkit answer and no layout (a headless host), an element is
/// visible: mounted is all that's known.
#[test]
fn unknown_visibility_does_not_hide_an_element() {
    use runtime_vocabulary::robot::Visibility;
    assert_eq!(Visibility::from_parts(None, None, None), Visibility { visible: true, in_viewport: None });
    assert_eq!(Visibility::from_parts(Some(false), None, None).visible, false);
}

/// A scroll view reports its offset, read from the native scroller.
#[test]
fn scroll_view_state_reports_its_offset() {
    use runtime_vocabulary::builders::scroll_view;
    let robot = Robot::new();
    robot.reset();
    let h = harness();
    let _realized = h.world.enter(|| {
        realize(&h.backend, &h.registry, scroll_view().test_id("list").child(view().build()).build())
    });
    assert_eq!(state(&robot, "list").scroll, Some((0.0, 0.0)));
    h.shared.scroll_offsets.borrow_mut().insert(0, (0.0, 240.0));
    assert_eq!(state(&robot, "list").scroll, Some((0.0, 240.0)));
    robot.reset();
}

/// An external driver's flag reaches the app on every platform: the web
/// boot sets it from a page global (a browser has no environment), and a
/// self-test that asks `is_test_driven` stands down. Before, the demo read
/// `std::env` — always unset in a browser, so its self-test ran under
/// `idealyst test --web` and changed the state the suite asserted on.
#[test]
fn regression_the_test_driver_flag_is_readable_without_an_environment() {
    use runtime_vocabulary::robot::{is_test_driven, set_test_driven};
    set_test_driven(true);
    assert!(is_test_driven());
    set_test_driven(false);
    assert_eq!(is_test_driven(), std::env::var_os("IDEALYST_TEST_DRIVER").is_some());
}

/// Regression: the `count_elements` verb read only `kind`, so a count by
/// `test_id` or `label` counted every element, and an unknown kind counted
/// everything too. It now uses the `find_all_elements` criteria.
#[test]
fn regression_count_elements_verb_honors_find_criteria() {
    let robot = Robot::new();
    robot.reset();
    let h = harness();
    let _realized = h.world.enter(|| {
        realize(
            &h.backend,
            &h.registry,
            view()
                .child(button().test_id("row").label("Go").on_press(|| {}).build())
                .child(button().test_id("row").label("Go").on_press(|| {}).build())
                .child(toggle().test_id("t").value(false).build())
                .build(),
        )
    });
    let count = |args| invoke_command("count_elements", &args);
    let listed = |args| -> usize {
        serde_json::from_str::<Vec<serde_json::Value>>(&invoke_command("find_all_elements", &args).unwrap())
            .unwrap()
            .len()
    };

    assert_eq!(count(json!({ "test_id": "row" })).unwrap(), "2");
    assert_eq!(count(json!({ "label": "Go" })).unwrap(), listed(json!({ "label": "Go" })).to_string());
    assert_eq!(count(json!({ "kind": "Toggle" })).unwrap(), "1");
    assert_eq!(count(json!({})).unwrap(), listed(json!({})).to_string());
    assert!(count(json!({ "kind": "Buton" })).is_err(), "an unknown kind is an error");
}

/// A sheet with `hovered` / `pressed` state variants, so an event-driven
/// backend (the mock: `handles_states_natively` is false) is handed a
/// state setter for the node.
fn stateful_sheet() -> Rc<runtime_shared::StyleSheet> {
    use runtime_shared::{Length, StyleRules, StyleSheet};
    let w = |px: f32| StyleRules { width: Some(Length::Px(px).into()), ..Default::default() };
    Rc::new(
        StyleSheet::new(move |_| w(10.0))
            .variant("__state_hovered", "on", move |_| w(20.0))
            .variant("__state_pressed", "on", move |_| w(30.0)),
    )
}

/// The robot could not see hover or press at all, so no E2E test could
/// check that a backend drives `state hovered` / `state pressed` — the
/// Windows backend shipped with neither and nothing noticed. Element state
/// now reports what the node's style state machine holds, as the backend
/// flips it; a node whose sheet has no state variants reports none (a
/// static sheet attached after a stateful one must not inherit its cell).
#[test]
fn regression_element_state_reports_hover_and_press() {
    use runtime_shared::{StateBits, StyleRules};
    let robot = Robot::new();
    robot.reset();
    let h = harness();
    let plain = Rc::new(runtime_shared::StyleSheet::new(|_| StyleRules::default()));
    let _realized = h.world.enter(|| {
        realize(
            &h.backend,
            &h.registry,
            view()
                .child(pressable(|| {}).test_id("p").style(stateful_sheet()).build())
                .child(button().test_id("b").label("Go").on_press(|| {}).style(stateful_sheet()).build())
                .child(view().test_id("plain").style(plain).build())
                .build(),
        )
    });
    let flags = |id: &str| {
        let s = state(&robot, id);
        (s.hovered, s.pressed)
    };
    assert_eq!(flags("p"), (Some(false), Some(false)));
    assert_eq!(flags("b"), (Some(false), Some(false)));
    let plain_state = robot.state(&robot.find(Query::test_id("plain")).unwrap()).unwrap();
    assert!(plain_state.is_none_or(|s| s.hovered.is_none()), "no state variants, nothing to report");

    // The backend flips bits the way native input would.
    let setters: Vec<_> = (0..2).map(|i| h.state_setter(i)).collect();
    h.world.enter(|| setters[0](StateBits::HOVERED, true));
    assert_eq!(flags("p"), (Some(true), Some(false)));
    assert_eq!(flags("b"), (Some(false), Some(false)), "only the hovered node");
    h.world.enter(|| setters[0](StateBits::PRESSED, true));
    assert_eq!(flags("p"), (Some(true), Some(true)));
    h.world.enter(|| setters[0](StateBits::PRESSED, false));
    h.world.enter(|| setters[0](StateBits::HOVERED, false));
    assert_eq!(flags("p"), (Some(false), Some(false)));
    h.world.enter(|| setters[1](StateBits::PRESSED, true));
    assert_eq!(flags("b"), (Some(false), Some(true)));

    // And on the wire.
    let el = robot.find(Query::test_id("b")).unwrap();
    let json = invoke_command("get_state", &json!({ "element_id": el.id.0 })).unwrap();
    assert!(json.contains("\"pressed\":true") && json.contains("\"hovered\":false"), "{json}");
}

/// A login form: a `text` caption "Email", the field it labels (its
/// placeholder is its label, so the robot reports "Email" for it too), and
/// a second "Email" field outside the dialog.
fn login_form(h: &Harness) -> runtime_scene::Realized<<host_mock::HostMock as runtime_scene::Host>::Node> {
    use runtime_vocabulary::builders::text;
    h.world.enter(|| {
        realize(
            &h.backend,
            &h.registry,
            view()
                .child(
                    view()
                        .test_id("dialog")
                        .child(text().content("Email").build())
                        .child(text_input().test_id("dialog-email").placeholder("Email").build())
                        .build(),
                )
                .child(text_input().test_id("footer-email").placeholder("Email").build())
                .build(),
        )
    })
}

fn listed_ids(args: serde_json::Value) -> Vec<Option<String>> {
    serde_json::from_str::<Vec<serde_json::Value>>(&invoke_command("find_all_elements", &args).unwrap())
        .unwrap()
        .into_iter()
        .map(|el| el["test_id"].as_str().map(str::to_string))
        .collect()
}

/// Regression (CrewForge E2E report): `find_all_elements {kind: "TextInput",
/// label: "Email"}` read only the first field present (`label`) and ignored
/// `kind`, so it returned the "Email" caption text along with the field.
/// Every field given now has to match.
#[test]
fn regression_find_all_elements_ignored_kind_when_label_given() {
    let robot = Robot::new();
    robot.reset();
    let h = harness();
    let _realized = login_form(&h);

    let fields = json!({ "kind": "TextInput", "label": "Email" });
    assert_eq!(
        listed_ids(fields.clone()),
        vec![Some("dialog-email".to_string()), Some("footer-email".to_string())],
        "only the fields, not the caption"
    );
    assert_eq!(invoke_command("count_elements", &fields).unwrap(), "2");
    let first: serde_json::Value =
        serde_json::from_str(&invoke_command("find_element", &json!({ "kind": "Text", "label": "Email" })).unwrap())
            .unwrap();
    assert_eq!(first["kind"], "Text", "find_element ANDs too");

    // test_id AND kind: a test id on the wrong kind matches nothing.
    assert_eq!(invoke_command("count_elements", &json!({ "test_id": "dialog-email", "kind": "Button" })).unwrap(), "0");
    // Several substrings must all appear.
    assert_eq!(invoke_command("count_elements", &json!({ "label_contains": ["Em", "ail"], "kind": "Text" })).unwrap(), "1");
    assert!(invoke_command("count_elements", &json!({ "label_contains": 3 })).is_err());
}

/// `within` scopes a query to a container's descendants — by element id or
/// by a nested query (with its own `nth`) — in the same single call.
#[test]
fn find_within_a_container_by_id_or_query() {
    let robot = Robot::new();
    robot.reset();
    let h = harness();
    let _realized = login_form(&h);

    let in_dialog = json!({ "kind": "TextInput", "label": "Email", "within": { "test_id": "dialog" } });
    assert_eq!(listed_ids(in_dialog.clone()), vec![Some("dialog-email".to_string())]);
    assert_eq!(invoke_command("count_elements", &in_dialog).unwrap(), "1");

    let dialog = robot.find(Query::test_id("dialog")).unwrap();
    assert_eq!(
        listed_ids(json!({ "kind": "TextInput", "within": dialog.id.0 })),
        vec![Some("dialog-email".to_string())]
    );
    // The container itself is not a match.
    assert_eq!(invoke_command("count_elements", &json!({ "test_id": "dialog", "within": dialog.id.0 })).unwrap(), "0");
    // A nested `nth` picks one container: the second View (document order)
    // is the dialog, whose subtree holds one field.
    assert_eq!(
        invoke_command("count_elements", &json!({ "kind": "TextInput", "within": { "kind": "View", "nth": 1 } })).unwrap(),
        "1"
    );
    // No container matched: nothing inside it either.
    assert_eq!(invoke_command("count_elements", &json!({ "within": { "test_id": "nope" } })).unwrap(), "0");
    assert!(invoke_command("count_elements", &json!({ "within": "dialog" })).is_err());

    // The Rust surface composes the same way.
    let q = Query::kind(runtime_vocabulary::robot::ElementKind::TextInput)
        .and(Query::label("Email"))
        .within(Query::test_id("dialog"));
    let found = robot.find_all(q);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].test_id.as_deref(), Some("dialog-email"));
}
