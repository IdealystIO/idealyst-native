//! A window with a text input and a text area, for trying text editing
//! and selection on the GPU host by hand or through the Robot.
//!
//! `cargo run -p host-winit --features robot --example text_editing`
//!
//! The Robot bridge starts on the main loop and registers the app, so
//! `list_apps` finds it as `text-editing`; drive it with `click`, `drag`,
//! `type_text` and `key` (`ControlOrMeta+a`, `Alt+Backspace`, …). The line
//! under the fields echoes both values, and Cmd/Ctrl+Enter in the text area
//! counts a "send" (the area's `on_key_down` claims it).

use std::rc::Rc;

use host_winit::DeviceProfile;
use render_wgpu::NativeSkin;
use runtime_shared::primitives::key::KeyOutcome;
use runtime_shared::{Color, ColorScheme, Length, Platform, StyleRules, Tokenized};
use runtime_vocabulary::{text, text_area, text_input, view};
use runtime_world::signal;

fn field_style() -> StyleRules {
    StyleRules {
        width: Some(Tokenized::Literal(Length::Px(360.0))),
        margin_bottom: Some(Tokenized::Literal(Length::Px(12.0))),
        color: Some(Tokenized::Literal(Color::from("#111111"))),
        ..StyleRules::default()
    }
}

fn main() {
    let robot = runtime_shared::robot::bridge::AppIdentity {
        name: "text-editing".to_string(),
        bundle_id: None,
        project_root: Some(env!("CARGO_MANIFEST_DIR").to_string()),
    };
    runtime_shared::robot::bridge::set_app_identity(robot);
    host_winit::on_main_loop_start(|| {
        runtime_shared::robot::bridge::start_auto_polling(runtime_shared::robot::bridge::DEFAULT_PORT);
    });

    let profile = DeviceProfile {
        logical_size: (420, 320),
        position: Some((60, 60)),
        title: "text_editing".to_string(),
        color_scheme: ColorScheme::Light,
    };
    let skin = Rc::new(NativeSkin::new(Platform::MacOs));
    let result = host_winit::run(profile, skin, move || {
        let line = signal("hello world".to_string());
        let body = signal("first line\nsecond line".to_string());
        let sends = signal(0u32);
        view()
            .style(StyleRules {
                padding_top: Some(Tokenized::Literal(Length::Px(20.0))),
                padding_left: Some(Tokenized::Literal(Length::Px(20.0))),
                ..StyleRules::default()
            })
            .child(text_input().test_id("input").value(line).on_change(move |v| line.set(v)).style(field_style))
            .child(
                text_area()
                    .test_id("area")
                    .value(body)
                    .on_change(move |v| body.set(v))
                    .on_key_down(move |e| {
                        if e.key == "Enter" && (e.meta || e.ctrl) {
                            sends.set(sends.get() + 1);
                            KeyOutcome::PreventDefault
                        } else {
                            KeyOutcome::Default
                        }
                    })
                    .style(field_style),
            )
            .child(
                text()
                    .test_id("echo")
                    .content(move || format!("input={:?} area={:?} sends={}", line.get(), body.get(), sends.get())),
            )
            .build()
    });
    if let Err(e) = result {
        eprintln!("text_editing: {e}");
    }
}
