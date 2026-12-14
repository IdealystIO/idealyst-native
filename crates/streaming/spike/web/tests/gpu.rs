//! The GPU half of the twin: the signed plugin mounted on render-wgpu, the
//! backend host-winit drives, headless (an offscreen texture, no window).
//! `tests/web.rs` mounts the same bundle on the web backend; both must
//! produce the tree in `tests/panel.tree`.
//!
//! Needs a wgpu adapter; skips without one.

use remote_host::remote::{install_empty, Options};
use runtime_vocabulary::robot::{Query, Robot};
use stream_spike_web::{app, sandbox, signed_plugin, tree_text, GOLDEN, PLUGIN};

/// The want's "done when", GPU side: one signed bundle, loaded sandboxed and
/// mounted through a point, builds the app's idea-ui components, names its
/// keyed values and reads the app's context.
#[test]
fn host_winit_and_web_render_the_same_bundle() {
    let mut shot = match render_wgpu::headless::Screenshotter::new(480, 320) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("[twin] skipping: no usable wgpu adapter: {e}");
            return;
        }
    };
    let plugins = install_empty(Options::default());
    plugins.set_sandboxed(PLUGIN, &signed_plugin(), sandbox()).expect("the signed plugin loads");
    let _app = render_wgpu::newcore::start(shot.backend(), |_| {}, || app(&plugins));
    shot.tick();

    assert_eq!(plugins.stop_reason(PLUGIN), None);
    let tree = tree_text(&Robot::new().snapshot());
    if std::env::var_os("UPDATE_GOLDEN").is_some() {
        std::fs::write(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/panel.tree"), &tree).unwrap();
        return;
    }
    assert_eq!(tree, GOLDEN, "the GPU backend mounted another tree than the golden:\n{tree}");

    // A press on the app's Button reaches the plugin's handler, and the
    // plugin's own signal updates the app's text.
    let robot = Robot::new();
    let button = robot.find(Query::Label("card press".into())).expect("the plugin's button");
    robot.click(&button).expect("clicks");
    shot.tick();
    let tree = tree_text(&robot.snapshot());
    assert!(tree.contains("presses 1"), "{tree}");
}

/// What loading and running the plugin costs natively, the baseline for
/// `tests/web.rs`'s twin (`docs/remote-components-internals.md`, "What it
/// costs"). Prints its numbers; the bounds only catch a gross regression.
#[test]
fn plugin_cost_native() {
    let mut shot = match render_wgpu::headless::Screenshotter::new(480, 320) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("[twin] skipping: no usable wgpu adapter: {e}");
            return;
        }
    };
    let bytes = signed_plugin();
    let plugins = install_empty(Options::default());
    let start = std::time::Instant::now();
    const LOADS: u32 = 10;
    for _ in 0..LOADS {
        plugins.set_sandboxed(PLUGIN, &bytes, sandbox()).expect("loads");
    }
    let load = start.elapsed() / LOADS;

    let start = std::time::Instant::now();
    let _app = render_wgpu::newcore::start(shot.backend(), |_| {}, || app(&plugins));
    shot.tick();
    let mount = start.elapsed();

    let robot = Robot::new();
    let button = robot.find(Query::Label("card press".into())).expect("the plugin's button");
    const PRESSES: u32 = 200;
    let start = std::time::Instant::now();
    for _ in 0..PRESSES {
        robot.click(&button).expect("clicks");
        shot.tick();
    }
    let press = start.elapsed() / PRESSES;
    eprintln!("[plugin cost, native] load {load:?}, mount {mount:?}, press {press:?}");
    assert!(load.as_secs_f64() < 1.0 && mount.as_secs_f64() < 1.0 && press.as_secs_f64() < 0.1);
}
