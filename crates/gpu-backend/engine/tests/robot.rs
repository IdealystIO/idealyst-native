//! The Robot reaches a GPU app through the shared bridge: the verb the
//! socket (or relay) delivers goes to `runtime_shared`'s
//! `invoke_command`, which `newcore::start` points at the vocabulary
//! registry its realize fills.
//!
//! Without that, the bridge answered from the shared substrate's own
//! registry, which nothing on this backend fills: `find_element` found
//! nothing and `click` could not reach a pressable, so `idealyst dev
//! --gpu` showed in `list_apps` and could not be driven.
//!
//! Needs a wgpu adapter for the headless mount; skips without one.
//! Run with: `cargo test -p render-wgpu --features headless,robot`

#![cfg(all(feature = "headless", feature = "robot"))]

use std::cell::Cell;
use std::rc::Rc;

use runtime_shared::robot::bridge::invoke_command;
use serde_json::{json, Value};

#[test]
fn regression_robot_drives_a_gpu_app_through_the_shared_bridge() {
    let shot = match render_wgpu::headless::Screenshotter::new(200, 120) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("[robot test] skipping — no usable wgpu adapter: {e}");
            return;
        }
    };
    let presses = Rc::new(Cell::new(0));
    let p = presses.clone();
    let _app = render_wgpu::newcore::start(shot.backend(), |_| {}, move || {
        runtime_vocabulary::view()
            .child(runtime_vocabulary::pressable(move || p.set(p.get() + 1)).test_id("go").build())
            .build()
    });

    let found: Value =
        serde_json::from_str(&invoke_command("find_element", &json!({"test_id": "go"})).unwrap()).unwrap();
    assert!(found["id"].is_number(), "the bridge sees the mounted pressable: {found}");

    invoke_command("click", &json!({"element_id": found["id"]})).unwrap();
    assert_eq!(presses.get(), 1, "a Robot click reaches the author's handler");
}

/// Bug (#940): `find_element` reported `focused: false` for a GPU text
/// input, even right after the Robot's own `focus`. The backend had no
/// text-input handle (so `focus` did nothing) and no `is_focused` answer.
#[test]
fn regression_robot_focus_on_a_gpu_text_input_reads_back_focused() {
    let shot = match render_wgpu::headless::Screenshotter::new(200, 120) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("[robot test] skipping — no usable wgpu adapter: {e}");
            return;
        }
    };
    let _app = render_wgpu::newcore::start(shot.backend(), |_| {}, || {
        runtime_vocabulary::view().child(runtime_vocabulary::text_input().test_id("field").build()).build()
    });
    let find = || -> Value {
        serde_json::from_str(&invoke_command("find_element", &json!({"test_id": "field"})).unwrap()).unwrap()
    };
    let field = find();
    assert_eq!(field["state"]["focused"], json!(false), "not focused before: {field}");
    invoke_command("focus", &json!({"element_id": field["id"]})).unwrap();
    let field = find();
    assert_eq!(field["state"]["focused"], json!(true), "the Robot's focus reads back: {field}");
}

/// Bug (#940): `tap_native` on a GPU app answered "this backend has no
/// native input", so E2E could not touch a GPU app on the phone shells.
/// The backend now queues the Robot's pointer steps and the host replays
/// them through its own `pointer_*` entry points on the next frame.
#[test]
fn regression_robot_native_tap_reaches_a_gpu_pressable() {
    use runtime_shared::{Length, StyleRules, Tokenized};
    let mut shot = match render_wgpu::headless::Screenshotter::new(200, 120) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("[robot test] skipping — no usable wgpu adapter: {e}");
            return;
        }
    };
    let presses = Rc::new(Cell::new(0));
    let p = presses.clone();
    let _app = render_wgpu::newcore::start(shot.backend(), |_| {}, move || {
        let px = |v| Some(Tokenized::Literal(Length::Px(v)));
        runtime_vocabulary::view()
            .child(
                runtime_vocabulary::pressable(move || p.set(p.get() + 1))
                    .test_id("go")
                    .style(StyleRules { width: px(80.0), height: px(40.0), ..Default::default() })
                    .build(),
            )
            .build()
    });
    // Lay the tree out so the element has a frame to tap.
    let _ = shot.capture_rgba();
    let found: Value =
        serde_json::from_str(&invoke_command("find_element", &json!({"test_id": "go"})).unwrap()).unwrap();
    let how: Value =
        serde_json::from_str(&invoke_command("tap_native", &json!({"element_id": found["id"]})).unwrap()).unwrap();
    assert_eq!(how["mechanism"], json!("native"), "{how}");
    shot.tick();
    assert_eq!(presses.get(), 1, "the synthesized press and release reach the handler");
}

/// A native tap on a text input focuses it, as a finger does.
#[test]
fn robot_native_tap_focuses_a_gpu_text_input() {
    use runtime_shared::{Length, StyleRules, Tokenized};
    let mut shot = match render_wgpu::headless::Screenshotter::new(200, 120) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("[robot test] skipping — no usable wgpu adapter: {e}");
            return;
        }
    };
    let _app = render_wgpu::newcore::start(shot.backend(), |_| {}, || {
        let px = |v| Some(Tokenized::Literal(Length::Px(v)));
        runtime_vocabulary::view()
            .child(
                runtime_vocabulary::text_input()
                    .test_id("field")
                    .style(StyleRules { width: px(160.0), height: px(30.0), ..Default::default() })
                    .build(),
            )
            .build()
    });
    let _ = shot.capture_rgba();
    let find = || -> Value {
        serde_json::from_str(&invoke_command("find_element", &json!({"test_id": "field"})).unwrap()).unwrap()
    };
    invoke_command("tap_native", &json!({"element_id": find()["id"]})).unwrap();
    shot.tick();
    assert_eq!(find()["state"]["focused"], json!(true), "{}", find());
}
