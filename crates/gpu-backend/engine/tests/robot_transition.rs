#![cfg(all(feature = "headless", feature = "robot"))]

use render_wgpu::headless::Screenshotter;
use runtime_shared::{Color, Easing, StyleRules, Tokenized, Transition};
use runtime_vocabulary::{caps::StyleOps, robot::bridge::invoke_command};
use std::rc::Rc;

fn style(color: &str) -> StyleRules {
    StyleRules {
        background: Some(Tokenized::Literal(Color(color.into()))),
        background_transition: Some(Transition::new(30000, Easing::Linear)),
        ..Default::default()
    }
}

#[test]
fn headless_color_transition_holds_robot_settle() {
    let shot = Screenshotter::new(100, 100).expect("headless GPU adapter");
    let backend = shot.backend();
    let _app = render_wgpu::newcore::start(
        backend.clone(),
        |_| {},
        || {
            runtime_vocabulary::view()
                .test_id("tile")
                .style(style("#000000"))
                .build()
        },
    );
    let root = backend.borrow().root().unwrap();
    let args = runtime_shared::__serde_json::json!({"selector":{"test_id":"tile"}});
    assert!(invoke_command("wait_settled", &args).is_ok());
    backend.borrow_mut().apply_style(&root, &Rc::new(style("#ffffff")));
    assert!(invoke_command("wait_settled", &args)
        .unwrap_err()
        .contains("style transition"));
}
