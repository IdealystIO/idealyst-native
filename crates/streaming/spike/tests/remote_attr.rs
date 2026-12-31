//! `#[component(remote)]` end to end. `spike-remoteattr`'s `Greeting` is
//! linked here natively — where the macro made it a stub — and its wasm
//! build is the bundle the stub mounts from. A `ui!` call site in app code
//! is all the app writes.

use host_mock::Harness;
use runtime_shared::ViewportSize;
use runtime_vocabulary::viewport::viewport_ctx;
use runtime_core::{ui, Element};
use runtime_world::{signal, Signal};
use spike_remoteattr::Greeting;
use stream_spike::REMOTE_ATTR_WASM;

struct App {
    h: Harness,
    count: Signal<i64>,
    likes: Signal<i64>,
    remote: remote_host::remote::RemoteApp,
}

fn app() -> App {
    let remote = remote_host::remote::install_with(REMOTE_ATTR_WASM, camera()).expect("bundle loads");
    let h = Harness::new();
    let (count, likes) = h.world.enter(|| (signal(1i64), signal(0i64)));
    App { h, count, likes, remote }
}

fn tree(a: &App) -> Element {
    let (count, likes) = (a.count, a.likes);
    a.h.world.enter(|| ui! { Greeting(name = "ada".to_string(), count = count.read_only(), likes = likes) })
}

fn text(a: &App, realized: &runtime_scene::Realized<host_mock::Node>) -> String {
    realized.collect_nodes().iter().map(|n| a.h.live_tree(*n)).collect::<Vec<_>>().join("\n")
}

#[test]
fn a_remote_component_mounts_from_its_bundle_with_the_apps_state() {
    let a = app();
    let realized = a.h.mount(tree(&a));
    a.h.flush();
    let t = text(&a, &realized);
    for want in ["hello ada", "count 1", "taps 0"] {
        assert!(t.contains(want), "missing {want:?}:\n{t}");
    }

    // The app's signal, read live by the bundle.
    a.count.set(7);
    a.h.flush();
    assert!(text(&a, &realized).contains("count 7"));

    // Bundle state, and a bundle write to the app's signal.
    let presses = a.h.shared.button_presses.borrow().clone();
    presses[0]();
    presses[1]();
    presses[1]();
    a.h.flush();
    assert!(text(&a, &realized).contains("taps 1"));
    assert_eq!(a.likes.get(), 2, "the bundle wrote the app's signal");
}

/// A reload remounts every mounted remote component from the new bundle.
#[test]
fn reloading_the_bundle_remounts_the_component() {
    let a = app();
    let realized = a.h.mount(tree(&a));
    a.h.flush();
    let presses = a.h.shared.button_presses.borrow().clone();
    presses[0]();
    a.h.flush();
    assert!(text(&a, &realized).contains("taps 1"));

    a.remote.reload(REMOTE_ATTR_WASM).expect("reloads");
    a.h.flush();
    let t = text(&a, &realized);
    assert!(t.contains("taps 0"), "remounted from the new bundle, with fresh bundle state:\n{t}");
    assert!(t.contains("count 1"), "app state survives the reload:\n{t}");
}

/// Reloading frees the replaced bundle's compiled code once its trees are
/// gone. wasmi's `Engine` keeps every function it compiled until the engine
/// drops, so a loader sharing one engine across reloads kept each old
/// bundle's code (~750 KB per reload of the showcase) for the app's life.
#[test]
fn regression_a_reload_frees_the_replaced_bundles_code() {
    let a = app();
    let realized = a.h.mount(tree(&a));
    a.h.flush();
    let old = a.remote.__engine();
    a.remote.reload(REMOTE_ATTR_WASM).expect("reloads");
    a.h.flush();
    // The old tree is gone; the handlers the mock kept would still own it.
    a.h.forget_handlers();
    assert!(old.upgrade().is_none(), "the replaced bundle's engine (and its compiled code) is still alive");
    assert!(a.remote.__engine().upgrade().is_some(), "the current bundle's engine lives");
    drop(realized);
}

/// Unmounting releases the props' exports: the app's signals are no longer
/// read by anything.
#[test]
fn unmounting_releases_the_props() {
    let a = app();
    let realized = a.h.mount(tree(&a));
    a.h.flush();
    assert!(a.count.subscriber_count() > 0);
    drop(realized);
    a.h.flush();
    a.h.forget_handlers();
    assert_eq!(a.count.subscriber_count(), 0);
    assert_eq!(runtime_world::remote::pending_scopes(), 0);
}

/// A bundle that does not define the component the app asks for shows the
/// failure in its place.
#[test]
fn a_bundle_without_the_component_shows_an_error() {
    let a = app();
    a.remote.reload(stream_spike::KERNEL_GUEST_WASM).expect("loads");
    let realized = a.h.mount(tree(&a));
    a.h.flush();
    let t = text(&a, &realized);
    assert!(
        t.contains("remote component `Greeting`") && t.contains("no installed bundle provides `spike_remoteattr::Greeting`"),
        "{t}"
    );
}

/// A loader can hold several named bundles; a remote component mounts from
/// the one that exports it, and an unrelated bundle's arrival doesn't
/// touch it.
#[test]
fn named_bundles_route_each_component_and_replace_independently() {
    let remote = remote_host::remote::install_empty(remote_host::remote::Options { host_fns: camera(), ..Default::default() });
    let h = Harness::new();
    let (count, likes) = h.world.enter(|| (signal(1i64), signal(0i64)));
    let a = App { h, count, likes, remote };
    let realized = a.h.mount(tree(&a));
    a.h.flush();
    assert!(text(&a, &realized).contains("no installed bundle provides `spike_remoteattr::Greeting`"));

    // A bundle without it changes nothing; the one with it mounts it.
    a.remote.set("kernel", stream_spike::KERNEL_GUEST_WASM).expect("loads");
    a.h.flush();
    assert!(text(&a, &realized).contains("no installed bundle provides"));
    a.remote.set("greeting", REMOTE_ATTR_WASM).expect("loads");
    a.h.flush();
    assert!(text(&a, &realized).contains("hello ada"), "{}", text(&a, &realized));
    assert!(a.remote.provides("spike_remoteattr::Greeting"));
    assert_eq!(a.remote.bundles(), ["kernel", "greeting"]);

    // Bundle state survives another bundle being replaced...
    let presses = a.h.shared.button_presses.borrow().clone();
    presses[0]();
    a.h.flush();
    assert!(text(&a, &realized).contains("taps 1"));
    a.remote.set("kernel", stream_spike::KERNEL_GUEST_WASM).expect("reloads");
    a.h.flush();
    assert!(text(&a, &realized).contains("taps 1"), "replacing another bundle remounted it:
{}", text(&a, &realized));
    // ...and starts over when its own is.
    a.remote.set("greeting", REMOTE_ATTR_WASM).expect("reloads");
    a.h.flush();
    assert!(text(&a, &realized).contains("taps 0"), "{}", text(&a, &realized));

    // Removed: it is missing again.
    assert!(a.remote.remove("greeting"));
    a.h.flush();
    assert!(text(&a, &realized).contains("no installed bundle provides"), "{}", text(&a, &realized));
    assert!(!a.remote.remove("greeting"));
}

/// With a missing-component hook, a component no bundle provides holds an
/// empty place (no error) and names itself, so the app can fetch its
/// bundle; it mounts once one is set.
#[test]
fn a_missing_component_asks_for_its_bundle_and_mounts_when_it_arrives() {
    let remote = remote_host::remote::install_empty(remote_host::remote::Options { host_fns: camera(), ..Default::default() });
    let asked = std::rc::Rc::new(std::cell::RefCell::new(Vec::<String>::new()));
    let log = asked.clone();
    remote.on_missing(move |c| log.borrow_mut().push(c.to_string()));
    let h = Harness::new();
    let (count, likes) = h.world.enter(|| (signal(1i64), signal(0i64)));
    let a = App { h, count, likes, remote };
    let realized = a.h.mount(tree(&a));
    a.h.flush();
    assert_eq!(*asked.borrow(), ["spike_remoteattr::Greeting"]);
    let t = text(&a, &realized);
    assert!(!t.contains("⚠") && !t.contains("hello"), "an empty placeholder:
{t}");

    a.remote.set("greeting", REMOTE_ATTR_WASM).expect("loads");
    a.h.flush();
    assert!(text(&a, &realized).contains("hello ada"), "{}", text(&a, &realized));
    assert_eq!(asked.borrow().len(), 1, "not asked again once provided");
}

/// Regression: a remote component's mount export was named after the
/// component alone (`__idealyst_remote_Greeting`), so two remote components
/// sharing a name in different modules collided in the bundle (a duplicate
/// symbol). Exports are keyed by path now, and each mounts its own body.
#[test]
fn regression_same_named_remote_components_in_different_modules_coexist() {
    use spike_remoteattr::elsewhere::Greeting as ElsewhereGreeting;
    let a = app();
    let (count, likes) = (a.count, a.likes);
    let realized = a.h.mount(a.h.world.enter(|| {
        ui! {
            view() {
                Greeting(name = "ada".to_string(), count = count.read_only(), likes = likes)
                ElsewhereGreeting(name = "bo".to_string())
            }
        }
    }));
    a.h.flush();
    let t = text(&a, &realized);
    assert!(t.contains("hello ada") && t.contains("elsewhere: bo"), "{t}");
}

/// Regression: setting an app component's prop of a type that can't cross
/// PANICKED in the bundle (`send`), which stopped the whole bundle and
/// replaced every remote component with the message. Only the component
/// using it fails now; its siblings from the same bundle keep running.
#[test]
fn regression_an_unsupported_prop_fails_only_its_component() {
    use spike_remoteattr::UsesOpaque;
    let a = app();
    let (count, likes) = (a.count, a.likes);
    let realized = a.h.mount(a.h.world.enter(|| {
        ui! {
            view() {
                Greeting(name = "ada".to_string(), count = count.read_only(), likes = likes)
                UsesOpaque()
            }
        }
    }));
    a.h.flush();
    // A stopped bundle replaces every component on the next flush.
    a.h.flush();
    let t = text(&a, &realized);
    assert!(t.contains("remote component `UsesOpaque`") && t.contains("NotRemote"), "{t}");
    assert!(t.contains("hello ada"), "the bundle still runs: {t}");
}

/// Regression: mounting a remote component while its bundle was mid-call
/// (app code a bundle callback runs — here a host function — rendering a
/// remote component) PANICKED: the mount borrowed the bundle's store, which
/// the in-flight call holds. Mounts go through the call's `Caller` now.
#[test]
fn regression_a_mount_while_the_bundle_is_mid_call_works() {
    use std::cell::RefCell;
    use std::rc::Rc;
    use remote_host::kernel::KernelBundle;
    let fns = camera();
    let bundle = Rc::new(KernelBundle::load_with(&remote_host::remote::engine(), REMOTE_ATTR_WASM, &fns).expect("loads"));
    let h = Harness::new();
    let nested: Rc<RefCell<Option<Result<String, String>>>> = Rc::default();
    let (b, out) = (bundle.clone(), nested.clone());
    spike_remoteattr::ON_NESTED.with(|f| {
        *f.borrow_mut() = Some(Rc::new(move || {
            let args = runtime_vocabulary::remote::to_bytes(&"nested".to_string());
            let mounted = b
                .mount_remote("__idealyst_remote_spike_remoteattr::elsewhere::Greeting", &args)
                .map(|_| "mounted".to_string())
                .map_err(|e| e.to_string());
            *out.borrow_mut() = Some(mounted);
        }))
    });
    let (args, _keep, _after) = nester_args(&h);
    let realized = h.mount(h.world.enter(|| bundle.mount_remote(NESTER, &args)).expect("mounts"));
    h.flush();
    h.press_labelled("nest");
    assert_eq!(nested.borrow().clone(), Some(Ok("mounted".to_string())));
    assert!(bundle.poisoned().is_none());
    spike_remoteattr::ON_NESTED.with(|f| *f.borrow_mut() = None);
    drop(realized);
}

const NESTER: &str = "__idealyst_remote_spike_remoteattr::Nester";

/// `Nester`'s props, as `__mount_remote` sends them: its `after` signal.
fn nester_args(
    h: &Harness,
) -> (Vec<u8>, runtime_vocabulary::remote::host::Keep, runtime_world::Signal<i64>) {
    let after = h.world.enter(|| runtime_world::signal(0i64));
    let (mut args, mut keep) = (Vec::new(), runtime_vocabulary::remote::host::Keep::new());
    runtime_vocabulary::remote::RemoteProp::send(&after, &mut args, &mut keep);
    (args, keep, after)
}

/// Regression: a bundle stopped DURING one of its own calls (a call back
/// into it, made from that call, trapped) kept running: the outer frame
/// resumed when the inner call returned, and went on driving the app's
/// graph after its panic. A stopped bundle's requests are refused now, and
/// the call it was stopped in traps on return.
#[test]
fn regression_a_bundle_stopped_mid_call_makes_no_more_requests() {
    use std::rc::Rc;
    use remote_host::kernel::KernelBundle;
    let bundle = Rc::new(KernelBundle::load_with(&remote_host::remote::engine(), REMOTE_ATTR_WASM, &camera()).expect("loads"));
    let h = Harness::new();
    let b = bundle.clone();
    spike_remoteattr::ON_NESTED.with(|f| {
        // A nested mount with props that don't decode: it traps, inside
        // `Nester`'s call, and stops the bundle.
        *f.borrow_mut() = Some(Rc::new(move || {
            assert!(b.mount_remote("__idealyst_remote_spike_remoteattr::Greeting", &[0xff]).is_err());
        }))
    });
    let (args, _keep, after) = nester_args(&h);
    let realized = h.mount(h.world.enter(|| bundle.mount_remote(NESTER, &args)).expect("mounts"));
    h.flush();
    h.press_labelled("nest");
    h.flush();
    assert!(bundle.poisoned().is_some(), "the nested trap stopped it");
    assert_eq!(after.peek(), 0, "the stopped bundle's handler never wrote the app's signal");
    spike_remoteattr::ON_NESTED.with(|f| *f.borrow_mut() = None);
    drop(realized);
}

/// The remote component renders an APP component (`Panel`, not `remote`):
/// the bundle imports the app's copy by name, and every prop crosses.
#[test]
fn a_remote_component_uses_an_app_component_with_live_props() {
    let a = app();
    let realized = a.h.mount(tree(&a));
    a.h.flush();
    let t = text(&a, &realized);
    for want in ["panel of ada", "panel sees 0", "panel edit draft", "bundle child sees draft"] {
        assert!(t.contains(want), "missing {want:?}:\n{t}");
    }
    let presses = a.h.shared.button_presses.borrow().clone();
    // Greeting: tap, like; Panel (the app's own code): reset, app edits.
    assert_eq!(presses.len(), 4, "{t}");

    // Bundle state the app component reads natively (the signal was promoted).
    presses[0]();
    presses[0]();
    a.h.flush();
    let t = text(&a, &realized);
    assert!(t.contains("taps 2") && t.contains("panel sees 2"), "{t}");

    // The app component calls back into the bundle.
    presses[2]();
    a.h.flush();
    let t = text(&a, &realized);
    assert!(t.contains("taps 0") && t.contains("panel sees 0"), "{t}");

    // The app component writes a signal the bundle created; the bundle's own
    // text (the children it passed in) follows.
    presses[3]();
    a.h.flush();
    let t = text(&a, &realized);
    assert!(t.contains("panel edit from app") && t.contains("bundle child sees from app"), "{t}");
}

/// The app component's body is the app's: it is registered for import, and
/// the bundle does not carry it.
#[test]
fn app_components_are_registered_for_import() {
    let names = runtime_vocabulary::remote::host::app_component_names();
    assert!(names.contains(&"spike_remoteattr::Panel"), "{names:?}");
    assert!(!names.contains(&"spike_remoteattr::Greeting"), "a remote component is not an import: {names:?}");
}

/// Regression: wasmi's tail-call dispatch keeps the native stack flat only
/// if LLVM turns every handler call into a sibling call, which depends on
/// how wasmi and its dependencies are compiled — with wasmi at opt-level 3
/// it grew the stack per interpreted instruction, and a large bundle
/// overflowed a 2 MB thread mid-mount. `remote-host` uses portable (loop)
/// dispatch, which never grows the stack. The thread is sized explicitly so
/// the test does not depend on RUST_MIN_STACK or the harness default.
///
/// The workload is the heaviest the bridged design runs: a remote component
/// importing an app component, promoting two signals, and re-rendering
/// through both kernels on every update.
#[test]
fn regression_bundle_runs_on_a_2mb_thread() {
    std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(|| {
            let a = app();
            let realized = a.h.mount(tree(&a));
            a.h.flush();
            let presses = a.h.shared.button_presses.borrow().clone();
            for i in 0..50 {
                a.count.set(i);
                presses[0]();
                a.h.flush();
            }
            let t = text(&a, &realized);
            assert!(t.contains("count 49") && t.contains("panel sees 50"), "{t}");
        })
        .unwrap()
        .join()
        .expect("mount + updates on a 2 MB thread");
}

// ---- containment: a panicking bundle never takes the app down ----

use spike_remoteattr::Fragile;

/// `Greeting` and `Fragile`, both from the bundle, next to app-owned text.
fn fragile_tree(a: &App, trigger: Signal<i64>) -> Element {
    let (count, likes) = (a.count, a.likes);
    a.h.world.enter(|| {
        ui! {
            view() {
                text { "app count {count}" }
                Greeting(name = "ada".to_string(), count = count.read_only(), likes = likes)
                Fragile(trigger = trigger.read_only())
            }
        }
    })
}

/// Regression: a panic in a bundle's press handler trapped the
/// interpreter, and the trap became a panic in the app — one bad handler in
/// a downloaded component crashed the whole app. Now the trap POISONS the
/// bundle: the handler's call answers nothing, and on the next flush every
/// component from that bundle shows the panic message in its place, while
/// the app's own UI keeps working.
#[test]
fn regression_a_panicking_handler_stops_the_bundle_not_the_app() {
    let a = app();
    let trigger = a.h.world.enter(|| runtime_world::signal(0i64));
    let realized = a.h.mount(fragile_tree(&a, trigger));
    a.h.flush();
    let t = text(&a, &realized);
    assert!(t.contains("hello ada") && t.contains("fragile sees 0"), "{t}");

    let presses = a.h.shared.button_presses.borrow().clone();
    let boom = presses.last().expect("Fragile's button").clone();
    boom();
    a.h.flush();

    let t = text(&a, &realized);
    assert!(t.contains("remote component `Greeting`") && t.contains("remote component `Fragile`"), "{t}");
    assert!(t.contains("boom pressed"), "the bundle's own panic message is shown: {t}");
    assert!(!t.contains("hello ada"), "the poisoned bundle's tree is gone: {t}");

    // The app is fine: its own state and UI keep updating.
    a.count.set(41);
    a.h.flush();
    assert!(text(&a, &realized).contains("app count 41"));
    // Handlers still held by the backend are inert, not crashes.
    for p in &presses {
        p();
    }
    a.h.flush();
}

/// Regression: a handler that trapped inside the bundle's
/// `collect_owned(|| untrack(..))` left both frames open in the APP's
/// kernel (a wasm panic runs no destructors, so the bundle never made the
/// end calls): the app went on collecting its own new signals into a scope
/// nobody owned.
#[test]
fn regression_a_trap_mid_scope_leaves_the_apps_kernel_frames_closed() {
    let a = app();
    let trigger = a.h.world.enter(|| runtime_world::signal(0i64));
    let realized = a.h.mount(fragile_tree(&a, trigger));
    a.h.flush();
    assert!(!runtime_world::in_collector());
    a.h.press_labelled("trap in scope");
    assert!(!runtime_world::in_collector(), "the bundle's abandoned collector was closed");
    a.h.flush();
    assert!(text(&a, &realized).contains("trapped in scope"), "and the bundle was stopped");
    // The app's own creations are top-level again: not swept into the
    // abandoned scope.
    let mine = a.h.world.enter(|| runtime_world::signal(1u8));
    assert!(mine.is_alive());
    a.count.set(3);
    a.h.flush();
    assert!(text(&a, &realized).contains("app count 3"));
}

/// Regression: a bundle's INVALID kernel requests panicked the APP (in an
/// app built with `panic = "abort"`, that ends it): a signal created
/// outside any world, a frame ended that was never begun, a write to a
/// slot never exported to it, a handle call that does not decode. Each now
/// stops the bundle that made it, as a panic in it would, and the app
/// carries on.
#[test]
fn regression_a_bundles_invalid_requests_stop_it_not_the_app() {
    for (label, expected) in [
        ("signal outside a world", "outside World::enter"),
        ("unbalanced pop", "never began"),
        ("stage foreign", "was not exported to it"),
        ("garbled handle call", "a handle call does not decode"),
    ] {
        let a = app();
        let count = a.count;
        let realized = a.h.mount(a.h.world.enter(|| {
            ui! {
                view() {
                    text { "app count {count}" }
                    spike_remoteattr::Rogue()
                }
            }
        }));
        a.h.flush();
        a.h.press_labelled(label);
        a.h.flush();
        let t = text(&a, &realized);
        assert!(t.contains("remote component `Rogue`") && t.contains(expected), "{label}: {t}");
        a.count.set(5);
        a.h.flush();
        assert!(text(&a, &realized).contains("app count 5"), "{label}: the app carries on");
    }
}

/// Regression: host-function arguments that did not decode panicked the
/// app (the generated call `panic!`ed); they are an `Err` now, which traps
/// — and stops — the bundle that sent them.
#[test]
fn regression_undecodable_host_fn_arguments_are_an_error_not_a_panic() {
    use runtime_vocabulary::remote::host_fn::HostFnKind;
    match spike_camera::take_photo::export().kind {
        HostFnKind::Async(call) => {
            let err = call(vec![0xff; 2]).err().expect("refused");
            assert!(err.contains("take_photo") && err.contains("does not decode"), "{err}");
        }
        _ => panic!("take_photo is async"),
    }
}

/// The same for a panic inside a bundle EFFECT, which runs in the app's
/// flush: the flush completes, the bundle is stopped.
#[test]
fn regression_a_panicking_effect_stops_the_bundle_not_the_app() {
    let a = app();
    let trigger = a.h.world.enter(|| runtime_world::signal(0i64));
    let realized = a.h.mount(fragile_tree(&a, trigger));
    a.h.flush();
    trigger.set(13);
    a.h.flush();
    let t = text(&a, &realized);
    assert!(t.contains("unlucky trigger") && t.contains("remote component `Greeting`"), "{t}");
    a.count.set(7);
    a.h.flush();
    assert!(text(&a, &realized).contains("app count 7"));
}

/// Regression: a bundle a reload REPLACED could still panic late (here a
/// handler from its old tree, which the mock backend keeps), and its
/// poison listener still bumped the shared generation — remounting every
/// component of the CURRENT bundle, throwing away their state. Only the
/// current bundle's panic remounts now.
#[test]
fn regression_a_replaced_bundles_late_panic_leaves_the_current_one_alone() {
    let a = app();
    let trigger = a.h.world.enter(|| runtime_world::signal(0i64));
    let realized = a.h.mount(fragile_tree(&a, trigger));
    a.h.flush();
    let old_boom = a.h.shared.button_presses.borrow().last().expect("Fragile's boom").clone();
    let before = a.remote.__generation();
    a.remote.reload(REMOTE_ATTR_WASM).expect("reloads");
    // Before the remount flush the old tree — and its bundle — are still
    // live: the window a late panic of the replaced bundle falls in.
    old_boom();
    a.h.flush();
    assert_eq!(a.remote.__generation(), before + 1, "the reload's remount only, not another for the old bundle");
    let t = text(&a, &realized);
    assert!(t.contains("hello ada") && !t.contains("boom pressed"), "{t}");
}

/// A fresh bundle brings a poisoned app back: reloading remounts every
/// remote component from it.
#[test]
fn reloading_after_a_panic_recovers() {
    let a = app();
    let trigger = a.h.world.enter(|| runtime_world::signal(0i64));
    let realized = a.h.mount(fragile_tree(&a, trigger));
    a.h.flush();
    let boom = a.h.shared.button_presses.borrow().last().unwrap().clone();
    boom();
    a.h.flush();
    assert!(text(&a, &realized).contains("boom pressed"));

    a.remote.reload(REMOTE_ATTR_WASM).expect("reloads");
    a.h.flush();
    let t = text(&a, &realized);
    assert!(t.contains("hello ada") && t.contains("fragile sees 0") && !t.contains("boom pressed"), "{t}");
}

// ---- #[host_fn]: remote code calling native functions ----

use spike_remoteattr::Snapshot;

/// The app's allowlist of host functions bundles may call: the camera
/// SDK's `#[host_fn]` records.
fn camera() -> Vec<runtime_vocabulary::remote::HostFnDef> {
    vec![
        spike_camera::battery_level::export(),
        spike_camera::take_photo::export(),
        // The fixture's own (`Nester`'s, `SlyCall`'s).
        spike_remoteattr::mount_nested::export(),
        spike_remoteattr::mood_says::export(),
    ]
}

fn snapshot_tree(a: &App) -> Element {
    a.h.world.enter(|| ui! { Snapshot() })
}

/// A sync host function answers inline; an async one runs the app's real
/// future (here the fake camera's shutter timer, hand-pumped) and its
/// result reaches the bundle's `spawn_then`.
#[test]
fn a_remote_component_calls_sync_and_async_host_functions() {
    host_mock::pump::install_executor();
    host_mock::pump::install_scheduler();
    let a = app();
    let realized = a.h.mount(snapshot_tree(&a));
    a.h.flush();
    let t = text(&a, &realized);
    assert!(t.contains("battery 0.87") && t.contains("photo none"), "{t}");

    let shoot = a.h.shared.button_presses.borrow().last().unwrap().clone();
    shoot();
    host_mock::pump::pump_tasks();
    host_mock::pump::pump_timers();
    host_mock::pump::pump_tasks();
    a.h.flush();
    let t = text(&a, &realized);
    assert!(t.contains("photo #1 4032x3024"), "{t}");
}

/// A bundle calling a host function the app didn't allow is refused at
/// load, naming it — before any of its code runs.
#[test]
fn a_bundle_calling_an_unlisted_host_function_is_refused_at_load() {
    let err = remote_host::remote::install_with(REMOTE_ATTR_WASM, vec![spike_camera::battery_level::export()])
        .err()
        .expect("refused");
    assert!(err.contains("spike_camera::take_photo") && !err.contains("battery_level"), "{err}");
}

/// A host function whose signature changed since the bundle was built is
/// refused at load too.
#[test]
fn a_host_function_with_a_changed_signature_is_refused_at_load() {
    let mut drifted = spike_camera::take_photo::export();
    drifted.schema ^= 1;
    let err = remote_host::remote::install_with(
        REMOTE_ATTR_WASM,
        vec![
            spike_camera::battery_level::export(),
            drifted,
            spike_remoteattr::mount_nested::export(),
            spike_remoteattr::mood_says::export(),
        ],
    )
        .err()
        .expect("refused");
    assert!(err.contains("spike_camera::take_photo"), "{err}");
}

/// A bundle built before bundles reported their codec version (here: the
/// real bundle with that export renamed away) is refused at load with an
/// error that says to rebuild it — it would encode lists of numbers in the
/// old per-element format, which the app would misread.
#[test]
fn a_bundle_without_a_codec_version_is_refused_at_load() {
    let name = b"idealyst_ui_codec_version";
    let mut wasm = REMOTE_ATTR_WASM.to_vec();
    let at = wasm.windows(name.len()).position(|w| w == name).expect("the bundle exports its codec version");
    wasm[at + name.len() - 1] = b'X';
    let err = remote_host::remote::install_with(&wasm, camera()).err().expect("refused");
    assert!(err.contains("codec version 1 (unreported)") && err.contains("rebuild the bundle"), "{err}");
}

/// A photo still in flight when its bundle is stopped (it panicked) is
/// simply dropped: the app's future completes, and its result has nowhere
/// to go — no call into the poisoned bundle, no panic.
#[test]
fn a_host_result_for_a_stopped_bundle_is_dropped() {
    host_mock::pump::install_executor();
    host_mock::pump::install_scheduler();
    let a = app();
    let trigger = a.h.world.enter(|| runtime_world::signal(0i64));
    let realized = a.h.mount(a.h.world.enter(|| ui! { view() { Snapshot() Fragile(trigger = trigger.read_only()) } }));
    a.h.flush();
    let presses = a.h.shared.button_presses.borrow().clone();
    (presses[0])(); // shoot
    a.h.press_labelled("boom"); // the bundle is stopped
    host_mock::pump::pump_tasks();
    host_mock::pump::pump_timers();
    host_mock::pump::pump_tasks();
    a.h.flush();
    let t = text(&a, &realized);
    assert!(t.contains("boom pressed") && !t.contains("photo #"), "{t}");
}

// ---- refs over the wasm transport ----

/// A remote component's ref reaches the app's real handle over the
/// `idealyst_ui.handle_call` import: its button focuses and types into a
/// text input the app mounted. Unmounting releases the app's entry.
#[test]
fn a_remote_components_ref_drives_the_apps_handle() {
    let a = app();
    host_mock::take_handle_log();
    let realized = a.h.mount(a.h.world.enter(|| ui! { spike_remoteattr::Focuser() }));
    a.h.flush();
    assert_eq!(runtime_vocabulary::remote::handles::held_handles(), 1);
    let press = a.h.shared.button_presses.borrow().last().unwrap().clone();
    press();
    a.h.flush();
    let calls = host_mock::take_handle_log();
    assert_eq!(calls.len(), 2, "{calls:?}");
    assert!(calls[0].starts_with("focus n") && calls[1].starts_with("insert_text \"from the bundle\""), "{calls:?}");
    drop(press);
    drop(realized);
    a.h.flush();
    a.h.forget_handlers();
    assert_eq!(runtime_vocabulary::remote::handles::held_handles(), 0, "the handle went with its tree");
    assert_eq!(runtime_vocabulary::remote::host::live_trees(), 0);
}


// ---- navigation: remote screens inside an app navigator ----

/// The app's stack navigator; its home screen is the REMOTE `Navigating`,
/// handed the navigator's handle as a prop; the detail screen is the app's.
fn navigator_app(a: &App) -> Element {
    use runtime_core::primitives::navigator::Route;
    use runtime_vocabulary::builders::{stack_navigator, text as text_b};
    use spike_remoteattr::{ItemId, Navigating, DETAIL};
    const HOME: Route = Route::new("home", "/");
    a.h.world.enter(|| {
        let nav = runtime_core::Ref::<runtime_vocabulary::prims::NavHandle>::new();
        stack_navigator(&HOME)
            .screen(HOME, move |()| ui! { Navigating(nav = nav) })
            .screen(DETAIL, |ItemId(id)| text_b().content(format!("detail {id}")).build())
            .on_handle(move |h| nav.fill(h))
            .build()
    })
}

fn screen_texts(a: &App) -> String {
    a.h.live_roots().iter().map(|n| a.h.live_tree(*n)).collect::<Vec<_>>().join("\n")
}

/// A remote screen drives the app's navigator: a typed push (its params
/// rebuilt by the app from the url `/items/7`), a pop, and a route link.
#[test]
fn a_remote_screen_navigates_the_apps_navigator() {
    let a = app();
    let realized = a.h.mount(navigator_app(&a));
    a.h.flush();
    let t = screen_texts(&a);
    assert!(t.contains("remote home"), "{t}");

    let presses = a.h.shared.button_presses.borrow().clone();
    presses[0](); // push 7
    a.h.flush();
    let t = screen_texts(&a);
    assert!(t.contains("detail 7"), "the app built its screen from the remote push:\n{t}");

    presses[1](); // pop
    a.h.flush();
    let t = screen_texts(&a);
    assert!(!t.contains("detail 7"), "{t}");

    (a.h.link_activation(0))(); // the remote route link
    a.h.flush();
    let t = screen_texts(&a);
    assert!(t.contains("detail 9"), "the remote link's typed route resolved in the app:\n{t}");

    // The app component the remote screen handed its `nav` to pops it.
    (a.h.shared.button_presses.borrow()[2].clone())(); // "app back"
    a.h.flush();
    let t = screen_texts(&a);
    assert!(!t.contains("detail 9") && t.contains("remote home"), "{t}");
    drop(presses);
    drop(realized);
    a.h.flush();
    a.h.forget_handlers();
    assert_eq!(runtime_vocabulary::remote::handles::held_handles(), 0);
}

// ---- navigation: a navigator DEFINED in a remote component ----

/// What a run showed after each step: every text, without node ids.
fn nav_steps(remote: bool) -> Vec<String> {
    let a = app();
    let tree = a.h.world.enter(|| if remote { ui! { spike_remoteattr::RemoteNavApp() } } else { ui! { spike_remoteattr::NativeNavApp() } });
    let realized = a.h.mount(tree);
    a.h.flush();
    let shown = |a: &App| {
        let mut texts: Vec<String> = screen_texts(a)
            .lines()
            .filter_map(|l| l.split_once(" text ").map(|(_, t)| t.to_string()))
            .collect();
        texts.sort();
        texts.join(" | ")
    };
    let mut steps = vec![shown(&a)];
    let press = |a: &App, label: &str| {
        let i = ["back", "push 7"].iter().position(|l| *l == label).unwrap();
        (a.h.shared.button_presses.borrow()[i].clone())();
        a.h.flush();
    };
    press(&a, "push 7");
    steps.push(shown(&a));
    press(&a, "back");
    steps.push(shown(&a));
    (a.h.link_activation(0))();
    a.h.flush();
    steps.push(shown(&a));
    drop(realized);
    a.h.flush();
    a.h.forget_handlers();
    steps.push(format!("held {} live {}", runtime_vocabulary::remote::handles::held_handles(), runtime_vocabulary::remote::host::live_trees()));
    steps
}

/// A stack navigator defined INSIDE a remote component — its screens,
/// typed params, layout and chrome options in the bundle, the navigator
/// machinery in the app — shows exactly what the same navigator compiled
/// into the app shows, through a typed push, a pop and a route link.
#[test]
fn a_navigator_defined_in_a_remote_component_behaves_like_the_native_one() {
    let native = nav_steps(false);
    let remote = nav_steps(true);
    assert_eq!(remote, native);
    assert!(native[0].contains("depth 1 back false title -") && native[0].contains("home"), "{native:?}");
    assert!(native[1].contains("item 7") && native[1].contains("depth 2 back true title Item"), "{native:?}");
    assert!(native[2].contains("depth 1 back false"), "{native:?}");
    assert!(native[3].contains("item 4"), "{native:?}");
    assert_eq!(native[4], "held 0 live 0");
}

fn tab_steps(remote: bool) -> Vec<String> {
    let a = app();
    let tree = a.h.world.enter(|| if remote { ui! { spike_remoteattr::RemoteTabs() } } else { ui! { spike_remoteattr::NativeTabs() } });
    let realized = a.h.mount(tree);
    a.h.flush();
    let shown = |a: &App| {
        let mut texts: Vec<String> =
            screen_texts(a).lines().filter_map(|l| l.split_once(" text ").map(|(_, t)| t.to_string())).collect();
        texts.sort();
        texts.join(" | ")
    };
    let mut steps = vec![shown(&a)];
    for i in [1, 0] {
        (a.h.shared.button_presses.borrow()[i].clone())();
        a.h.flush();
        steps.push(shown(&a));
    }
    drop(realized);
    a.h.flush();
    a.h.forget_handlers();
    steps.push(format!("held {} live {}", runtime_vocabulary::remote::handles::held_handles(), runtime_vocabulary::remote::host::live_trees()));
    steps
}

/// The same for a swap navigator: tabs selected through `SwapNav`.
#[test]
fn a_swap_navigator_defined_in_a_remote_component_behaves_like_the_native_one() {
    let native = tab_steps(false);
    let remote = tab_steps(true);
    assert_eq!(remote, native);
    assert!(native[0].contains("tab feed") && native[0].contains("feed screen"), "{native:?}");
    assert!(native[1].contains("tab profile") && native[1].contains("profile screen"), "{native:?}");
    assert!(native[2].contains("tab feed"), "{native:?}");
    assert_eq!(native[3], "held 0 live 0");
}

// ---- contexts: `#[remote_context]` ----

/// A remote component injects the app's `#[remote_context]` Theme — its
/// signal live — while unmarked context stays invisible to it.
#[test]
fn a_remote_component_injects_marked_app_context() {
    use spike_remoteattr::{Secret, Theme, Themed};
    assert!(runtime_vocabulary::remote::remote_context_names().contains(&"spike_remoteattr::Theme"));
    let a = app();
    let accent = a.h.world.enter(|| runtime_world::signal("blue".to_string()));
    let tree = a.h.world.enter(|| {
        runtime_world::provide(Theme { accent: accent.read_only(), compact: true });
        runtime_world::provide(Secret("s3cret".into()));
        ui! { Themed() }
    });
    let realized = a.h.mount(tree);
    a.h.flush();
    let t = text(&a, &realized);
    assert!(t.contains("accent blue compact true") && t.contains("secret hidden"), "{t}");
    accent.set("red".into());
    a.h.flush();
    assert!(text(&a, &realized).contains("accent red compact true"));
    drop(realized);
    a.h.flush();
    assert_eq!(accent.subscriber_count(), 0, "the export ended with the component");
}

/// Regression: app context asked for from no scope (code in the world but
/// in no component — an async continuation) registered its signals'
/// exports AGAIN on every ask, each anchored for the world's life. One set
/// per distinct value now.
#[test]
fn regression_unscoped_context_reads_export_once() {
    use runtime_world::remote::{Host, HostOps};
    use spike_remoteattr::Theme;
    type H = Host<remote_host::kernel::WasmGuest>;
    let a = app();
    let accent = a.h.world.enter(|| runtime_world::signal("blue".to_string()));
    a.h.world.enter(|| {
        runtime_world::provide(Theme { accent: accent.read_only(), compact: false });
        let before = runtime_world::remote::__export_registrations();
        for _ in 0..3 {
            let mut out = Vec::new();
            assert!(H::ctx_fetch("spike_remoteattr::Theme", &mut out));
        }
        assert_eq!(runtime_world::remote::__export_registrations(), before + 1, "one export for the one value");
    });
}

/// Without the app providing it, `inject` finds nothing, as natively.
#[test]
fn an_unprovided_remote_context_injects_nothing() {
    let a = app();
    let realized = a.h.mount(a.h.world.enter(|| ui! { spike_remoteattr::Themed() }));
    a.h.flush();
    assert!(text(&a, &realized).contains("no theme"));
}

// ---- the SDK's own handle types as props ----

/// A remote screen whose prop is the SDK's `StackHandle` itself (here
/// `Option<StackHandle>`; not a `Ref` or `NavHandle`) pops the app's stack,
/// and hands the handle on to an app component that pops it too.
#[test]
fn an_sdk_stack_handle_crosses_both_ways() {
    use runtime_core::primitives::navigator::Route;
    use spike_remoteattr::{DetailScreen, ItemId, DETAIL};
    use stack_navigator::{StackBuilder, StackHandle, StackNavigator};
    const HOME: Route = Route::new("home", "/");
    let a = app();
    let nav = a.h.world.enter(runtime_core::Ref::<StackHandle>::new);
    let tree = a.h.world.enter(|| {
        runtime_core::IntoElement::into_element(
            StackNavigator::new(&HOME)
                .screen(HOME, |()| runtime_vocabulary::builders::text().content("home").build())
                .screen(DETAIL, move |ItemId(id)| ui! { DetailScreen(nav = nav.get(), id = id) })
                .bind(nav),
        )
    });
    let realized = a.h.mount(tree);
    a.h.flush();
    for (press, label) in [(0usize, "remote pop"), (1, "app pop")] {
        a.h.world.enter(|| nav.get().unwrap().push(&DETAIL, ItemId(5)));
        a.h.flush();
        let t = screen_texts(&a);
        assert!(t.contains("remote detail 5"), "{t}");
        let presses = a.h.shared.button_presses.borrow().clone();
        (presses[presses.len() - 2 + press])();
        a.h.flush();
        let t = screen_texts(&a);
        assert!(!t.contains("remote detail 5"), "`{label}` popped the app's stack:\n{t}");
    }
    drop(realized);
    a.h.flush();
    a.h.forget_handlers();
    assert_eq!(runtime_vocabulary::remote::handles::held_handles(), 0);
}

fn mount_text(a: &App, tree: impl FnOnce() -> Element) -> String {
    let realized = a.h.mount(a.h.world.enter(tree));
    a.h.flush();
    text(a, &realized)
}

/// The bundle sends only the props its call site set; the app fills the
/// rest from its own defaults. A default that can't cross as data (an
/// app-side value with behavior) then never has to.
#[test]
fn regression_an_app_components_defaults_never_cross() {
    let a = app();
    let t = mount_text(&a, || ui! { spike_remoteattr::Moods() });
    assert!(t.contains("***"), "the app's own default mood:\n{t}");
    assert!(t.contains("HELLO"), "a mood named by key, rebuilt by the app:\n{t}");
}

#[test]
fn a_value_the_app_does_not_define_fails_naming_its_key() {
    let a = app();
    let t = mount_text(&a, || ui! { spike_remoteattr::SlyMood() });
    assert!(t.contains("MoodRef") && t.contains("`sly`"), "{t}");
}

/// Regression: a host function's argument naming a key the app lacks
/// failed to decode, which traps the call — and stopped the WHOLE bundle,
/// every remote component it served, over a styling value. It is the
/// type's default now (with a warning), and the bundle carries on. (As a
/// prop, the same key still fails in the component's place: above.)
#[test]
fn regression_an_unknown_key_in_a_host_fn_argument_does_not_stop_the_bundle() {
    use spike_remoteattr::SlyCall;
    let a = app();
    let said = a.h.world.enter(|| signal(String::new()));
    let realized = a.h.mount(a.h.world.enter(|| ui! { SlyCall(said = said) }));
    a.h.flush();
    let presses = a.h.shared.button_presses.borrow().clone();
    presses[0]();
    a.h.flush();
    assert_eq!(said.get(), "***", "the app's default mood answered");
    presses[1]();
    a.h.flush();
    assert_eq!(said.get(), "HI", "the bundle still runs:\n{}", text(&a, &realized));
}

#[test]
fn a_prop_the_apps_component_does_not_have_fails_naming_it() {
    let a = app();
    let t = mount_text(&a, || ui! { spike_remoteattr::NewerBundle() });
    assert!(t.contains("no prop `volume`"), "{t}");
}

// ---- navigation: presented routes (docs/specs/4302-adaptive-presentation.md) ----

/// A mounted presented stack, from the bundle or compiled in.
struct Presented {
    a: App,
    realized: runtime_scene::Realized<host_mock::Node>,
}

const WIDE: f32 = 1200.0;
const COMPACT: f32 = 400.0;

impl Presented {
    fn mount(remote: bool) -> Self {
        Self::mount_as(remote, false)
    }

    fn mount_as(remote: bool, with_default: bool) -> Self {
        host_mock::pump::install_scheduler();
        let a = app();
        // Every backend splices a keyed list's rows, which the surface slot is.
        a.h.shared.splice.set(true);
        let tree = a.h.world.enter(|| {
            viewport_ctx().set(ViewportSize { width: WIDE, height: 800.0 });
            a.h.world.flush();
            match (remote, with_default) {
                (true, false) => ui! { spike_remoteattr::RemotePresentedApp() },
                (false, false) => ui! { spike_remoteattr::NativePresentedApp() },
                (true, true) => ui! { spike_remoteattr::RemoteDefaultApp() },
                (false, true) => ui! { spike_remoteattr::NativeDefaultApp() },
            }
        });
        let realized = a.h.mount(tree);
        a.h.flush();
        Presented { a, realized }
    }

    fn resize(&self, width: f32) {
        self.a.h.world.enter(|| viewport_ctx().set(ViewportSize { width, height: 800.0 }));
        self.a.h.flush();
    }

    /// The newest node on screen reading `content`.
    fn text(&self, content: &str) -> Option<host_mock::Node> {
        let h = &self.a.h;
        let shows = |n: host_mock::Node| match h.shared.live_text.borrow().get(&n) {
            Some(text) => text == content,
            None => h.kind_of(n) == Some(format!("text {content:?}")),
        };
        let mut live = h.live_roots();
        let mut found = None;
        while let Some(n) = live.pop() {
            live.extend(h.children_of(n));
            if shows(n) {
                found = found.max(Some(n));
            }
        }
        found
    }

    /// Where `content` is drawn: `surface` or `bar` (the page).
    fn place(&self, content: &str) -> Option<&'static str> {
        let mut at = self.text(content)?;
        loop {
            at = self.a.h.shared.parent.borrow().get(&at).copied()?;
            let first = *self.a.h.children_of(at).first()?;
            match self.a.h.kind_of(first).as_deref() {
                Some("text \"surface\"") => return Some("surface"),
                Some("text \"bar\"") => return Some("bar"),
                _ => {}
            }
        }
    }

    fn press(&self, label: &str) {
        self.a.h.press_labelled(label);
        self.a.h.flush();
    }

    fn depth(&self) -> usize {
        (1..9).find(|d| self.text(&format!("depth {d}")).is_some()).expect("a depth line")
    }

    fn state(&self) -> String {
        let shown = ["list", "item 1", "item 2", "item 3", "item 9", "note 1"]
            .iter()
            .filter_map(|c| self.place(c).map(|p| format!("{c} on {p}")))
            .collect::<Vec<_>>();
        let title = ["Item", "Note"].iter().find(|t| self.text(&format!("title {t}")).is_some());
        format!("depth {} title {} | {}", self.depth(), title.copied().unwrap_or("-"), shown.join(", "))
    }

    fn finish(self) -> String {
        let Presented { a, realized } = self;
        drop(realized);
        a.h.flush();
        a.h.forget_handlers();
        format!(
            "held {} live {}",
            runtime_vocabulary::remote::handles::held_handles(),
            runtime_vocabulary::remote::host::live_trees()
        )
    }
}

fn presented_steps(remote: bool) -> Vec<String> {
    let p = Presented::mount(remote);
    let mut steps = vec![p.state()];
    let step = |p: &Presented, label: &str, steps: &mut Vec<String>| {
        p.press(label);
        steps.push(format!("{label}: {}", p.state()));
    };
    // Opens, stacks in one surface, steps back, dismisses.
    step(&p, "push 1", &mut steps);
    steps.push(format!("portal answers back: {}", !p.a.h.shared.portal_backs.borrow().is_empty()));
    for label in ["push note", "surface back", "push note", "dismiss"] {
        step(&p, label, &mut steps);
    }
    // `show` replaces the open detail.
    for label in ["push 1", "push note", "show 3"] {
        step(&p, label, &mut steps);
    }
    // Crossing moves the live screen in both directions.
    let node = p.text("item 3").expect("item 3 is up");
    for width in [COMPACT, WIDE] {
        p.resize(width);
        steps.push(format!("at {width}: {} same node {}", p.state(), p.text("item 3") == Some(node)));
    }
    step(&p, "dismiss", &mut steps);
    // A screen that locks Back keeps its surface, but not against the app's pop.
    for label in ["push 9", "dismiss", "surface back", "show 3"] {
        step(&p, label, &mut steps);
    }
    (p.a.h.link_activation(0))();
    p.a.h.flush();
    steps.push(format!("row link: {}", p.state()));
    step(&p, "pop", &mut steps);
    steps.push(p.finish());
    steps
}

/// T-19 (and DB-3, DB-4, API-9): a stack a bundle defines presents, stacks,
/// dismisses, replaces, crosses and locks as the app's own does.
#[test]
fn a_remote_presented_route_behaves_like_the_native_one() {
    let native = presented_steps(false);
    let remote = presented_steps(true);
    assert_eq!(remote, native, "native:\n{}\nremote:\n{}", native.join("\n"), remote.join("\n"));
    let wanted = [
        "depth 1 title - | list on bar",
        "push 1: depth 2 title Item | list on bar, item 1 on surface",
        "portal answers back: true",
        "push note: depth 3 title Note | list on bar, note 1 on surface",
        "surface back: depth 2 title Item | list on bar, item 1 on surface",
        "push note: depth 3 title Note | list on bar, note 1 on surface",
        "dismiss: depth 1 title - | list on bar",
        "push 1: depth 2 title Item | list on bar, item 1 on surface",
        "push note: depth 3 title Note | list on bar, note 1 on surface",
        "show 3: depth 2 title Item | list on bar, item 3 on surface",
        "at 400: depth 2 title - | item 3 on bar same node true",
        "at 1200: depth 2 title Item | list on bar, item 3 on surface same node true",
        "dismiss: depth 1 title - | list on bar",
        "push 9: depth 2 title Item | list on bar, item 9 on surface",
        "dismiss: depth 2 title Item | list on bar, item 9 on surface",
        "surface back: depth 2 title Item | list on bar, item 9 on surface",
        "show 3: depth 2 title Item | list on bar, item 9 on surface",
        "row link: depth 2 title Item | list on bar, item 9 on surface",
        "pop: depth 1 title - | list on bar",
        "held 0 live 0",
    ];
    assert_eq!(native, wanted, "\n{}", native.join("\n"));
}

fn default_steps(remote: bool) -> Vec<String> {
    let p = Presented::mount_as(remote, true);
    let said = |p: &Presented| {
        let front = ["/", "/items/1", "/items/2", "/items/3"].iter().find(|f| p.text(&format!("front {f}")).is_some());
        let keeps = [true, false].iter().find(|k| p.text(&format!("keeps {k}")).is_some());
        format!("{} front {} keeps {:?}", p.state(), front.copied().unwrap_or("-"), keeps)
    };
    let mut steps = vec![said(&p)];
    let node = p.text("item 1").expect("the default is up");
    // Covered, then back.
    for label in ["show 3", "surface back"] {
        p.press(label);
        steps.push(format!("{label}: {}", said(&p)));
    }
    steps.push(format!("same node {}", p.text("item 1") == Some(node)));
    // Crossing hides it and brings the same screen back.
    for width in [COMPACT, WIDE] {
        p.resize(width);
        steps.push(format!("at {width}: {}", said(&p)));
    }
    steps.push(format!("same node {}", p.text("item 1") == Some(node)));
    steps.push(p.finish());
    steps
}

/// T-31 (DB-6): a bundle's default opens, is covered, comes back and
/// crosses as the app's own does.
#[test]
fn a_remote_default_detail_behaves_like_the_native_one() {
    let native = default_steps(false);
    let remote = default_steps(true);
    assert_eq!(remote, native, "native:\n{}\nremote:\n{}", native.join("\n"), remote.join("\n"));
    let wanted = [
        "depth 1 title Item | list on bar, item 1 on surface front /items/1 keeps Some(true)",
        "show 3: depth 2 title Item | list on bar, item 3 on surface front /items/3 keeps Some(true)",
        "surface back: depth 1 title Item | list on bar, item 1 on surface front /items/1 keeps Some(true)",
        "same node true",
        "at 400: depth 1 title - | list on bar front / keeps None",
        "at 1200: depth 1 title Item | list on bar, item 1 on surface front /items/1 keeps Some(true)",
        "same node true",
        "held 0 live 0",
    ];
    assert_eq!(native, wanted, "\n{}", native.join("\n"));
}

/// What a navigator tells URL sync about its addresses: which paths it
/// writes in the fragment, and what it writes for its default.
fn presented_addresses(remote: bool, with_default: bool) -> Vec<String> {
    use runtime_shared::primitives::navigator::{NavCommand, QueryParams};
    use runtime_vocabulary::handlers::nav_url_sync::{
        clear_url_sync_service, install_url_sync_service, CommittedKind, NavSyncRegistration, UrlSyncService,
    };
    use std::cell::RefCell;
    use std::rc::Rc;

    struct Probe(Rc<RefCell<Vec<String>>>);
    impl UrlSyncService for Probe {
        fn register(&self, reg: NavSyncRegistration) -> Option<u64> {
            for path in ["/items/3", "/notes/1"] {
                self.0.borrow_mut().push(format!("{path} in fragment: {}", (reg.in_fragment)(path)));
            }
            Some(1)
        }
        fn before_command(&self, _id: u64, _cmd: &NavCommand) -> bool {
            false
        }
        fn default_address(&self, _id: u64, path: &str, _query: &QueryParams, names_default: bool) {
            self.0.borrow_mut().push(format!("address {path} names the default: {names_default}"));
        }
        fn after_commit(&self, _id: u64, _kind: CommittedKind) {}
        fn deregister(&self, _id: u64) {}
    }

    let heard: Rc<RefCell<Vec<String>>> = Rc::default();
    install_url_sync_service(Rc::new(Probe(heard.clone())));
    let p = Presented::mount_as(remote, with_default);
    p.resize(COMPACT);
    p.resize(WIDE);
    p.finish();
    clear_url_sync_service();
    heard.take()
}

/// T-43 (DB-7): a bundle's `in_fragment` values cross.
#[test]
fn a_remote_stacks_addresses_are_the_native_ones() {
    for with_default in [false, true] {
        let native = presented_addresses(false, with_default);
        assert_eq!(presented_addresses(true, with_default), native, "with default {with_default}");
        assert_eq!(native[..2], ["/items/3 in fragment: true", "/notes/1 in fragment: false"]);
        if with_default {
            assert_eq!(
                native[2..],
                [
                    "address /items/1 names the default: true",
                    "address / names the default: false",
                    "address /items/1 names the default: true",
                ]
            );
        }
    }
}
