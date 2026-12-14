//! Sandboxed bundles (`RemoteApp::set_sandboxed`): a bundle from someone
//! else reaches only what its `Sandbox` lists, and one that runs past a
//! limit is stopped with a reason while the app, and every other bundle,
//! runs on. The misbehaving components are `spike_remoteattr::sandboxed`,
//! built into the same bundle as the other remote-component tests.

use std::cell::RefCell;
use std::rc::Rc;

use host_mock::{pump, Harness};
use remote_host::remote::{install_empty, ComponentSet, Limits, Options, RemoteApp, Sandbox, StopReason};
use runtime_core::{ui, Element};
use runtime_scene::Realized;
use stream_spike::{IDEA_UI_WASM, KERNEL_GUEST_WASM, REMOTE_ATTR_WASM};

fn host_fns() -> Vec<runtime_vocabulary::remote::HostFnDef> {
    vec![
        spike_camera::battery_level::export(),
        spike_camera::take_photo::export(),
        spike_remoteattr::mount_nested::export(),
        spike_remoteattr::mood_says::export(),
    ]
}

/// The spike bundle's host functions and nothing else; fuel enough for any
/// of its ordinary calls and small enough that a loop stops fast.
fn sandbox() -> Sandbox {
    Sandbox::new().host_fns(host_fns()).limits(Limits::default().fuel(20_000_000))
}

struct App {
    h: Harness,
    remote: RemoteApp,
    stops: Rc<RefCell<Vec<(String, StopReason)>>>,
}

fn app() -> App {
    let remote = install_empty(Options::default());
    let stops: Rc<RefCell<Vec<(String, StopReason)>>> = Rc::default();
    let s = stops.clone();
    remote.on_stopped(move |bundle, reason| s.borrow_mut().push((bundle.to_string(), reason.clone())));
    App { h: Harness::new(), remote, stops }
}

/// The remote component at `path` (`module::Name`, no props) from bundle
/// `bundle`.
fn from(a: &App, bundle: &str, path: &str) -> Element {
    a.remote.__mount_export(bundle, &format!("__idealyst_remote_{path}"), Vec::new())
}

fn mount(a: &App, tree: impl FnOnce() -> Element) -> Realized<host_mock::Node> {
    let realized = a.h.mount(a.h.world.enter(tree));
    a.h.flush();
    realized
}

fn text(a: &App, realized: &Realized<host_mock::Node>) -> String {
    realized.collect_nodes().iter().map(|n| a.h.live_tree(*n)).collect::<Vec<_>>().join("\n")
}

const SPINNER: &str = "spike_remoteattr::sandboxed::Spinner";

// ---- limits ----

/// The want's "done when": a bundle that loops is stopped with a reason,
/// told to the app once, its place shows why, the app's own state still
/// flushes, and another bundle is untouched.
#[test]
fn sandbox_stops_a_looping_bundle() {
    let a = app();
    a.remote.set_sandboxed("looper", REMOTE_ATTR_WASM, sandbox()).expect("loads");
    a.remote.set_sandboxed("bystander", REMOTE_ATTR_WASM, sandbox()).expect("loads");
    let count = a.h.world.enter(|| runtime_world::signal(1i64));
    let realized = mount(&a, || {
        ui! {
            view() {
                text { "app {count}" }
                from(&a, "looper", SPINNER)
                from(&a, "bystander", SPINNER)
            }
        }
    });
    a.h.press_labelled("spin forever");
    a.h.flush();

    assert_eq!(*a.stops.borrow(), vec![("looper".to_string(), StopReason::OutOfFuel)], "told once, with why");
    assert_eq!(a.remote.stop_reason("looper"), Some(StopReason::OutOfFuel));
    let t = text(&a, &realized);
    assert!(t.contains("fuel limit"), "its place shows why:\n{t}");
    assert_eq!(t.matches("ticks 0").count(), 1, "only the bystander's spinner is left:\n{t}");

    count.set(2);
    a.h.flush();
    assert!(text(&a, &realized).contains("app 2"), "the app's own state flushes");
    a.h.press_labelled("tick");
    a.h.flush();
    assert!(text(&a, &realized).contains("ticks 1"), "the other bundle runs on");
    assert_eq!(a.remote.stop_reason("bystander"), None);
    assert_eq!(a.stops.borrow().len(), 1, "still told only once");
}

/// Linear memory past the cap stops the bundle as `Memory`, not as a panic
/// (a Rust bundle aborts on a failed grow, which would read as one).
#[test]
fn sandbox_stops_unbounded_allocation() {
    let a = app();
    let limits = Limits::default().fuel(50_000_000_000).memory_bytes(16 << 20);
    a.remote.set_sandboxed("hog", REMOTE_ATTR_WASM, sandbox().limits(limits)).expect("loads");
    let realized = mount(&a, || from(&a, "hog", "spike_remoteattr::sandboxed::Hoarder"));
    a.h.press_labelled("hoard");
    a.h.flush();
    assert_eq!(a.remote.stop_reason("hog"), Some(StopReason::Memory));
    assert!(a.remote.__bundle("hog").unwrap().memory_bytes() <= 16 << 20, "it never grew past the cap");
    assert!(text(&a, &realized).contains("memory limit"), "{}", text(&a, &realized));
}

/// Recursion past the sandbox's depth stops it as `Stack` — on a 2 MB
/// thread, so the app's own stack is never what overflows.
#[test]
fn sandbox_stops_deep_recursion() {
    std::thread::Builder::new()
        .stack_size(2 << 20)
        .spawn(|| {
            let a = app();
            let limits = Limits::default().fuel(50_000_000_000);
            a.remote.set_sandboxed("deep", REMOTE_ATTR_WASM, sandbox().limits(limits)).expect("loads");
            let realized = mount(&a, || from(&a, "deep", "spike_remoteattr::sandboxed::Deep"));
            a.h.press_labelled("recurse");
            a.h.flush();
            assert_eq!(a.remote.stop_reason("deep"), Some(StopReason::Stack));
            assert!(text(&a, &realized).contains("stack limit"), "{}", text(&a, &realized));
        })
        .unwrap()
        .join()
        .expect("the app survives");
}

/// Signals a bundle makes live in the app's arena, which its memory cap
/// doesn't see: over the quota it is stopped, and once its place remounts
/// every slot it made is freed.
#[test]
fn sandbox_quota_signals_in_a_loop() {
    let a = app();
    a.remote.set_sandboxed("flood", REMOTE_ATTR_WASM, sandbox().limits(Limits::default().fuel(500_000_000).signals(1_000))).expect("loads");
    let realized = mount(&a, || from(&a, "flood", "spike_remoteattr::sandboxed::Flood"));
    assert_eq!(a.remote.stop_reason("flood"), Some(StopReason::Quota("signals")));
    let t = text(&a, &realized);
    assert!(t.contains("signals quota") && !t.contains("flooded"), "{t}");
    assert_eq!(a.remote.__bundle("flood").unwrap().live_slots(), 0, "its signals were freed");
    assert_eq!(runtime_world::remote::pending_scopes(), 0);
}

/// Under the quota, the count goes up and back down: a bundle that mounts
/// and unmounts the same tree forever never reaches it.
#[test]
fn sandbox_slot_count_follows_mounts() {
    let a = app();
    a.remote.set_sandboxed("s", REMOTE_ATTR_WASM, sandbox()).expect("loads");
    let bundle = a.remote.__bundle("s").unwrap();
    for _ in 0..3 {
        let realized = mount(&a, || from(&a, "s", SPINNER));
        assert!(bundle.live_slots() > 0, "the spinner's state is counted");
        drop(realized);
        a.h.flush();
        a.h.forget_handlers();
        assert_eq!(bundle.live_slots(), 0, "and released with it");
    }
}

/// The app holds a closure for every handler and getter a bundle's trees
/// send: over the callback quota the bundle is stopped.
#[test]
fn sandbox_quota_callbacks() {
    let a = app();
    a.remote.set_sandboxed("cb", REMOTE_ATTR_WASM, sandbox().limits(Limits::default().fuel(20_000_000).callbacks(2))).expect("loads");
    let realized = mount(&a, || from(&a, "cb", SPINNER));
    assert_eq!(a.remote.stop_reason("cb"), Some(StopReason::Quota("callbacks")));
    assert!(text(&a, &realized).contains("callbacks quota"), "{}", text(&a, &realized));
}

/// A tree over the node limit shows why in its place; the bundle keeps
/// running (the next tree that fits mounts).
#[test]
fn sandbox_tree_node_limit_fails_that_tree_only() {
    let a = app();
    a.remote.set_sandboxed("big", REMOTE_ATTR_WASM, sandbox().limits(Limits::default().fuel(20_000_000).tree_nodes(3))).expect("loads");
    let realized = mount(&a, || from(&a, "big", SPINNER));
    assert!(text(&a, &realized).contains("more than 3 nodes"), "{}", text(&a, &realized));
    assert_eq!(a.remote.stop_reason("big"), None, "a tree too big isn't a stop");
    let small = mount(&a, || from(&a, "big", "spike_remoteattr::Greeting::nope"));
    assert!(text(&a, &small).contains("has no"), "the bundle still answers: {}", text(&a, &small));
}

/// A reply bigger than the sandbox allows stops the bundle as a fault: the
/// app never copies it.
#[test]
fn sandbox_reply_size_limit() {
    let a = app();
    a.remote.set_sandboxed("chatty", REMOTE_ATTR_WASM, sandbox().limits(Limits::default().fuel(20_000_000).reply_bytes(16))).expect("loads");
    let realized = mount(&a, || from(&a, "chatty", SPINNER));
    assert!(
        matches!(a.remote.stop_reason("chatty"), Some(StopReason::Fault(m)) if m.contains("16-byte limit")),
        "{:?}",
        a.remote.stop_reason("chatty")
    );
    assert!(text(&a, &realized).contains("16-byte limit"));
}

/// Fuel is per outermost call: many cheap handlers never add up to a stop,
/// while the same work done inside one call (the bundle calling the app,
/// which calls the bundle back) shares that call's fuel and does.
#[test]
fn sandbox_fuel_refills_per_entry() {
    let a = app();
    a.remote.set_sandboxed("f", REMOTE_ATTR_WASM, sandbox().limits(Limits::default().fuel(2_000_000))).expect("loads");
    let after = a.h.world.enter(|| runtime_world::signal(0i64));
    let (args, keep) = a.h.world.enter(|| {
        let (mut args, mut keep) = (Vec::new(), runtime_vocabulary::remote::host::Keep::new());
        runtime_vocabulary::remote::RemoteProp::send(&after, &mut args, &mut keep);
        (args, keep)
    });
    let realized = mount(&a, || {
        ui! {
            view() {
                from(&a, "f", SPINNER)
                a.remote.__mount_export("f", "__idealyst_remote_spike_remoteattr::Nester", args)
            }
        }
    });
    let tick = a.h.pressable_labelled("tick");
    for _ in 0..2_000 {
        tick();
        a.h.flush();
    }
    assert_eq!(a.remote.stop_reason("f"), None, "2 000 separate calls, each on its own fuel");
    assert!(text(&a, &realized).contains("ticks 2000"));

    // The same 2 000 ticks, run by the app from inside one of the bundle's
    // calls: one budget.
    spike_remoteattr::ON_NESTED.with(|n| {
        *n.borrow_mut() = Some(Rc::new(move || {
            for _ in 0..2_000 {
                tick();
            }
        }))
    });
    a.h.press_labelled("nest");
    a.h.flush();
    assert_eq!(a.remote.stop_reason("f"), Some(StopReason::OutOfFuel));
    assert_eq!(after.get(), 0, "stopped mid-call, the bundle never wrote the app's signal");
    drop(keep);
}

/// The app's own bundles run on an engine without fuel metering: the
/// sandbox costs them nothing.
#[test]
fn trusted_bundles_pay_no_fuel() {
    let own = install_empty(Options { host_fns: host_fns(), ..Options::default() });
    own.set("own", REMOTE_ATTR_WASM).expect("loads");
    own.set_sandboxed("plugin", REMOTE_ATTR_WASM, sandbox()).expect("loads");
    assert!(!own.__bundle("own").unwrap().fuel_metered());
    assert!(own.__bundle("plugin").unwrap().fuel_metered());
    assert_eq!(own.__bundle("own").unwrap().live_slots(), 0, "and isn't counted");
}

/// The default limits run a real component library: every area of the
/// idea-ui bundle mounts sandboxed, idea-ui allowed, without a stop.
#[test]
fn sandbox_default_limits_run_the_idea_ui_bundle() {
    pump::install_executor();
    pump::install_scheduler();
    let a = app();
    a.h.world.enter(|| idea_ui::install_idea_theme(idea_ui::light_theme()));
    let plugin = Sandbox::new()
        .components(ComponentSet::crates(["idea_ui", "idea_ui_layout", "spike_ideaui"]))
        .overlays(true);
    a.remote.set_sandboxed("ui", IDEA_UI_WASM, plugin).expect("loads");
    let bundle = a.remote.__bundle("ui").unwrap();
    let mut held = 0;
    for area in ["LayoutArea", "StatusArea", "ActionsArea", "FormsArea", "DatesArea", "NavigationArea", "OverlaysArea", "DataArea"] {
        let realized = mount(&a, || from(&a, "ui", &format!("spike_ideaui::{area}")));
        let t = text(&a, &realized);
        assert!(!t.contains('⚠'), "{area} failed under the default limits:\n{t}");
        held = held.max(bundle.live_slots());
        drop(realized);
        a.h.flush();
        a.h.forget_handlers();
        assert_eq!(bundle.live_slots(), 0, "everything {area} held in the app (signals, effects, provisions) was counted back");
    }
    assert!(held > 0, "the areas' state was counted while mounted");
    assert_eq!(a.remote.stop_reason("ui"), None);
    assert!(a.stops.borrow().is_empty());
}

// ---- what a sandbox reaches ----

/// A sandboxed bundle building an app component its sandbox doesn't list
/// shows the denial in that tree's place and keeps running; listed, the
/// component builds.
#[test]
fn sandbox_denies_unlisted_component() {
    let a = app();
    a.remote.set_sandboxed("deny", REMOTE_ATTR_WASM, sandbox()).expect("loads");
    let realized = mount(&a, || {
        ui! {
            view() {
                from(&a, "deny", "spike_remoteattr::UsesOpaque")
                from(&a, "deny", SPINNER)
            }
        }
    });
    let t = text(&a, &realized);
    assert!(t.contains("`spike_remoteattr::Opaque`, which its sandbox doesn't allow"), "{t}");
    assert_eq!(a.remote.stop_reason("deny"), None, "a denial degrades, it doesn't stop");
    a.h.press_labelled("tick");
    a.h.flush();
    assert!(text(&a, &realized).contains("ticks 1"));

    a.remote
        .set_sandboxed("allow", REMOTE_ATTR_WASM, sandbox().components(ComponentSet::paths(["spike_remoteattr::AppSheet"])).overlays(true))
        .expect("loads");
    let allowed = mount(&a, || from(&a, "allow", "spike_remoteattr::sandboxed::Outside"));
    assert!(text(&a, &allowed).contains("app sheet content"), "{}", text(&a, &allowed));
}

/// A release bundle records the app components it builds: one naming a
/// component outside the sandbox is refused at load, each one named,
/// before any of its code runs.
#[test]
fn sandbox_refuses_a_release_bundle_naming_an_unlisted_component() {
    let mut requires = remote_bundle::Requires::default();
    requires.components.insert("spike_remoteattr::Opaque".into(), Default::default());
    requires.components.insert("spike_remoteattr::Panel".into(), Default::default());
    let release = remote_bundle::with_requires(REMOTE_ATTR_WASM, &requires).unwrap();
    let a = app();
    let only_panel = sandbox().components(ComponentSet::paths(["spike_remoteattr::Panel"]));
    let err = a.remote.set_sandboxed("r", &release, only_panel).expect_err("refused");
    assert!(err.contains("spike_remoteattr::Opaque") && !err.contains("Panel"), "{err}");
    assert!(a.remote.bundles().is_empty(), "nothing changed");
    let both = sandbox().components(ComponentSet::crates(["spike_remoteattr"]));
    a.remote.set_sandboxed("r", &release, both).expect("loads once both are allowed");
}

/// `inject` of an app context the sandbox doesn't list finds nothing.
#[test]
fn sandbox_denies_unlisted_context() {
    use spike_remoteattr::Theme;
    let a = app();
    a.remote.set_sandboxed("closed", REMOTE_ATTR_WASM, sandbox()).expect("loads");
    a.remote.set_sandboxed("open", REMOTE_ATTR_WASM, sandbox().contexts(ComponentSet::paths(["spike_remoteattr::Theme"]))).expect("loads");
    let accent = a.h.world.enter(|| runtime_world::signal("blue".to_string()));
    let tree = |bundle: &'static str| {
        let a = &a;
        move || {
            runtime_world::provide(Theme { accent: accent.read_only(), compact: true });
            from(a, bundle, "spike_remoteattr::Themed")
        }
    };
    let closed = mount(&a, tree("closed"));
    let open = mount(&a, tree("open"));
    assert!(text(&a, &closed).contains("no theme"), "{}", text(&a, &closed));
    assert!(text(&a, &open).contains("accent blue"), "{}", text(&a, &open));
}

/// Links, image URLs and overlays are denied by default — the bundle's
/// own and those of the app components it builds — and each opens on its
/// own switch. An app tree outside the sandbox is untouched.
#[test]
fn sandbox_denies_link_overlay_image() {
    pump::install_executor();
    pump::install_scheduler();
    runtime_shared::host::capture_url_opens(true);
    let a = app();
    a.h.record_all();
    let components = ComponentSet::crates(["spike_remoteattr"]);
    a.remote.set_sandboxed("closed", REMOTE_ATTR_WASM, sandbox().components(components.clone())).expect("loads");
    let realized = mount(&a, || from(&a, "closed", "spike_remoteattr::sandboxed::Outside"));
    pump::pump_tasks();
    a.h.flush();
    let t = text(&a, &realized);
    assert!(t.contains(r#"link route="" url="""#), "the link carries no URL a backend could open:\n{t}");
    assert!(t.contains(r#"image """#) && !t.contains("img.example.com") && !t.contains("evil.example.com"), "{t}");
    assert!(t.contains("images failed 1"), "a denied image reports a failed load:\n{t}");
    assert!(!t.contains("bundle overlay content") && !t.contains("app sheet content"), "no overlay shows:\n{t}");
    assert!(a.h.ops().iter().filter(|o| o.starts_with("set_portal_hidden") && o.ends_with("true")).count() >= 2);
    (a.h.link_activation(0))();
    assert!(runtime_shared::host::captured_url_opens().is_empty(), "the link opened nothing");
    assert_eq!(a.remote.stop_reason("closed"), None, "denials degrade");

    // The app's own overlay, outside any sandbox, still shows.
    let own = mount(&a, || ui! { spike_remoteattr::AppSheet() });
    assert!(text(&a, &own).contains("app sheet content"), "{}", text(&a, &own));

    let opened: Rc<RefCell<Vec<String>>> = Rc::default();
    let asked = opened.clone();
    let open = sandbox()
        .components(components)
        .open_url(move |url| {
            asked.borrow_mut().push(url.to_string());
            url == "https://example.com/out"
        })
        .image_hosts(["img.example.com"])
        .overlays(true);
    a.remote.set_sandboxed("open", REMOTE_ATTR_WASM, open).expect("loads");
    let links_before = a.h.shared.link_activations.borrow().len();
    let realized = mount(&a, || from(&a, "open", "spike_remoteattr::sandboxed::Outside"));
    pump::pump_tasks();
    a.h.flush();
    let t = text(&a, &realized);
    assert!(t.contains(r#"image "https://img.example.com/a.png""#) && !t.contains("evil.example.com"), "{t}");
    assert!(t.contains("bundle overlay content") && t.contains("app sheet content"), "{t}");
    (a.h.link_activation(links_before))();
    assert_eq!(*opened.borrow(), vec!["https://example.com/out".to_string()], "the app was asked");
    assert_eq!(runtime_shared::host::captured_url_opens(), vec!["https://example.com/out".to_string()]);
    runtime_shared::host::capture_url_opens(false);
}

/// A sandboxed bundle exporting the name of one of the app's own remote
/// components never serves it: the app's component shows it as missing
/// until a bundle the app trusts provides it.
#[test]
fn sandbox_bundle_cannot_serve_app_remote_component() {
    use spike_remoteattr::Greeting;
    let a = app();
    a.remote.set_sandboxed("plugin", REMOTE_ATTR_WASM, sandbox()).expect("loads");
    assert!(!a.remote.provides("spike_remoteattr::Greeting"));
    let (count, likes) = a.h.world.enter(|| (runtime_world::signal(1i64), runtime_world::signal(0i64)));
    let realized = mount(&a, || ui! { Greeting(name = "ada".to_string(), count = count.read_only(), likes = likes) });
    let t = text(&a, &realized);
    assert!(t.contains("no installed bundle provides") && !t.contains("hello ada"), "{t}");

    let own = install_empty(Options { host_fns: host_fns(), ..Options::default() });
    own.set_sandboxed("plugin", REMOTE_ATTR_WASM, sandbox()).expect("loads");
    own.set("own", REMOTE_ATTR_WASM).expect("loads");
    a.h.flush();
    let realized = mount(&a, || ui! { Greeting(name = "ada".to_string(), count = count.read_only(), likes = likes) });
    assert!(text(&a, &realized).contains("hello ada"), "the app's own bundle serves it");
}

/// Host functions are per bundle: each sandbox lists its own, whatever the
/// loader's options say, and a bundle calling one its sandbox doesn't list
/// is refused at load, naming it.
#[test]
fn sandbox_host_fns_are_per_bundle() {
    let a = app();
    a.remote.set_sandboxed("full", REMOTE_ATTR_WASM, sandbox()).expect("its own list covers it");
    let err = a
        .remote
        .set_sandboxed("narrow", REMOTE_ATTR_WASM, Sandbox::new().host_fns(vec![spike_camera::battery_level::export()]))
        .expect_err("refused");
    assert!(err.contains("spike_camera::take_photo") && !err.contains("battery_level"), "{err}");
    a.remote.set_sandboxed("none", KERNEL_GUEST_WASM, Sandbox::new()).expect("a bundle calling nothing needs nothing");
    assert_eq!(a.remote.bundles(), vec!["full".to_string(), "none".to_string()]);
}

/// Trust is per bundle: each plugin pins its own author's key.
#[test]
fn sandbox_trust_is_per_bundle() {
    use remote_bundle::{sign, with_metadata, Metadata, SigningKey};
    use remote_host::remote::Trust;
    let release = |key: &SigningKey| {
        let meta = Metadata { name: "p".into(), package: "spike-remoteattr".into(), version: "0.1.0".into(), codec: 2 };
        sign(&with_metadata(REMOTE_ATTR_WASM, &meta).unwrap(), key).unwrap()
    };
    let pinned = |key: &SigningKey| sandbox().trust(Trust::default().key(key.public()).require_signature());
    let (acme, other) = (SigningKey::generate().unwrap(), SigningKey::generate().unwrap());
    let a = app();
    a.remote.set_sandboxed("acme", &release(&acme), pinned(&acme)).expect("signed by its key");
    a.remote.set_sandboxed("other", &release(&other), pinned(&other)).expect("signed by its key");
    let err = a.remote.set_sandboxed("acme", &release(&other), pinned(&acme)).expect_err("someone else's bundle");
    assert!(err.contains(&other.public().id().to_string()), "{err}");
    assert!(a.remote.set_sandboxed("acme", REMOTE_ATTR_WASM, pinned(&acme)).unwrap_err().contains("not signed"));
}

// ---- async host calls ----

/// A stopped sandboxed bundle's async host calls are cancelled: the app's
/// future is dropped, not run to an end nobody can use.
#[test]
fn sandbox_async_tasks_cancelled_on_stop() {
    pump::install_executor();
    pump::install_scheduler();
    let a = app();
    a.remote.set_sandboxed("cam", REMOTE_ATTR_WASM, sandbox()).expect("loads");
    let _realized = mount(&a, || {
        ui! {
            view() {
                from(&a, "cam", "spike_remoteattr::sandboxed::Burst")
                from(&a, "cam", SPINNER)
            }
        }
    });
    let bundle = a.remote.__bundle("cam").unwrap();
    a.h.press_labelled("one");
    pump::pump_tasks();
    assert_eq!(bundle.async_in_flight(), 1, "the photo is in flight");

    a.h.press_labelled("spin forever");
    a.h.flush();
    assert_eq!(a.remote.stop_reason("cam"), Some(StopReason::OutOfFuel));
    pump::pump_tasks();
    assert_eq!(bundle.async_in_flight(), 0, "cancelled: the future was dropped before its shutter fired");

    // The cancelled photo never took a sequence number.
    let photo = Rc::new(RefCell::new(None));
    let got = photo.clone();
    runtime_shared::driver::spawn_detached(async move {
        *got.borrow_mut() = Some(spike_camera::take_photo(spike_camera::PhotoOptions { camera: "back".into() }).await);
    });
    pump::pump_tasks();
    pump::pump_timers();
    pump::pump_tasks();
    let photo = photo.borrow_mut().take().expect("done").expect("a photo");
    assert_eq!(photo.sequence, 1);
}

/// More async host calls in flight than the sandbox allows stops it.
#[test]
fn sandbox_quota_async_calls() {
    pump::install_executor();
    pump::install_scheduler();
    let a = app();
    a.remote.set_sandboxed("burst", REMOTE_ATTR_WASM, sandbox().limits(Limits::default().fuel(20_000_000).async_calls(8))).expect("loads");
    let realized = mount(&a, || from(&a, "burst", "spike_remoteattr::sandboxed::Burst"));
    a.h.press_labelled("burst");
    a.h.flush();
    assert_eq!(a.remote.stop_reason("burst"), Some(StopReason::Quota("async calls")));
    pump::pump_tasks();
    assert_eq!(a.remote.__bundle("burst").unwrap().async_in_flight(), 0, "the 8 it had started were cancelled");
    assert!(text(&a, &realized).contains("async calls quota"));
}

/// The default fuel's cost in time on this machine. Not a check (time
/// isn't stable on a shared machine); run it to re-measure the default
/// (`remote_host::remote::DEFAULT_FUEL`). The interpreter must be optimized
/// for a meaningful number: `--release`, or in a dev build
/// `--config 'profile.dev.package.wasmi.opt-level=3'` (and `wasmi_core`,
/// `wasmi_ir`, `wasmi_collections`), then `-- --ignored --nocapture`.
#[test]
#[ignore]
fn measure_default_fuel() {
    let a = app();
    a.remote.set_sandboxed("m", REMOTE_ATTR_WASM, Sandbox::new().host_fns(host_fns())).expect("loads");
    let _realized = mount(&a, || from(&a, "m", SPINNER));
    let start = std::time::Instant::now();
    a.h.press_labelled("spin forever");
    let ms = start.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(a.remote.stop_reason("m"), Some(StopReason::OutOfFuel));
    println!("default fuel ({}) ran out after {ms:.0} ms", remote_host::remote::DEFAULT_FUEL);
}
