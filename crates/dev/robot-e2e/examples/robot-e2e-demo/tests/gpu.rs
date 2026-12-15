//! Run with `idealyst test --gpu --test gpu --workers 3` in this project.
//! Only connect to an explicit runner bridge. A bare cargo test must never
//! discover and drive another running app.
use robot_test::{json, App, Input};

fn check(f: impl FnOnce(&mut App)) {
    let Ok(addr) = std::env::var("IDEALYST_ROBOT_BRIDGE") else {
        return;
    };
    let mut app = App::connect(addr.parse().unwrap()).unwrap();
    f(&mut app);
}

#[test]
fn gpu_matrix_sets_logical_dimensions_and_pointer_before_mount() {
    check(|app| {
        let class = app.device_class();
        let expected = std::env::var("IDEALYST_TEST_VIEWPORT").unwrap();
        assert_eq!(format!("{}x{}", class.width, class.height), expected);
        app.set_viewport(640., 480.);
        assert_eq!(app.viewport().width, 640.);
        if class.input == Some(Input::Touch) {
            app.set_orientation(robot_test::Orientation::Portrait);
            assert_eq!(app.viewport().width, 480.);
        }
        app.set_viewport(class.width as f64, class.height as f64);
        match std::env::var("IDEALYST_TEST_CLASS").as_deref() {
            Ok("phone" | "tablet") => assert_eq!(class.input, Some(Input::Touch)),
            Ok("desktop") => assert_eq!(class.input, Some(Input::Pointer)),
            _ => {}
        }
    });
}

#[test]
fn gpu_input_reaches_the_mounted_app() {
    check(|app| {
        app.call_function("demo.set_count", json!({"value":0}));
        app.test_id("inc").tap_native();
        app.signal("count").assert_eq(1);
    });
}

#[test]
fn gpu_clock_advances_and_clears() {
    check(|app| {
        app.call_function("clock.set", json!({"epoch_ms":123456,"frozen":true}));
        app.clock().advance_ms(100);
        assert_eq!(app.clock().now_epoch_ms(), 123556);
        app.clock().clear();
    });
}

#[test]
fn gpu_net_rules_install_and_remove() {
    check(|app| {
        let rule = app.net().hold("/gpu-check");
        assert!(app.net().held().is_empty());
        app.net().remove(rule);
    });
}

#[test]
fn gpu_picker_accepts_fixture_bytes() {
    check(|app| {
        app.file_picker()
            .queue_bytes("demo.txt", "text/plain", b"hello");
        assert!(app.file_picker().requests().is_empty());
        app.file_picker().clear();
    });
}

#[test]
fn gpu_timer_and_async_task_complete() {
    check(|app| {
        assert_eq!(
            app.call_function("demo.set_count_later", json!({"value":9,"delay_ms":50})),
            json!(9)
        );
        app.signal("count").assert_eq(9);
    });
}

#[test]
fn screenshot_has_the_live_viewport_and_png_signature() {
    check(|app| {
        let size = app.device_class();
        let shot = app.call("screenshot", json!({}));
        assert_eq!(shot["width"], size.width);
        assert_eq!(shot["height"], size.height);
        assert!(shot["png_base64"]
            .as_str()
            .unwrap()
            .starts_with("iVBORw0KGgo"));
    });
}

#[test]
fn gpu_load_url_routes_the_live_app() {
    check(|app| {
        app.load_url("/projects/7/schedule?asset_tag=42");
        app.test_id("nav-schedule").assert_visible();
        app.assert_query("asset_tag", "42");
        app.load_url("/");
        app.test_id("nav-home").assert_visible();
    });
}
