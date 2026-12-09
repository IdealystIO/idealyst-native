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
