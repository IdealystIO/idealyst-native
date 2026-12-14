//! The want's "done when" on the GPU backend (render-wgpu, which host-winit
//! drives), headless: the fixture's settings screen drawn live, found by
//! its node ids, and a press running the model's `set` action.
//!
//! Needs a wgpu adapter; skips without one.

use design_live::{DesignView, Palette};
use design_model::{Model, Vocabulary};
use runtime_core::{signal, ui};
use runtime_vocabulary::robot::{Query, Robot};
use runtime_vocabulary::ComponentSet;

fn vocab() -> Vocabulary {
    let _ = idea_ui_layout::PageVariant::Content;
    design_host::vocabulary::build("demo")
}

#[test]
fn live_renders_fixture_settings_screen_on_the_gpu_backend() {
    let mut shot = match render_wgpu::headless::Screenshotter::new(1280, 900) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("[gpu] skipping: no usable wgpu adapter: {e}");
            return;
        }
    };
    let model = Model::load(include_str!("../../host/tests/fixtures/settings_kit.screen.json")).expect("the fixture loads");
    let palette = Palette::new(ComponentSet::crates(["idea_ui", "idea_ui_layout"]), vocab());
    Robot::new().reset();
    let _app = render_wgpu::newcore::start(shot.backend(), |_| {}, move || {
        idea_ui::install_idea_theme(idea_ui::light_theme());
        let model = signal(model.clone());
        ui! { DesignView(model = model.read_only(), palette = palette.clone()) }
    });
    shot.tick();

    let robot = Robot::new();
    for label in ["Settings", "Profile", "Product updates", "Delete workspace"] {
        assert!(robot.find(Query::label_contains(label)).is_some(), "{label} is drawn");
    }
    for id in ["page", "hdr", "sw1", "del"] {
        assert!(robot.find(Query::test_id(id)).is_some(), "node `{id}` is tagged");
    }
    assert!(robot.find(Query::label_contains("Delete this workspace?")).is_none(), "the dialog starts closed");
    let del = robot.find(Query::test_id("del")).unwrap();
    robot.click(&del).expect("clicks");
    shot.tick();
    assert!(robot.find(Query::label_contains("Delete this workspace?")).is_some(), "ask_delete opened the dialog");
}
