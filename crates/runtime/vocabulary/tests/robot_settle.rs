//! #3291 (CrewForge): robot actions wait until the app has settled.
//!
//! A screen draws first and fills in its data a moment later, so a tap
//! aimed where a control was landed on whatever slid into that spot
//! (`accounting.rs::sheet_options_group_and_export_on_a_phone` opened a
//! row's drawer instead of "Sheet options"). A settling action now waits in
//! the app until no named work, request or finite animation is pending and
//! its element has held still between two looks, then taps where the
//! element rests.
//!
//! host-mock stands in for the toolkit: `frames` lays elements out and
//! `native_input` receives the injected steps. Its scheduler queues timers
//! until `pump_timers`, so each pump is one look. Own binary: the scheduler
//! slot is process-wide.
#![cfg(feature = "robot")]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use host_mock::pump::{install_scheduler, pump_timers};
use host_mock::Harness;
use runtime_scene::realize;
use runtime_shared::__serde_json::{json, Value};
use runtime_shared::animation::{tick_for_test, AnimatedValue, TweenTo};
use runtime_shared::primitives::portal::ViewportRect;
use runtime_vocabulary::builders::{pressable, view};
use runtime_vocabulary::caps::PointerStep;
use runtime_vocabulary::robot::bridge::{invoke_command, invoke_command_with_reply};
use runtime_vocabulary::robot::{busy, Query, Robot, NOT_SETTLED};

fn rect(x: f32, y: f32, width: f32, height: f32) -> ViewportRect {
    ViewportRect { x, y, width, height }
}

/// `busy` guards and requests in flight are process-wide: one test at a time.
static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

struct Fixture {
    _serial: std::sync::MutexGuard<'static, ()>,
    h: Harness,
    _realized: runtime_scene::Realized<host_mock::Node>,
    presses: Rc<Cell<u32>>,
    taps: Rc<RefCell<Vec<PointerStep>>>,
    go: u32,
}

/// A 400×300 window with a pressable `go` (node 1) at (20, 20, 100×40),
/// whose taps are recorded.
fn fixture() -> Fixture {
    let serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    install_scheduler();
    // What a robot build's boot does (`install_driver_env`).
    test_net::track_in_flight();
    let robot = Robot::new();
    robot.reset();
    let h = Harness::new();
    let presses = Rc::new(Cell::new(0));
    let p = presses.clone();
    let realized = h.world.enter(|| {
        realize(
            &h.backend,
            &h.registry,
            view().child(pressable(move || p.set(p.get() + 1)).test_id("go").build()).build(),
        )
    });
    runtime_shared::viewport::set_viewport_size(runtime_shared::viewport::ViewportSize { width: 400.0, height: 300.0 });
    h.shared.frames.borrow_mut().insert(1, rect(20.0, 20.0, 100.0, 40.0));
    let taps: Rc<RefCell<Vec<PointerStep>>> = Rc::default();
    let sink = taps.clone();
    *h.shared.native_input.borrow_mut() = Some(Rc::new(move |steps: &[PointerStep]| {
        sink.borrow_mut().extend_from_slice(steps);
        Ok(())
    }));
    let go = robot.find(Query::test_id("go")).expect("go registered").id.0;
    Fixture { _serial: serial, h, _realized: realized, presses, taps, go }
}

type Answer = Rc<RefCell<Option<Result<String, String>>>>;

fn send(cmd: &str, args: Value) -> Answer {
    let got: Answer = Rc::default();
    let sink = got.clone();
    invoke_command_with_reply(cmd, &args, move |r| *sink.borrow_mut() = Some(r));
    got
}

/// Pump `n` looks; the answer, if one came.
fn pump(got: &Answer, n: usize) -> Option<Result<String, String>> {
    for _ in 0..n {
        if got.borrow().is_some() {
            break;
        }
        pump_timers();
    }
    got.borrow_mut().take()
}

#[test]
fn regression_a_tap_waits_for_named_work_then_taps_where_the_element_rests() {
    let f = fixture();
    let mut load = Some(busy("sheet-period-load"));
    let got = send("tap_native", json!({ "element_id": f.go }));
    assert_eq!(pump(&got, 10), None, "the period is still loading: no answer");
    assert!(f.taps.borrow().is_empty(), "and no tap");

    // The data lands and pushes the toolbar down; the tap goes where it
    // rests, not where it was.
    f.h.shared.frames.borrow_mut().insert(1, rect(20.0, 120.0, 100.0, 40.0));
    drop(load.take());
    let answer = pump(&got, 10).expect("answered once settled");
    assert_eq!(answer.as_deref(), Ok("{\"mechanism\":\"native\"}"));
    let taps = f.taps.borrow();
    assert_eq!((taps[0].x, taps[0].y), (70.0, 140.0), "tapped at the settled center");
}

#[test]
fn regression_a_tap_waits_while_its_element_is_still_moving() {
    let f = fixture();
    let got = send("tap_native", json!({ "element_id": f.go }));
    // The target keeps moving between layout passes.
    for y in [30.0, 40.0, 50.0, 60.0] {
        f.h.shared.frames.borrow_mut().insert(1, rect(20.0, y, 100.0, 40.0));
        pump_timers();
    }
    assert!(got.borrow().is_none(), "moving: no answer");
    let answer = pump(&got, 3).expect("held still for a look: answered");
    assert!(answer.is_ok(), "{answer:?}");
    assert_eq!(f.taps.borrow()[0].y, 80.0, "tapped where it stopped");
}

#[test]
fn regression_an_unsettled_app_answers_not_settled_naming_what_is_pending() {
    let f = fixture();
    let _load = busy("sheet-period-load");
    let _rows = busy("rows");
    let _rows2 = busy("rows");
    let _request = test_net::begin("get", "http://h/api/period");
    let got = send("tap_native", json!({ "element_id": f.go, "timeout_ms": 100 }));
    let err = pump(&got, 50).expect("answered when the wait ran out").unwrap_err();
    assert!(err.starts_with(NOT_SETTLED), "{err}");
    assert!(err.contains("`sheet-period-load`"), "{err}");
    assert!(err.contains("`rows` ×2"), "{err}");
    assert!(err.contains("GET http://h/api/period"), "{err}");
    assert!(f.taps.borrow().is_empty(), "not tapped: a client may send it again");
    assert_eq!(f.presses.get(), 0);
}

#[test]
fn a_request_in_flight_and_a_finite_animation_hold_the_wait_but_a_forever_loop_does_not() {
    let f = fixture();
    let request = test_net::begin("GET", "http://h/api/rows");
    let got = send("wait_settled", json!({}));
    assert_eq!(pump(&got, 5), None, "a request in flight");
    drop(request);
    assert!(pump(&got, 5).expect("settled").is_ok());

    let fade = AnimatedValue::new(0.0_f32);
    fade.animate(TweenTo::new(1.0, std::time::Duration::from_millis(48)).linear());
    let spin = AnimatedValue::new(0.0_f32);
    spin.animate(runtime_shared::animation::LoopFactory::new(
        TweenTo::new(1.0, std::time::Duration::from_millis(200)).linear(),
        runtime_shared::animation::Repeat::Forever,
    ));
    let got = send("click", json!({ "element_id": f.go }));
    assert_eq!(pump(&got, 5), None, "a fade is running");
    for _ in 0..6 {
        tick_for_test(std::time::Duration::from_millis(16));
    }
    assert!(!fade.is_animating() && spin.is_animating());
    assert_eq!(pump(&got, 5).expect("the fade landed; the spinner doesn't count"), Ok("\"ok\"".into()));
    assert_eq!(f.presses.get(), 1);
}

#[test]
fn wait_settled_by_id_waits_for_those_alone_and_background_work_stays_out_of_everything() {
    let _f = fixture();
    let poll = busy("live-presence").background();
    let mut sheet = Some(busy("sheet"));

    // By name: only `live-presence`, though `sheet` is pending.
    let got = send("wait_settled", json!({ "ids": ["live-presence"] }));
    assert_eq!(pump(&got, 5), None, "its round is running");
    drop(poll);
    let answer = pump(&got, 5).expect("named work done").expect("settled");
    assert!(answer.starts_with("{\"waited_ms\":"), "{answer}");

    // Everything: the foreground `sheet` holds it; a background guard
    // started meanwhile does not.
    let got = send("wait_settled", json!({}));
    let _next_round = busy("live-presence").background();
    assert_eq!(pump(&got, 5), None);
    drop(sheet.take());
    assert!(pump(&got, 5).expect("settled").is_ok());
}

#[test]
fn wait_false_acts_at_once_and_in_process_wait_settled_looks_once() {
    let f = fixture();
    let load = busy("load");
    let got = send("click", json!({ "element_id": f.go, "wait": false }));
    assert_eq!(got.borrow_mut().take(), Some(Ok("\"ok\"".into())), "answered in the same call");
    assert_eq!(f.presses.get(), 1);

    let err = invoke_command("wait_settled", &json!({ "ids": ["load"] })).unwrap_err();
    assert!(err.starts_with(NOT_SETTLED) && err.contains("`load`"), "{err}");
    drop(load);
    assert_eq!(invoke_command("wait_settled", &json!({ "ids": ["load"] })).as_deref(), Ok("{\"waited_ms\":0}"));
    assert!(invoke_command("wait_settled", &json!({ "ids": "load" })).unwrap_err().contains("array"));
}

#[test]
fn duplicate_components_wait_independently_for_anonymous_children_and_requests() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    install_scheduler();
    test_net::track_in_flight();
    Robot::new().reset();
    let h = Harness::new();
    let mut guard = None;
    let mut request = None;
    let _tree = h.world.enter(|| {
        let first = runtime_scene::component_scope(|| {
            let nested = runtime_scene::component_scope(|| {
                guard = Some(runtime_vocabulary::robot::busy_owned());
                view().build()
            });
            view().test_id(String::from("row")).child(nested).build()
        });
        let second = runtime_scene::component_scope(|| {
            request = Some(test_net::begin("GET", "/row"));
            view().test_id("row").build()
        });
        realize(&h.backend, &h.registry, view().child(first).child(second).build())
    });
    let ambiguous = send("wait_settled", json!({"selector":{"test_id":"row"}}));
    let error = ambiguous.borrow_mut().take().expect("ambiguity fails immediately").unwrap_err();
    assert!(error.contains("within") && error.contains("nth"));
    let wait = |n: usize| invoke_command("wait_settled", &json!({"selector":{"test_id":"row","nth":n}}));
    assert!(wait(0).is_err());
    assert!(wait(1).is_err());
    drop(guard);
    assert!(wait(0).is_ok());
    assert!(wait(1).is_err());
    drop(request);
    assert!(wait(1).is_ok());
}

#[test]
fn style_transition_holds_global_and_scoped_waits_until_two_quiet_looks() {
    let f = fixture();
    f.h.shared.style_transitions.borrow_mut().insert(1);
    assert!(invoke_command("wait_settled", &json!({})).unwrap_err().contains("style transition"));
    let answer = send("wait_settled", json!({"selector":{"test_id":"go"}}));
    assert!(pump(&answer, 2).is_none());
    f.h.shared.style_transitions.borrow_mut().clear();
    assert!(pump(&answer, 1).is_none());
    assert!(pump(&answer, 1).unwrap().is_ok());
}

#[test]
fn a_prebuilt_child_used_as_the_root_keeps_the_containers_work() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    Robot::new().reset();
    let h = Harness::new();
    let mut hold = None;
    let _tree = h.world.enter(|| {
        let child = runtime_scene::component_scope(|| view().build());
        let container = runtime_scene::component_scope(|| {
            hold = Some(runtime_vocabulary::robot::busy_owned());
            runtime_vocabulary::robot::with_test_id(child, "table")
        });
        realize(&h.backend, &h.registry, container)
    });
    let wait = || invoke_command("wait_settled", &json!({"selector":{"test_id":"table"}}));
    assert!(wait().unwrap_err().contains("component operations"));
    drop(hold);
    assert!(wait().is_ok());
}

#[test]
fn subtree_wait_rechecks_a_moving_child_and_a_recycled_root() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    install_scheduler();
    Robot::new().reset();
    let h = Harness::new();
    let mount = || h.world.enter(|| {
        realize(&h.backend, &h.registry, view().test_id("form").child(view().build()).build())
    });
    let tree = mount();
    h.shared.frames.borrow_mut().insert(1, rect(0.0, 0.0, 30.0, 40.0));
    let answer = send("wait_settled", json!({"selector":{"test_id":"form"}}));
    h.shared.frames.borrow_mut().insert(1, rect(10.0, 0.0, 30.0, 40.0));
    assert!(pump(&answer, 1).is_none());
    drop(tree);
    let _replacement = mount();
    h.shared.frames.borrow_mut().insert(3, rect(10.0, 0.0, 30.0, 40.0));
    assert!(pump(&answer, 1).is_none(), "a replacement needs its own pair of looks");
    assert!(pump(&answer, 1).unwrap().is_ok());
}

/// #3626 (CrewForge): a debounced save is pending work. A test that
/// claims opening a rule saved nothing had to watch a fixed 2 s window,
/// because timers never count. A `Debounce` holds a busy guard from each
/// trigger until its action has run or it is cancelled, so a settle wait
/// covers it and "nothing was saved" is a settle plus one read.
#[test]
fn regression_a_pending_debounce_holds_the_wait_until_it_runs_or_is_cancelled() {
    use runtime_vocabulary::debounce::Debounce;
    let _f = fixture();
    let saves = Rc::new(Cell::new(0));
    let s = saves.clone();
    let save = Debounce::new(900, move || s.set(s.get() + 1)).named("rule-autosave");

    // Twenty edits are one save, pending under its name meanwhile.
    save.trigger();
    save.trigger();
    assert!(save.is_pending());
    let err = invoke_command("wait_settled", &json!({})).unwrap_err();
    assert!(err.starts_with(NOT_SETTLED) && err.contains("`rule-autosave`") && !err.contains("×2"), "{err}");
    let got = send("wait_settled", json!({ "ids": ["rule-autosave"] }));
    assert!(pump(&got, 5).expect("the save ran").is_ok());
    assert_eq!(saves.get(), 1, "one save for two triggers");
    assert!(!save.is_pending());
    assert!(invoke_command("wait_settled", &json!({})).is_ok(), "settled once it ran");

    // Cancelled, or dropped with its screen: nothing to wait for, and the
    // action never runs.
    save.trigger();
    save.cancel();
    assert!(invoke_command("wait_settled", &json!({})).is_ok());
    let dropped = Debounce::new(900, {
        let s = saves.clone();
        move || s.set(s.get() + 1)
    });
    dropped.trigger();
    let err = invoke_command("wait_settled", &json!({})).unwrap_err();
    assert!(err.contains("component work"), "an unnamed debounce is anonymous work: {err}");
    drop(dropped);
    assert!(invoke_command("wait_settled", &json!({})).is_ok());
    pump_timers();
    assert_eq!(saves.get(), 1, "neither ran");

    // A background debounce stays out of everything; a wait that names it
    // still waits.
    let poll = Debounce::new(900, || {}).named("presence-poll").background();
    poll.trigger();
    assert!(invoke_command("wait_settled", &json!({})).is_ok());
    assert!(invoke_command("wait_settled", &json!({ "ids": ["presence-poll"] })).is_err());
    poll.cancel();
}

/// Fails under `--features remote-loopback` without the fix: the bridged
/// engine has no `collector_id`, which component ownership was built on, so
/// a component's own work never held its subtree's wait.
#[test]
fn regression_a_component_owns_its_work_on_the_bridged_engine_3972() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    Robot::new().reset();
    let h = Harness::new();
    let mut hold = None;
    let _tree = h.world.enter(|| {
        let component = runtime_scene::component_scope(|| {
            hold = Some(runtime_vocabulary::robot::busy_owned());
            view().test_id("owned").build()
        });
        realize(&h.backend, &h.registry, component)
    });
    let wait = || invoke_command("wait_settled", &json!({"selector":{"test_id":"owned"}}));
    assert!(wait().unwrap_err().contains("component operations"));
    drop(hold);
    assert!(wait().is_ok());
}
