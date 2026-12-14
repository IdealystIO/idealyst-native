//! The web half of the twin: the signed plugin loaded at runtime by a web
//! app (remote-host and wasmi compiled into the app's wasm) and mounted on
//! the DOM backend. `tests/gpu.rs` mounts the same bundle on the GPU
//! backend; both must produce the tree in `tests/panel.tree`.
//!
//! Run with `CHROMEDRIVER=<path> cargo test -p stream-spike-web --target
//! wasm32-unknown-unknown` (Chrome; see backend-web's README).

#![cfg(target_arch = "wasm32")]

use std::cell::RefCell;
use std::rc::Rc;

use js_sys::{Function, Object, Reflect};
use remote_host::remote::{install_empty, Limits, Options, Sandbox, StopReason};
use runtime_vocabulary::remote::host::{AppComponent, KeyedEntry};
use runtime_vocabulary::remote::{table, ContextEntry};
use runtime_vocabulary::robot::{Query, Robot, TreeNode};
use stream_spike_web::{app, sandbox, signed_plugin, tree_text, GOLDEN, PLUGIN};
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_test::*;

wasm_bindgen_test_configure!(run_in_browser);

/// Install the component table from this module's own exports.
///
/// `idealyst build --web` writes the table from the linked module's
/// exports and compiles it into the app (`__remote_table!`); a `cargo
/// test` binary has no such step, so the test reads the same exports
/// through JS. Each registration export returns its entry's address.
fn install_table_from_own_exports() -> (usize, usize, usize) {
    install_table_from_own_exports_where(|_| true)
}

/// [`install_table_from_own_exports`] with only the components whose
/// registered path `keep` takes: the table `idealyst build --web` writes for
/// an app with a `plugin_components` list.
fn install_table_from_own_exports_where(keep: impl Fn(&str) -> bool) -> (usize, usize, usize) {
    let exports: Object = wasm_bindgen::exports().unchecked_into();
    let (mut components, mut keyed, mut contexts) = (Vec::new(), Vec::new(), Vec::new());
    for name in Object::keys(&exports).iter() {
        let name = name.as_string().unwrap();
        let Some(rest) = name.strip_prefix(table::TABLE_PREFIX) else { continue };
        let f: Function = Reflect::get(&exports, &JsValue::from_str(&name)).unwrap().unchecked_into();
        let addr = f.call0(&JsValue::UNDEFINED).unwrap().as_f64().unwrap() as u32 as usize;
        // SAFETY: a `__idealyst_table_<kind>__` export returns a
        // `&'static` entry of that kind (`__remote_table_entry!`).
        unsafe {
            match rest.split("__").next().unwrap() {
                table::KIND_COMPONENT => {
                    let entry = &*(addr as *const AppComponent);
                    if keep(entry.name) {
                        components.push(entry);
                    }
                }
                table::KIND_KEYED => keyed.push(&*(addr as *const KeyedEntry)),
                table::KIND_CONTEXT => contexts.push(&*(addr as *const ContextEntry)),
                other => panic!("unknown registration kind {other} in {name}"),
            }
        }
    }
    let counts = (components.len(), keyed.len(), contexts.len());
    table::install(&components, &keyed, &contexts);
    counts
}

/// A fresh mount point with its own id.
fn mount_point(id: &str) -> String {
    let document = web_glue::dom::window().unwrap().document().unwrap();
    if let Some(prior) = document.get_element_by_id(id) {
        prior.remove();
    }
    let el = document.create_element("div").unwrap();
    el.set_id(id);
    document.body().unwrap().append_child(&el).unwrap();
    format!("#{id}")
}

/// Await one microtask checkpoint: the web backend flushes on one.
async fn microtask() {
    let promise = web_glue::js::Promise::resolve(&web_glue::JsValue::UNDEFINED);
    let _ = web_glue::JsFuture::new(&promise).await;
}

/// The subtree under the element with `test_id`: every test mounts into
/// one page, and the Robot sees all of them.
fn subtree(test_id: &str) -> Vec<TreeNode> {
    fn find(nodes: Vec<TreeNode>, id: &str) -> Option<TreeNode> {
        for node in nodes {
            if node.test_id == Some(id) {
                return Some(node);
            }
            if let Some(found) = find(node.children, id) {
                return Some(found);
            }
        }
        None
    }
    find(Robot::new().snapshot(), test_id).into_iter().collect()
}

/// The want's "done when", web side: the same signed bundle the GPU twin
/// mounts, loaded sandboxed at runtime and mounted through a point, builds
/// the app's idea-ui components, names keyed values and reads the app's
/// context through the component table, and mounts the golden tree.
#[wasm_bindgen_test]
async fn host_winit_and_web_render_the_same_bundle() {
    let (components, keyed, contexts) = install_table_from_own_exports();
    assert!(components > 0 && keyed > 0 && contexts > 0, "registrations exported: {components} {keyed} {contexts}");
    let plugins = install_empty(Options::default());
    plugins.set_sandboxed(PLUGIN, &signed_plugin(), sandbox()).expect("the signed plugin loads on web");
    let selector = mount_point("twin");
    backend_web::newcore::start_in(&selector, |_| {}, move || app(&plugins));
    microtask().await;

    let tree = tree_text(&subtree("host"));
    assert_eq!(tree, GOLDEN, "the web backend mounted another tree than the GPU golden:\n{tree}");

    // A press on the app's Button reaches the plugin's handler, and the
    // plugin's own signal updates the app's text.
    press("card press");
    microtask().await;
    assert!(tree_text(&subtree("host")).contains("presses 1"), "{}", tree_text(&subtree("host")));
}

/// A table installed after a loader already offered the app's contexts
/// (with an empty table, so none) offers the new table's: the plugin's
/// `inject::<Accent>()` reads the app's value. Before, contexts were
/// offered once per thread and the plugin read `none`.
#[wasm_bindgen_test]
async fn regression_table_installed_after_a_loader_offers_its_contexts() {
    table::install(&[], &[], &[]);
    let _early = install_empty(Options::default());
    install_table_from_own_exports();
    let plugins = install_empty(Options::default());
    plugins.set_sandboxed(PLUGIN, &signed_plugin(), sandbox()).expect("loads");
    let selector = mount_point("late-table");
    backend_web::newcore::start_in(&selector, |_| {}, move || {
        let panel = app(&plugins);
        runtime_core::ui! { view(test_id = "late-table") { panel } }
    });
    microtask().await;
    let tree = tree_text(&subtree("late-table"));
    assert!(tree.contains("accent teal"), "{tree}");
}

/// A copy of the signed bundle changed after signing is refused on web, as
/// natively: the trust check runs in the app's wasm before any bundle code.
#[wasm_bindgen_test]
fn web_refuses_a_tampered_bundle() {
    let mut tampered = signed_plugin();
    let at = tampered.len() / 2;
    tampered[at] ^= 0xff;
    let plugins = install_empty(Options::default());
    let err = plugins.set_sandboxed(PLUGIN, &tampered, sandbox()).err().expect("a tampered bundle is refused");
    assert!(err.contains("changed after signing") || err.contains("signature"), "{err}");
    let unsigned = plugins.set_sandboxed(PLUGIN, stream_spike::PLUGIN_WASM, sandbox()).err().expect("unsigned is refused");
    assert!(unsigned.contains("not signed"), "{unsigned}");
}

/// Without a table (a plain `cargo build` of a web app), a bundle asking for
/// an app component shows why in that component's place and keeps running;
/// the app does not panic.
#[wasm_bindgen_test]
async fn web_without_a_table_shows_the_missing_component_in_place() {
    table::install(&[], &[], &[]);
    let plugins = Rc::new(install_empty(Options::default()));
    plugins.set_sandboxed(PLUGIN, &signed_plugin(), sandbox()).expect("loads");
    let selector = mount_point("no-table");
    let p = plugins.clone();
    backend_web::newcore::start_in(&selector, |_| {}, move || {
        runtime_core::ui! { view(test_id = "no-table") { p.mount::<spike_points::Panel>(PLUGIN, "card", spike_points::PanelProps { title: "t".into() }) } }
    });
    microtask().await;
    let tree = tree_text(&subtree("no-table"));
    assert!(tree.contains("idea_ui"), "the missing component is named in place:\n{tree}");
    assert_eq!(plugins.stop_reason(PLUGIN), None, "a missing component degrades, it doesn't stop the bundle");
    install_table_from_own_exports();
}

/// A table limited to some components (an app's `plugin_components` list)
/// treats a component outside it as one the app doesn't have: the plugin's
/// tree that asks for it (the panel's Card holds a Button) shows why in its
/// place, naming the component, and the plugin keeps running.
#[wasm_bindgen_test]
async fn a_limited_table_shows_a_left_out_component_in_place() {
    let (components, _, _) = install_table_from_own_exports_where(|path| {
        path.starts_with("idea_ui::components::card::") || path.starts_with("idea_ui::components::tag::")
    });
    assert_eq!(components, 2, "Card and Tag only");
    let plugins = Rc::new(install_empty(Options::default()));
    plugins.set_sandboxed(PLUGIN, &signed_plugin(), sandbox()).expect("loads");
    let selector = mount_point("limited");
    let p = plugins.clone();
    backend_web::newcore::start_in(&selector, |_| {}, move || {
        runtime_core::ui! { view(test_id = "limited") { p.mount::<spike_points::Panel>(PLUGIN, "card", spike_points::PanelProps { title: "t".into() }) } }
    });
    microtask().await;
    let tree = tree_text(&subtree("limited"));
    assert!(
        tree.contains("app component `idea_ui::components::button::Button`, which this app does not export"),
        "the left-out Button is named in place:\n{tree}"
    );
    assert_eq!(plugins.stop_reason(PLUGIN), None, "a left-out component degrades, it doesn't stop the bundle");
    install_table_from_own_exports();
}

/// The macro `idealyst build --web` writes compiles, declares each name as
/// an import of its registration export, and installs what they return.
#[wasm_bindgen_test]
fn generated_table_installs_the_named_registrations() {
    mod local {
        use runtime_core::{ui, Element};
        pub fn local() -> Element {
            ui! { text { "local" } }
        }
        runtime_vocabulary::__remote_app_component!(
            @table "__idealyst_table_component__0000000000000000__" "Local",
            "web::local::Local", (), (), |__p| { let () = __p; local() }
        );
    }
    runtime_vocabulary::__remote_table! {
        components: ["__idealyst_table_component__0000000000000000__web::local::Local"],
        keyed: [],
        contexts: [],
        previews: [],
    }
    __idealyst_remote_table();
    assert_eq!(runtime_vocabulary::remote::host::app_component_names(), ["web::local::Local"]);
    install_table_from_own_exports();
    assert!(runtime_vocabulary::remote::host::app_component_names().contains(&"web::local::Local"));
}

/// The spike bundle's host functions: the sandbox tests' bundle
/// (`spike-remoteattr`) imports them.
fn host_fns() -> Vec<runtime_vocabulary::remote::HostFnDef> {
    vec![
        spike_camera::battery_level::export(),
        spike_camera::take_photo::export(),
        spike_remoteattr::mount_nested::export(),
        spike_remoteattr::mood_says::export(),
    ]
}

/// Whether `el` is inside the element with `test_id`.
fn within(robot: &Robot, el: &runtime_vocabulary::robot::Element, test_id: &str) -> bool {
    let mut at = robot.parent_of(el);
    while let Some(parent) = at {
        if parent.test_id == Some(test_id) {
            return true;
        }
        at = robot.parent_of(&parent);
    }
    false
}

/// Press the element labelled `label` through the Robot.
fn press(label: &str) {
    let robot = Robot::new();
    let el = robot.find(Query::Label(label.into())).unwrap_or_else(|| panic!("no element labelled {label:?}"));
    robot.click(&el).expect("clicks");
}

/// Mount the sandbox tests' component `path` from `bundle` under
/// `test_id`, as `tests/sandbox.rs` does natively.
async fn mount_export(plugins: &Rc<remote_host::remote::RemoteApp>, bundle: &str, path: &str, test_id: &'static str) {
    let selector = mount_point(test_id);
    let (p, bundle, export) = (plugins.clone(), bundle.to_string(), format!("__idealyst_remote_{path}"));
    backend_web::newcore::start_in(&selector, |_| {}, move || {
        let inner = p.__mount_export(&bundle, &export, Vec::new());
        runtime_core::ui! { view(test_id = test_id) { inner } }
    });
    microtask().await;
}

/// The sandbox's limits hold in the browser: wasmi's fuel is the same meter
/// on web, so a bundle spinning in a handler is stopped with `OutOfFuel`,
/// told once, its place shows why, and the page runs on.
#[wasm_bindgen_test]
async fn web_sandbox_stops_a_looping_bundle() {
    let plugins = Rc::new(install_empty(Options::default()));
    let stops: Rc<RefCell<Vec<StopReason>>> = Rc::default();
    let s = stops.clone();
    plugins.on_stopped(move |_, reason| s.borrow_mut().push(reason.clone()));
    let sandbox = Sandbox::new().host_fns(host_fns()).limits(Limits::default().fuel(20_000_000));
    plugins.set_sandboxed("looper", stream_spike::REMOTE_ATTR_WASM, sandbox).expect("loads");
    mount_export(&plugins, "looper", "spike_remoteattr::sandboxed::Spinner", "looper").await;

    press("spin forever");
    microtask().await;
    assert_eq!(*stops.borrow(), vec![StopReason::OutOfFuel], "told once, with why");
    let tree = tree_text(&subtree("looper"));
    assert!(tree.contains("fuel limit"), "its place shows why:\n{tree}");
}

/// Linear memory past the cap stops the bundle as `Memory` in the browser
/// too: wasmi's `StoreLimits` run in the app's wasm, not the browser's.
#[wasm_bindgen_test]
async fn web_sandbox_stops_unbounded_allocation() {
    let plugins = Rc::new(install_empty(Options::default()));
    let limits = Limits::default().fuel(50_000_000_000).memory_bytes(16 << 20);
    let sandbox = Sandbox::new().host_fns(host_fns()).limits(limits);
    plugins.set_sandboxed("hog", stream_spike::REMOTE_ATTR_WASM, sandbox).expect("loads");
    mount_export(&plugins, "hog", "spike_remoteattr::sandboxed::Hoarder", "hog").await;

    press("hoard");
    microtask().await;
    assert_eq!(plugins.stop_reason("hog"), Some(StopReason::Memory));
}

/// What loading and running the plugin costs in the browser: wasmi compiled
/// into the app's wasm interprets the bundle there. `tests/gpu.rs`'s
/// `plugin_cost_native` is the native baseline; the numbers are in
/// `docs/remote-components-internals.md` ("What it costs"). Prints them;
/// the bounds only catch a gross regression.
#[wasm_bindgen_test]
async fn plugin_cost_web() {
    install_table_from_own_exports();
    let bytes = signed_plugin();
    let plugins = Rc::new(install_empty(Options::default()));
    let now = web_glue::dom::performance_now;
    const LOADS: u32 = 10;
    let start = now();
    for _ in 0..LOADS {
        plugins.set_sandboxed(PLUGIN, &bytes, sandbox()).expect("loads");
    }
    let load = (now() - start) / f64::from(LOADS);

    let selector = mount_point("cost");
    let p = plugins.clone();
    let start = now();
    backend_web::newcore::start_in(&selector, |_| {}, move || {
        let panel = app(&p);
        runtime_core::ui! { view(test_id = "cost") { panel } }
    });
    microtask().await;
    let mount = now() - start;

    let robot = Robot::new();
    let button = robot
        .find_all(Query::Label("card press".into()))
        .into_iter()
        .find(|b| within(&robot, b, "cost"))
        .expect("the plugin's button");
    const PRESSES: u32 = 200;
    let start = now();
    for _ in 0..PRESSES {
        robot.click(&button).expect("clicks");
        microtask().await;
    }
    let press = (now() - start) / f64::from(PRESSES);
    console_log!("[plugin cost, web] load {load:.2} ms, mount {mount:.2} ms, press {press:.3} ms");
    assert!(load < 1000.0 && mount < 1000.0 && press < 100.0);
}
