//! Plugin points (`#[plugin_point]`, `#[implements]`): the app declares a
//! point in a crate it shares with its plugins (`spike-points`), and mounts
//! a bundle's implementations by name. This test crate links the points but
//! never the plugin (`spike-plugin`, embedded as `PLUGIN_WASM`): the bundle
//! is one the app has never seen.

use std::rc::Rc;

// The plugin's `Panel` builds idea-ui's components: link them, so the app
// this test plays has them to offer (nothing here names idea-ui otherwise).
extern crate idea_ui as _;

use host_mock::Harness;
use remote_host::remote::{install_empty, provides_with, ComponentSet, Options, PluginPoint, RemoteApp, Sandbox, StopReason, Unavailable};
use runtime_core::{ui, Element, IntoElement};
use runtime_scene::Realized;
use spike_points::{Changed, ChangedProps, Head, Tab, TabProps, Unoffered, UnofferedProps};
use stream_spike::{PLUGIN_WASM, REMOTE_ATTR_WASM};

fn sandbox() -> Sandbox {
    Sandbox::new().points([Tab::def(), Changed::def()])
}

fn app() -> (Harness, RemoteApp) {
    (Harness::new(), install_empty(Options::default()))
}

fn mount(h: &Harness, tree: impl FnOnce() -> Element) -> Realized<host_mock::Node> {
    let realized = h.mount(h.world.enter(tree));
    h.flush();
    realized
}

fn text(h: &Harness, realized: &Realized<host_mock::Node>) -> String {
    realized.collect_nodes().iter().map(|n| h.live_tree(*n)).collect::<Vec<_>>().join("\n")
}

fn tab(id: &str, title: runtime_world::ReadSignal<String>, picks: runtime_world::Signal<i64>) -> TabProps {
    TabProps { head: Head { id: id.into(), title: format!("head {id}") }, title, picks }
}

/// The want's "done when": an app with one point mounts two implementations
/// from a bundle it has never seen, each with the app's props — a value
/// copied, a signal read live, a signal the plugin writes.
#[test]
fn point_mounts_two_implementations_from_an_unseen_bundle() {
    let (h, plugins) = app();
    plugins.set_sandboxed("acme", PLUGIN_WASM, sandbox()).expect("loads");
    let title = h.world.enter(|| runtime_world::signal("draft".to_string()));
    let picks = h.world.enter(|| runtime_world::signal(0i64));
    let realized = mount(&h, || {
        ui! {
            view() {
                plugins.mount::<Tab>("acme", "pr", tab("7", title.read_only(), picks))
                plugins.mount::<Tab>("acme", "checks", tab("8", title.read_only(), picks))
            }
        }
    });
    let t = text(&h, &realized);
    assert!(t.contains("pr 7 sees draft"), "{t}");
    assert!(t.contains("checks for head 8: draft"), "{t}");

    title.set("final".into());
    h.flush();
    let t = text(&h, &realized);
    assert!(t.contains("pr 7 sees final") && t.contains("checks for head 8: final"), "both read the app's signal live:\n{t}");

    h.press_labelled("pr pick");
    h.press_labelled("checks pick");
    h.flush();
    assert_eq!(picks.get(), 11, "each wrote the app's signal");
    h.press_labelled("pr tap");
    h.flush();
    assert!(text(&h, &realized).contains("pr taps 1"), "the plugin's own state runs");
    assert_eq!(plugins.stop_reason("acme"), None);
}

/// A loaded bundle lists its implementations of the points the app offers
/// it, each with its name and the point's parameters as the bundle was
/// compiled against them; a point the app doesn't offer is left out.
#[test]
fn point_implementations_lists_name_and_shape() {
    let (_h, plugins) = app();
    plugins.set_sandboxed("acme", PLUGIN_WASM, sandbox()).expect("loads");
    let mut listed: Vec<(String, String)> = plugins.implementations("acme").into_iter().map(|i| (i.point, i.name)).collect();
    listed.sort();
    assert_eq!(
        listed,
        [
            ("spike_points::Changed".to_string(), "Old".to_string()),
            ("spike_points::Tab".to_string(), "checks".to_string()),
            ("spike_points::Tab".to_string(), "pr".to_string()),
        ],
        "named by the bundle (`Old` after its function); `Unoffered` left out"
    );
    let pr = plugins.implementations("acme").into_iter().find(|i| i.name == "pr").unwrap();
    let app_params: Vec<(String, String)> = Tab::params().into_iter().map(|(n, s)| (n.to_string(), s)).collect();
    let bundle_params: Vec<(String, String)> = pr.params.into_iter().map(|p| (p.name, p.shape)).collect();
    assert_eq!(bundle_params, app_params, "the bundle computed the same shape the app did");
    assert_eq!(bundle_params.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), ["head", "title", "picks"]);

    assert!(plugins.implementations("nobody").is_empty());
    let unoffered = install_empty(Options::default());
    unoffered.set_sandboxed("acme", PLUGIN_WASM, Sandbox::new()).expect("loads");
    assert!(unoffered.implementations("acme").is_empty(), "nothing offered, nothing listed");
}

/// A bundle compiled against an older version of a point (other
/// parameters) mounts the fallback with the reason, never a misread prop;
/// so do a missing name, an unoffered point and a missing bundle.
#[test]
fn point_props_shape_mismatch_falls_back() {
    let (h, plugins) = app();
    plugins.set_sandboxed("acme", PLUGIN_WASM, sandbox()).expect("loads");
    let seen: Rc<std::cell::RefCell<Vec<Unavailable>>> = Rc::default();
    let fallback = |seen: &Rc<std::cell::RefCell<Vec<Unavailable>>>| {
        let seen = seen.clone();
        move |why: &Unavailable| {
            seen.borrow_mut().push(why.clone());
            runtime_vocabulary::builders::text().content(format!("unavailable: {why}")).build()
        }
    };
    let realized = mount(&h, || {
        ui! {
            view() {
                plugins.mount::<Changed>("acme", "Old", ChangedProps { title: "t".into(), extra: 1 }).fallback(fallback(&seen))
                plugins.mount::<Unoffered>("acme", "u", UnofferedProps { title: "t".into() }).fallback(fallback(&seen))
                plugins.mount::<Changed>("acme", "nope", ChangedProps { title: "t".into(), extra: 1 }).fallback(fallback(&seen))
                plugins.mount::<Unoffered>("nobody", "u", UnofferedProps { title: "t".into() }).fallback(fallback(&seen))
            }
        }
    });
    let t = text(&h, &realized);
    assert!(!t.contains("old t"), "the old implementation never ran:\n{t}");
    assert_eq!(
        *seen.borrow(),
        [
            Unavailable::Shape { bundle: "(title: str)".into(), app: "(title: str, extra: i64)".into() },
            Unavailable::NotOffered { point: "spike_points::Unoffered".into() },
            Unavailable::NoImplementation { point: "spike_points::Changed".into(), name: "nope".into() },
            Unavailable::NoBundle { bundle: "nobody".into() },
        ]
    );
    assert!(t.contains("unavailable: the bundle was built for another version of the point"), "{t}");
    assert_eq!(plugins.stop_reason("acme"), None, "a mismatch never reaches the bundle");

    // Without a fallback, the standard error line.
    let plain = mount(&h, || plugins.mount::<Changed>("acme", "Old", ChangedProps { title: "t".into(), extra: 1 }).into_element());
    assert!(text(&h, &plain).contains("⚠ plugin `acme` `Old`: the bundle was built for another version"), "{}", text(&h, &plain));
}

/// A release bundle records the points it implements: implementing one the
/// app doesn't offer, or offers with other parameters, refuses it at load
/// with each problem named; the points it implements as offered load. The
/// records are read from the real bundle, as `idealyst build --remote` does.
#[test]
fn point_requires_checked_against_provides() {
    let requires = build_remote::requires::requires(PLUGIN_WASM).expect("the plugin's requirements");
    let tab = &requires.points["spike_points::Tab"];
    assert_eq!(tab.keys().collect::<Vec<_>>(), ["checks", "pr"]);
    let app = provides_with(&[], &[Tab::def()]);
    assert_eq!(tab["pr"], app.points["spike_points::Tab"], "the record's shape is the app's");
    assert_eq!(requires.points["spike_points::Unoffered"].keys().collect::<Vec<_>>(), ["u"]);

    let release = remote_bundle::with_requires(PLUGIN_WASM, &requires).unwrap();
    let plugins = install_empty(Options::default());
    // The plugin also builds idea-ui's components (its `Panel`), which its
    // release lists: each sandbox here allows them, so only points refuse.
    let idea_ui = || ComponentSet::crates(["idea_ui"]);
    let err = plugins
        .set_sandboxed("acme", &release, sandbox().components(idea_ui()))
        .expect_err("implements points the app doesn't offer as built");
    assert!(err.contains("plugin point `spike_points::Unoffered` (as `u`), which the app doesn't offer"), "{err}");
    assert!(err.contains("plugin point `spike_points::Changed` (`Old`): the app sends `(title: str, extra: i64)`, the bundle takes `(title: str)`"), "{err}");
    assert!(plugins.bundles().is_empty(), "nothing loaded");

    let mut only_tab = requires.clone();
    only_tab.points.retain(|point, _| point == "spike_points::Tab");
    let release = remote_bundle::with_requires(PLUGIN_WASM, &only_tab).unwrap();
    plugins
        .set_sandboxed("acme", &release, Sandbox::new().points([Tab::def()]).components(idea_ui()))
        .expect("implements only what is offered");
    // Trusted bundles are held to the loader's offered points the same way.
    let own = install_empty(Options { points: vec![Tab::def()], ..Options::default() });
    own.set("acme", &release).expect("loads under the loader's points");
    let none = install_empty(Options::default());
    assert!(none.set("acme", &release).unwrap_err().contains("`spike_points::Tab` (as `checks`)"));
}

/// Replacing the bundle remounts its implementations from the new one with
/// the same props: the app's signal keeps its value. Removed or stopped,
/// the fallback shows; set again, it mounts again.
#[test]
fn point_reload_keeps_app_signals() {
    let (h, plugins) = app();
    plugins.set_sandboxed("acme", PLUGIN_WASM, sandbox()).expect("loads");
    let title = h.world.enter(|| runtime_world::signal("kept".to_string()));
    let picks = h.world.enter(|| runtime_world::signal(0i64));
    let realized = mount(&h, || {
        plugins.mount::<Tab>("acme", "pr", tab("1", title.read_only(), picks)).fallback(|why| {
            runtime_vocabulary::builders::text().content(format!("gone: {why}")).build()
        })
    });
    h.press_labelled("pr pick");
    h.press_labelled("pr tap");
    h.flush();
    assert_eq!(picks.get(), 1);
    assert!(text(&h, &realized).contains("pr taps 1"));

    plugins.set_sandboxed("acme", PLUGIN_WASM, sandbox()).expect("reloads");
    h.flush();
    let t = text(&h, &realized);
    assert!(t.contains("pr 1 sees kept") && t.contains("pr taps 0"), "remounted from the new bundle:\n{t}");
    h.press_labelled("pr pick");
    h.flush();
    assert_eq!(picks.get(), 2, "the app's signal carried over, and the new bundle writes it");

    assert!(plugins.remove("acme"));
    h.flush();
    assert!(text(&h, &realized).contains("gone: no bundle `acme` is installed"), "{}", text(&h, &realized));
    plugins.set_sandboxed("acme", PLUGIN_WASM, sandbox()).expect("set again");
    h.flush();
    assert!(text(&h, &realized).contains("pr 1 sees kept"), "{}", text(&h, &realized));
}

/// An implementation mounted before its bundle is installed mounts once it
/// is: a plugin downloaded after the screen that shows it.
#[test]
fn point_mounts_when_its_bundle_arrives() {
    let (h, plugins) = app();
    let title = h.world.enter(|| runtime_world::signal("late".to_string()));
    let picks = h.world.enter(|| runtime_world::signal(0i64));
    let realized = mount(&h, || plugins.mount::<Tab>("acme", "pr", tab("2", title.read_only(), picks)).into_element());
    assert!(text(&h, &realized).contains("no bundle `acme` is installed"), "{}", text(&h, &realized));
    plugins.set_sandboxed("acme", PLUGIN_WASM, sandbox()).expect("loads");
    h.flush();
    assert!(text(&h, &realized).contains("pr 2 sees late"), "{}", text(&h, &realized));
}

/// A stopped bundle's implementations show why in their place, through the
/// fallback; the app's signals are untouched.
#[test]
fn point_falls_back_when_its_bundle_stops() {
    let (h, plugins) = app();
    plugins.set_sandboxed("acme", PLUGIN_WASM, sandbox()).expect("loads");
    let title = h.world.enter(|| runtime_world::signal("x".to_string()));
    let picks = h.world.enter(|| runtime_world::signal(0i64));
    let realized = mount(&h, || {
        plugins.mount::<Tab>("acme", "pr", tab("3", title.read_only(), picks)).fallback(|why| {
            let stopped = matches!(why, Unavailable::Stopped(StopReason::Panic(_)));
            runtime_vocabulary::builders::text().content(format!("stopped {stopped}: {why}")).build()
        })
    });
    h.press_labelled("pr boom");
    h.flush();
    assert!(text(&h, &realized).contains("stopped true: the bundle was stopped: pr exploded"), "{}", text(&h, &realized));
    title.set("y".into());
    h.flush();
    assert_eq!(picks.get(), 0);
}

/// The points a bundle implements don't make it serve the app's own remote
/// components, and a trusted bundle may implement points beside them.
#[test]
fn point_bundle_lists_nothing_it_does_not_implement() {
    let host_fns = vec![
        spike_camera::battery_level::export(),
        spike_camera::take_photo::export(),
        spike_remoteattr::mount_nested::export(),
        spike_remoteattr::mood_says::export(),
    ];
    let own = install_empty(Options { host_fns, points: vec![Tab::def()], ..Options::default() });
    own.set("remote", REMOTE_ATTR_WASM).expect("loads");
    assert!(own.implementations("remote").is_empty(), "a bundle without implementations lists none");
    assert!(own.provides("spike_remoteattr::Greeting"));
}
