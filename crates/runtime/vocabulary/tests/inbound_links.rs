//! Warm inbound links — a deep link / universal link that arrives while the
//! app is running moves the live navigators to the link's path
//! (`runtime_shared::inbound_link::deliver` → the router the navigator
//! handlers install → `handlers::navigator::inbound::open_path`).
//!
//! The cold-start link is pinned in `walker_ports.rs`
//! (`port_cold_start_*`): the host seeds the launch slot and the initial
//! mount resolves it. These tests pin the other half of the contract —
//! the SAME link opens the SAME screen when the app is already up —
//! including the nested case, where the navigator that owns the end of
//! the path does not exist until its parent's screen mounts.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use host_mock::Harness;
use runtime_shared::inbound_link::{deliver, intercept, route};
use runtime_shared::primitives::navigator::{peek_initial_path, Route};
use runtime_scene::Element;
use runtime_vocabulary::builders::{navigator_outlet, stack_navigator, swap_navigator, text, view};
use runtime_vocabulary::prims::{MountPolicy, StackNav, SwapNav};
use runtime_world::inject;

const HOME: Route<()> = Route::new("home", "/");
const SETTINGS: Route<()> = Route::new("settings", "/settings");
const DOCS: Route<()> = Route::new("docs", "/docs");
const INDEX: Route<()> = Route::new("index", "");
const DETAIL: Route<()> = Route::new("detail", "/detail");

fn shows(h: &Harness, root: host_mock::Node, label: &str) -> bool {
    h.tree(root).contains(&format!("text {label:?}"))
}

fn one_root(realized: &runtime_scene::Realized<host_mock::Node>) -> host_mock::Node {
    let nodes = realized.collect_nodes();
    assert_eq!(nodes.len(), 1, "fixture mounts one root");
    nodes[0]
}

fn probe(label: &'static str, builds: Rc<Cell<u32>>) -> impl Fn(()) -> Element + 'static {
    move |_| {
        builds.set(builds.get() + 1);
        view().child(text().content(label)).build()
    }
}

fn leaf(label: &'static str) -> impl Fn(()) -> Element + 'static {
    move |_| view().child(text().content(label)).build()
}

/// Root swap: HOME | SETTINGS | DOCS, where DOCS hosts a nested stack
/// (INDEX → DETAIL). The nested StackNav is captured on every build of
/// its layout so a test can read the CURRENT instance.
struct Fixture {
    swap: Rc<RefCell<Option<SwapNav>>>,
    stack: Rc<RefCell<Option<StackNav>>>,
    docs_builds: Rc<Cell<u32>>,
    settings_builds: Rc<Cell<u32>>,
}

fn nested_app(policy: MountPolicy) -> (Fixture, Element) {
    let fx = Fixture {
        swap: Rc::new(RefCell::new(None)),
        stack: Rc::new(RefCell::new(None)),
        docs_builds: Rc::new(Cell::new(0)),
        settings_builds: Rc::new(Cell::new(0)),
    };
    let element = {
        let swap = fx.swap.clone();
        let stack = fx.stack.clone();
        let docs_builds = fx.docs_builds.clone();
        swap_navigator(&HOME)
            .screen(HOME, leaf("HOME"))
            .screen(SETTINGS, probe("SETTINGS", fx.settings_builds.clone()))
            .screen(DOCS, move |_| {
                docs_builds.set(docs_builds.get() + 1);
                let stack = stack.clone();
                stack_navigator(&INDEX)
                    .screen(INDEX, leaf("DOCS_INDEX"))
                    .screen(DETAIL, leaf("DOCS_DETAIL"))
                    .layout(move || {
                        *stack.borrow_mut() = inject::<StackNav>();
                        view().child(navigator_outlet()).build()
                    })
                    .build()
            })
            .mount_policy(MountPolicy::LazyDisposing)
            .layout(move || {
                *swap.borrow_mut() = inject::<SwapNav>();
                view().child(navigator_outlet()).build()
            })
            .build()
    };
    (fx, element)
}

#[test]
fn regression_warm_link_selects_the_linked_screen_on_a_running_swap() {
    let h = Harness::new();
    let (fx, element) = nested_app(MountPolicy::LazyPersistent);
    let realized = h.mount(element);
    let root = one_root(&realized);
    assert!(shows(&h, root, "HOME"));

    // Before the fix nothing routed a warm link: no router existed, so
    // the app stayed on HOME.
    assert!(deliver("myapp://settings"), "a navigator takes the link");
    h.flush();
    assert!(shows(&h, root, "SETTINGS"), "{}", h.tree(root));
    assert!(!shows(&h, root, "HOME"));
    let swap = fx.swap.borrow().clone().unwrap();
    assert_eq!(h.world.enter(|| swap.active_path.get()), "/settings");

    // The same link again is a no-op, not a rebuild.
    deliver("myapp://settings");
    h.flush();
    assert_eq!(fx.settings_builds.get(), 1);
    drop(realized);
}

#[test]
fn regression_warm_nested_link_mounts_parent_and_resolves_child_from_the_link() {
    let h = Harness::new();
    let (fx, element) = nested_app(MountPolicy::LazyDisposing);
    let realized = h.mount(element);
    h.flush();
    let root = one_root(&realized);
    assert!(shows(&h, root, "HOME"));
    assert!(fx.stack.borrow().is_none(), "DOCS (and its stack) not mounted yet");

    // The nested stack does not exist when the link arrives; the parent's
    // commit carries the link so the stack resolves `/detail` as it mounts.
    deliver("https://example.com/docs/detail");
    h.flush();
    assert!(shows(&h, root, "DOCS_DETAIL"), "{}", h.tree(root));
    let stack = fx.stack.borrow().clone().expect("nested stack mounted");
    h.world.enter(|| {
        assert_eq!(stack.active_path.get(), "/docs/detail");
        // Same back stack a cold start builds: the index sits below.
        assert_eq!(stack.depth.get(), 2);
        assert!(stack.can_go_back.get());
    });

    // The link path was scoped to that commit: it does not poison the
    // launch slot or a later rebuild of the same subtree.
    assert!(peek_initial_path().is_none());
    let swap = fx.swap.borrow().clone().unwrap();
    let on_select = swap.on_select.clone();
    on_select("home");
    h.flush();
    on_select("docs");
    h.flush();
    assert_eq!(fx.docs_builds.get(), 2, "LazyDisposing rebuilt DOCS");
    assert!(
        shows(&h, root, "DOCS_INDEX"),
        "a rebuild opens on the configured initial, not the old link:\n{}",
        h.tree(root)
    );
    drop(realized);
}

#[test]
fn regression_warm_nested_link_on_a_shown_parent_moves_only_the_child() {
    let h = Harness::new();
    let (fx, element) = nested_app(MountPolicy::LazyPersistent);
    let realized = h.mount(element);
    let root = one_root(&realized);
    deliver("myapp://docs");
    h.flush();
    assert!(shows(&h, root, "DOCS_INDEX"), "{}", h.tree(root));
    assert_eq!(fx.docs_builds.get(), 1);

    // The parent's slice is unchanged: it must not re-select (that would
    // tear the nested stack down) — only the stack pushes.
    deliver("myapp://docs/detail");
    h.flush();
    assert!(shows(&h, root, "DOCS_DETAIL"), "{}", h.tree(root));
    assert_eq!(fx.docs_builds.get(), 1, "parent screen not rebuilt");
    let stack = fx.stack.borrow().clone().unwrap();
    h.world.enter(|| assert_eq!(stack.depth.get(), 2, "pushed onto the live stack"));

    // Back returns to where the user was before the link.
    let pop = stack.pop.clone();
    pop();
    h.flush();
    assert!(shows(&h, root, "DOCS_INDEX"), "{}", h.tree(root));
    drop(realized);
}

#[test]
fn regression_warm_link_pushes_onto_a_root_stack() {
    let h = Harness::new();
    let ctx: Rc<RefCell<Option<StackNav>>> = Rc::new(RefCell::new(None));
    let element = {
        let ctx = ctx.clone();
        stack_navigator(&HOME)
            .screen(HOME, leaf("HOME"))
            .screen(SETTINGS, leaf("SETTINGS"))
            .layout(move || {
                *ctx.borrow_mut() = inject::<StackNav>();
                view().child(navigator_outlet()).build()
            })
            .build()
    };
    let realized = h.mount(element);
    h.flush();
    let root = one_root(&realized);

    deliver("myapp://settings");
    h.flush();
    assert!(shows(&h, root, "SETTINGS"), "{}", h.tree(root));
    let ctx = ctx.borrow().clone().unwrap();
    h.world.enter(|| {
        assert_eq!(ctx.depth.get(), 2);
        assert!(ctx.can_go_back.get());
    });
    drop(realized);
}

#[test]
fn regression_warm_link_query_only_change_updates_the_leaf_state() {
    let h = Harness::new();
    let (fx, element) = nested_app(MountPolicy::LazyPersistent);
    let realized = h.mount(element);
    deliver("myapp://settings?tab=1");
    h.flush();
    deliver("myapp://settings?tab=2");
    h.flush();
    let swap = fx.swap.borrow().clone().unwrap();
    assert_eq!(
        h.world.enter(|| swap.query.get().get("tab").map(str::to_string)),
        Some("2".to_string()),
        "the screen's state follows the link's query"
    );
    assert_eq!(fx.settings_builds.get(), 1, "query change is not a remount");
    drop(realized);
}

#[test]
fn unmatched_link_reports_false_and_moves_nothing() {
    let h = Harness::new();
    let (_fx, element) = nested_app(MountPolicy::LazyPersistent);
    let realized = h.mount(element);
    let root = one_root(&realized);
    // Routes match by prefix (as at cold start): HOME (`/`) takes the
    // path and leaves the tail for a nested navigator HOME doesn't have.
    // The app is already there, so the link reports it did not land.
    assert!(!deliver("myapp://nowhere/at/all"));
    h.flush();
    assert!(shows(&h, root, "HOME"));
    // Already showing the linked screen counts as landing.
    assert!(deliver("myapp://"));
    // Teardown runs effect cleanups, which need the world entered.
    h.world.enter(|| drop(realized));
    // Navigators deregister at teardown: nothing is left to take a link.
    assert!(!deliver("myapp://settings"));
}

#[test]
fn intercepted_link_waits_until_the_app_routes_it() {
    let h = Harness::new();
    let (_fx, element) = nested_app(MountPolicy::LazyPersistent);
    let realized = h.mount(element);
    let root = one_root(&realized);

    let held: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
    let gate = {
        let held = held.clone();
        intercept(move |url| {
            *held.borrow_mut() = Some(url.to_string());
            true
        })
    };
    deliver("myapp://settings");
    h.flush();
    assert!(shows(&h, root, "HOME"), "the gate held the link");

    // "Signed in": the app routes what it held.
    drop(gate);
    let url = held.borrow_mut().take().unwrap();
    assert!(route(&url));
    h.flush();
    assert!(shows(&h, root, "SETTINGS"), "{}", h.tree(root));
    drop(realized);
}

/// The robot's `open_link` verb is the OS's warm link: observers see it,
/// the navigators move, and it reports how far they got — so an E2E test
/// drives deep links the same way on every platform.
#[test]
fn robot_open_link_routes_like_an_os_link() {
    use runtime_shared::__serde_json::json;
    use runtime_shared::inbound_link::observe;
    use runtime_vocabulary::robot::bridge::invoke_command;

    let h = Harness::new();
    let (enter_world, flush_world) = (h.world.clone(), h.world.clone());
    runtime_vocabulary::robot::install_driver_env(move |f| enter_world.enter(|| f()), move || flush_world.flush());
    let (_fx, element) = nested_app(MountPolicy::LazyPersistent);
    let realized = h.mount(element);
    let root = one_root(&realized);
    let seen: Rc<RefCell<Vec<String>>> = Rc::default();
    let _watch = {
        let seen = seen.clone();
        observe(move |url| seen.borrow_mut().push(url.to_string()))
    };

    let answer = |url: &str| -> runtime_shared::__serde_json::Value {
        runtime_shared::__serde_json::from_str(&invoke_command("open_link", &json!({ "url": url })).unwrap())
            .unwrap()
    };
    assert_eq!(
        answer("myapp://settings"),
        json!({ "reached": "/settings", "complete": true, "routed": true })
    );
    h.flush();
    assert!(shows(&h, root, "SETTINGS"), "{}", h.tree(root));
    assert_eq!(seen.borrow().as_slice(), ["myapp://settings"]);

    assert!(invoke_command("open_link", &json!({})).unwrap_err().contains("'url'"));
    // Teardown runs effect cleanups, which need the world entered.
    h.world.enter(|| drop(realized));
    assert_eq!(
        answer("myapp://settings"),
        json!({ "reached": "/", "complete": false, "routed": false }),
        "no navigator is left to take it"
    );
}

// ---------------------------------------------------------------------------
// Robot `open_link`: the whole path, across navigators that mount late
// ---------------------------------------------------------------------------

mod open_link_deep {
    use super::*;
    use runtime_shared::__serde_json::{self as serde_json, json, Value};
    use runtime_vocabulary::glue::primitives::lazy::{lazy_split, LazyBodyThunk, LazyFuture};
    use runtime_vocabulary::glue::IntoElement as _;
    use runtime_vocabulary::robot::bridge::invoke_command;
    use runtime_world::{effect, signal};
    use std::future::Future;
    use std::pin::Pin;
    use std::task::{Context, Poll};

    const PROJECTS: Route<()> = Route::new("projects", "/projects");
    const LIST: Route<()> = Route::new("list", "");
    const PROJECT: Route<()> = Route::new("project", "/:id");
    const OVERVIEW: Route<()> = Route::new("overview", "");
    const SCHEDULE: Route<()> = Route::new("schedule", "/schedule");

    /// A robot-driven harness: `settle` flushes the world, as every real
    /// transport's driver env does.
    fn harness() -> Harness {
        runtime_vocabulary::robot::Robot::new().reset();
        host_mock::pump::install_executor();
        let h = Harness::new();
        let (enter_world, flush_world) = (h.world.clone(), h.world.clone());
        runtime_vocabulary::robot::install_driver_env(
            move |f| enter_world.enter(|| f()),
            move || flush_world.flush(),
        );
        h
    }

    fn open_link(args: Value) -> Value {
        serde_json::from_str(&invoke_command("open_link", &args).unwrap()).unwrap()
    }

    struct Gate(Rc<Cell<bool>>);
    impl Future for Gate {
        type Output = ();
        fn poll(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<()> {
            if self.0.get() { Poll::Ready(()) } else { Poll::Pending }
        }
    }

    /// A lazy chunk whose load lands when `ready` is set and the executor
    /// is pumped — the web shape of `#[component(lazy)]`.
    fn lazy_chunk(ready: Rc<Cell<bool>>, body: impl Fn() -> Element + Clone + 'static) -> Element {
        lazy_split(move || -> LazyFuture {
            let ready = ready.clone();
            let body = body.clone();
            Box::pin(async move {
                Gate(ready).await;
                Ok(Box::new(move || body()) as LazyBodyThunk)
            })
        })
        .placeholder(|| text().content("LOADING").build())
        .into_element()
    }

    /// Root swap HOME | PROJECTS; PROJECTS is a lazy chunk holding a
    /// stack LIST | PROJECT(`/:id`); PROJECT is a second lazy chunk
    /// holding a swap OVERVIEW | SCHEDULE — the CrewForge shape that
    /// stopped one level per call.
    fn lazy_app(chunk1: Rc<Cell<bool>>, chunk2: Rc<Cell<bool>>) -> Element {
        let project = move |_: ()| {
            lazy_chunk(chunk2.clone(), || {
                swap_navigator(&OVERVIEW)
                    .screen(OVERVIEW, leaf("OVERVIEW"))
                    .screen(SCHEDULE, leaf("SCHEDULE"))
                    .build()
            })
        };
        swap_navigator(&HOME)
            .screen(HOME, leaf("HOME"))
            .screen(PROJECTS, move |_| {
                let project = project.clone();
                lazy_chunk(chunk1.clone(), move || {
                    stack_navigator(&LIST)
                        .screen(LIST, leaf("LIST"))
                        .screen(PROJECT, project.clone())
                        .build()
                })
            })
            .build()
    }

    fn land(h: &Harness) {
        h.world.flush();
        host_mock::pump::pump_tasks();
        h.world.flush();
    }

    /// Before: `open_link` answered `true` and stopped at `/projects` —
    /// the stack inside the lazy chunk mounted after the link's commit and
    /// opened its initial. Now the answer says how far the link got, and a
    /// `resume` carries it on through each level as it mounts.
    #[test]
    fn regression_open_link_resolves_the_whole_path_through_lazy_navigators() {
        let h = harness();
        let (c1, c2) = (Rc::new(Cell::new(false)), Rc::new(Cell::new(false)));
        let realized = h.mount(lazy_app(c1.clone(), c2.clone()));
        h.flush();
        let root = one_root(&realized);
        assert!(shows(&h, root, "HOME"));

        let url = "myapp://projects/7/schedule";
        assert_eq!(
            open_link(json!({ "url": url })),
            json!({ "reached": "/projects", "complete": false, "routed": true })
        );

        c1.set(true);
        land(&h);
        assert!(shows(&h, root, "LIST"), "{}", h.tree(root));
        assert_eq!(
            open_link(json!({ "url": url, "resume": true })),
            json!({ "reached": "/projects/7", "complete": false, "routed": true })
        );

        c2.set(true);
        land(&h);
        assert_eq!(
            open_link(json!({ "url": url, "resume": true })),
            json!({ "reached": "/projects/7/schedule", "complete": true, "routed": true })
        );
        assert!(shows(&h, root, "SCHEDULE"), "{}", h.tree(root));

        // The stack holds the back stack a cold load builds: LIST below.
        let navs: Value =
            serde_json::from_str(&invoke_command("list_navigators", &json!({})).unwrap()).unwrap();
        let stack = navs
            .as_array()
            .unwrap()
            .iter()
            .find(|n| n["type_name"] == "stack_navigator")
            .expect("the stack is registered");
        assert_eq!(stack["depth"], 2, "{stack}");
        assert_eq!(stack["active_path"], "/projects/7");
        h.world.enter(|| drop(realized));
    }

    /// The stack's state as `list_navigators` reports it.
    fn stack_state() -> Value {
        let navs: Value =
            serde_json::from_str(&invoke_command("list_navigators", &json!({})).unwrap()).unwrap();
        navs.as_array()
            .unwrap()
            .iter()
            .find(|n| n["type_name"] == "stack_navigator")
            .cloned()
            .expect("the stack is registered")
    }

    /// Android `load_url` (an `am start` relaunch with a deep link) booted
    /// at `/projects` and stopped: the root cleared the launch slot once
    /// its synchronous mount was up, and the stack inside the PROJECTS
    /// chunk mounted later, on a host with no address bar to read the
    /// path back from, so it opened LIST. Web reached the end through the
    /// live URL. Now the root holds the unreached launch path for the
    /// navigators that mount later, until one reaches its end.
    #[test]
    fn regression_cold_launch_link_reaches_navigators_that_mount_late() {
        let h = harness();
        runtime_shared::inbound_link::launch("https://localhost/projects/7/schedule");
        let (c1, c2) = (Rc::new(Cell::new(false)), Rc::new(Cell::new(false)));
        let realized = h.mount(lazy_app(c1.clone(), c2.clone()));
        h.flush();
        let root = one_root(&realized);
        assert!(shows(&h, root, "LOADING"), "{}", h.tree(root));
        assert_eq!(peek_initial_path(), None, "the one-shot slot is cleared by the root");

        c1.set(true);
        land(&h);
        assert!(!shows(&h, root, "LIST"), "the stack opens the linked project: {}", h.tree(root));
        let stack = stack_state();
        assert_eq!(stack["active_path"], "/projects/7", "{stack}");
        assert_eq!(stack["depth"], 2, "LIST below, as a cold load builds: {stack}");

        c2.set(true);
        land(&h);
        assert!(shows(&h, root, "SCHEDULE"), "{}", h.tree(root));
        h.world.enter(|| drop(realized));
    }

    /// The held launch path serves only the navigators that mount before
    /// the app navigates: once it moves (here, a link home and back), a
    /// navigator mounting later opens its own initial, as on web, where the
    /// address bar no longer names the launch path.
    #[test]
    fn a_navigation_supersedes_the_held_launch_link() {
        let h = harness();
        runtime_shared::inbound_link::launch("myapp://projects/7/schedule");
        let (c1, c2) = (Rc::new(Cell::new(false)), Rc::new(Cell::new(false)));
        let realized = h.mount(lazy_app(c1.clone(), c2.clone()));
        h.flush();
        let root = one_root(&realized);

        open_link(json!({ "url": "myapp://" }));
        assert!(shows(&h, root, "HOME"), "{}", h.tree(root));
        open_link(json!({ "url": "myapp://projects" }));
        c1.set(true);
        land(&h);
        assert!(shows(&h, root, "LIST"), "{}", h.tree(root));
        assert_eq!(stack_state()["active_path"], "/projects");
        h.world.enter(|| drop(realized));
    }

    /// A launch the initial mount resolves to its end holds nothing: a
    /// navigator mounted later under the same screen opens its initial.
    #[test]
    fn a_launch_link_the_initial_mount_reaches_is_not_held() {
        let h = harness();
        runtime_shared::inbound_link::launch("myapp://projects");
        let (c1, c2) = (Rc::new(Cell::new(false)), Rc::new(Cell::new(false)));
        let realized = h.mount(lazy_app(c1.clone(), c2));
        h.flush();
        let root = one_root(&realized);
        c1.set(true);
        land(&h);
        assert!(shows(&h, root, "LIST"), "{}", h.tree(root));
        assert_eq!(stack_state()["depth"], 1);
        h.world.enter(|| drop(realized));
    }

    /// A screen that builds its nested navigator in a later reactive pass
    /// (a region waiting on state an effect fills) mounts it after the
    /// link's commit, but inside the same flush: one `open_link` call
    /// re-routes it and reports the whole path.
    #[test]
    fn regression_open_link_reaches_a_navigator_mounted_after_the_commit_in_one_call() {
        let h = harness();
        let realized = h.mount(
            swap_navigator(&HOME)
                .screen(HOME, leaf("HOME"))
                .screen(DOCS, |_| {
                    let loaded = signal(false);
                    let _fill = effect(move || loaded.set(true));
                    runtime_scene::dyn_element(move || {
                        if loaded.get() {
                            stack_navigator(&INDEX)
                                .screen(INDEX, leaf("DOCS_INDEX"))
                                .screen(DETAIL, leaf("DOCS_DETAIL"))
                                .build()
                        } else {
                            text().content("LOADING").build()
                        }
                    })
                })
                .build(),
        );
        h.flush();
        let root = one_root(&realized);

        assert_eq!(
            open_link(json!({ "url": "myapp://docs/detail" })),
            json!({ "reached": "/docs/detail", "complete": true, "routed": true })
        );
        assert!(shows(&h, root, "DOCS_DETAIL"), "{}", h.tree(root));

        // A segment no screen matches: the chain stops where the app
        // resolves it (the stack's index), and the answer names it.
        assert_eq!(
            open_link(json!({ "url": "myapp://docs/nowhere" })),
            json!({ "reached": "/docs", "complete": false, "routed": true })
        );
        h.world.enter(|| drop(realized));
    }

    /// A navigator inside a reactive region whose branch appears after the
    /// screen mounted (`if loaded { … }`) must still sit under the
    /// screen's base. The region realized it from its driver effect, with
    /// the screen's navigator guards long popped: it read an empty base,
    /// reported `/` as its path, and no link could reach it.
    #[test]
    fn regression_navigator_in_a_late_region_branch_keeps_the_screen_base() {
        let h = harness();
        let loaded = Rc::new(RefCell::new(None));
        let realized = {
            let loaded = loaded.clone();
            h.mount(
                swap_navigator(&DOCS)
                    .screen(HOME, leaf("HOME"))
                    .screen(DOCS, move |_| {
                        let ready = signal(false);
                        *loaded.borrow_mut() = Some(ready);
                        runtime_scene::dyn_element(move || {
                            if ready.get() {
                                stack_navigator(&INDEX)
                                    .screen(INDEX, leaf("DOCS_INDEX"))
                                    .screen(DETAIL, leaf("DOCS_DETAIL"))
                                    .build()
                            } else {
                                text().content("LOADING").build()
                            }
                        })
                    })
                    .build(),
            )
        };
        h.flush();
        let ready = loaded.borrow().expect("DOCS built");
        h.world.enter(|| ready.set(true));
        h.flush();
        let navs: Value =
            serde_json::from_str(&invoke_command("list_navigators", &json!({})).unwrap()).unwrap();
        let stack = navs
            .as_array()
            .unwrap()
            .iter()
            .find(|n| n["type_name"] == "stack_navigator")
            .expect("the late stack registered");
        assert_eq!(stack["base"], "/docs", "{stack}");
        assert_eq!(stack["active_path"], "/docs", "{stack}");
        h.world.enter(|| drop(realized));
    }

    /// A link the app's interceptor claims is not routed — the client
    /// must not resume it (that would bypass the gate).
    #[test]
    fn open_link_reports_an_intercepted_link_as_not_routed() {
        let h = harness();
        let (_fx, element) = nested_app(MountPolicy::LazyPersistent);
        let realized = h.mount(element);
        h.flush();
        let _gate = intercept(|_| true);
        assert_eq!(
            open_link(json!({ "url": "myapp://settings" })),
            json!({ "reached": "/", "complete": false, "routed": false })
        );
        h.world.enter(|| drop(realized));
    }

    /// The active screen's query is reported beside the path-only
    /// `active_path` — decoded in `query`, encoded in `href`.
    #[test]
    fn navigator_state_reports_the_active_query_and_href() {
        let h = harness();
        let (_fx, element) = nested_app(MountPolicy::LazyPersistent);
        let realized = h.mount(element);
        h.flush();
        assert_eq!(
            open_link(json!({ "url": "myapp://settings?asset_tag=~7781&tab=2" })),
            json!({ "reached": "/settings", "complete": true, "routed": true })
        );
        let navs: Value =
            serde_json::from_str(&invoke_command("list_navigators", &json!({})).unwrap()).unwrap();
        let swap = &navs.as_array().unwrap()[0];
        assert_eq!(swap["active_path"], "/settings");
        assert_eq!(swap["query"], json!({ "asset_tag": "~7781", "tab": "2" }));
        assert_eq!(swap["href"], "/settings?asset_tag=~7781&tab=2");

        // The query is part of what `complete` checks: a different one on
        // the same path is not yet reached, then is once the leaf takes it.
        assert_eq!(
            open_link(json!({ "url": "myapp://settings?tab=3" })),
            json!({ "reached": "/settings", "complete": true, "routed": true })
        );
        let navs: Value =
            serde_json::from_str(&invoke_command("list_navigators", &json!({})).unwrap()).unwrap();
        assert_eq!(navs[0]["query"], json!({ "tab": "3" }));
        assert_eq!(navs[0]["href"], "/settings?tab=3");
        h.world.enter(|| drop(realized));
    }
}

// ---------------------------------------------------------------------------
// Links to a presented route seat its parents
// (docs/specs/4302-adaptive-presentation.md, BR-22 / T-11)
// ---------------------------------------------------------------------------

mod presented_links {
    use super::*;
    use runtime_shared::primitives::navigator::set_initial_path;
    use runtime_vocabulary::prims::{Presentation, Presenter};

    const PROJECTS: Route<()> = Route::new("projects", "/projects");
    const PROJECT: Route<()> = Route::new("project", "/projects/42");

    /// A root stack HOME | SETTINGS | PROJECTS | `/projects/42`, the last
    /// presented when `present` is set. The `StackNav` is captured.
    fn app(present: bool) -> (Rc<RefCell<Option<StackNav>>>, Element) {
        let ctx: Rc<RefCell<Option<StackNav>>> = Rc::default();
        let slot = ctx.clone();
        let mut stack = stack_navigator(&HOME)
            .screen(HOME, leaf("HOME"))
            .screen(SETTINGS, leaf("SETTINGS"))
            .screen(PROJECTS, leaf("PROJECTS"))
            .screen(PROJECT, leaf("PROJECT"));
        if present {
            let presenter = Presenter::new(|p| view().child(p.outlet()).build());
            stack = stack.present(PROJECT, Presentation::adaptive(presenter));
        }
        let element = stack
            .layout(move || {
                *slot.borrow_mut() = inject::<StackNav>();
                let presented = (slot.borrow().as_ref().unwrap().presented)();
                view().child(navigator_outlet()).child(presented).build()
            })
            .build();
        (ctx, element)
    }

    /// The paths from the top of the stack down, read by popping.
    fn paths(h: &Harness, nav: &StackNav) -> Vec<String> {
        let mut seen = vec![h.world.enter(|| nav.active_path.get())];
        while h.world.enter(|| nav.can_go_back.get()) {
            (nav.pop)();
            h.flush();
            seen.push(h.world.enter(|| nav.active_path.get()));
        }
        seen
    }

    fn stack_of(ctx: &Rc<RefCell<Option<StackNav>>>) -> StackNav {
        ctx.borrow().clone().expect("layout ran")
    }

    #[test]
    fn a_cold_link_to_a_presented_route_seats_its_parents() {
        set_initial_path(Some("/projects/42".to_string()));
        let h = Harness::new();
        h.shared.splice.set(true);
        let (ctx, element) = app(true);
        let realized = h.mount(element);
        h.flush();
        assert_eq!(paths(&h, &stack_of(&ctx)), ["/projects/42", "/projects", "/"]);
        h.world.enter(|| drop(realized));
    }

    #[test]
    fn a_cold_link_to_a_route_with_no_presentation_seats_as_before() {
        set_initial_path(Some("/projects/42".to_string()));
        let h = Harness::new();
        h.shared.splice.set(true);
        let (ctx, element) = app(false);
        let realized = h.mount(element);
        h.flush();
        assert_eq!(paths(&h, &stack_of(&ctx)), ["/projects/42", "/"]);
        h.world.enter(|| drop(realized));
    }

    #[test]
    fn a_warm_link_pushes_the_missing_parents_on_top_of_the_stack() {
        let h = Harness::new();
        h.shared.splice.set(true);
        let (ctx, element) = app(true);
        let realized = h.mount(element);
        h.flush();
        deliver("myapp://settings");
        h.flush();
        deliver("myapp://projects/42");
        h.flush();
        assert_eq!(paths(&h, &stack_of(&ctx)), ["/projects/42", "/projects", "/settings", "/"]);
        h.world.enter(|| drop(realized));
    }

    #[test]
    fn a_warm_link_adds_no_second_parent() {
        let h = Harness::new();
        h.shared.splice.set(true);
        let (ctx, element) = app(true);
        let realized = h.mount(element);
        h.flush();
        deliver("myapp://projects");
        h.flush();
        deliver("myapp://projects/42");
        h.flush();
        assert_eq!(paths(&h, &stack_of(&ctx)), ["/projects/42", "/projects", "/"]);
        h.world.enter(|| drop(realized));
    }
}

// ---------------------------------------------------------------------------
// Links to a stack with a default detail
// (docs/specs/4302-adaptive-presentation.md, UC-14 / T-27, T-35)
// ---------------------------------------------------------------------------

mod default_links {
    use super::*;
    use runtime_shared::primitives::navigator::{set_initial_path, NavCommand};
    use runtime_shared::ViewportSize;
    use runtime_vocabulary::handlers::nav_url_sync::{
        clear_url_sync_service, install_url_sync_service, CommittedKind, NavSyncRegistration, UrlSyncService,
    };
    use runtime_vocabulary::prims::{DefaultDetail, NavHandle, Presentation, Presenter};
    use runtime_vocabulary::viewport::viewport_ctx;

    const GENERAL: Route<()> = Route::new("general", "/general");
    const SECURITY: Route<()> = Route::new("security", "/security");

    #[derive(Default)]
    struct Urls(RefCell<Vec<String>>);

    struct Probe(Rc<Urls>);

    impl UrlSyncService for Probe {
        fn register(&self, reg: NavSyncRegistration) -> Option<u64> {
            self.0 .0.borrow_mut().push(format!("seeded {} at {}", reg.seeded_paths.join(" "), reg.active_path));
            Some(1)
        }
        fn before_command(&self, _id: u64, cmd: &NavCommand) -> bool {
            self.0 .0.borrow_mut().push(match cmd {
                NavCommand::Push { url, .. } => format!("push {url}"),
                NavCommand::Replace { url, .. } => format!("replace {url}"),
                NavCommand::Pop => "pop".into(),
                _ => "other".into(),
            });
            false
        }
        fn after_commit(&self, _id: u64, _kind: CommittedKind) {}
        fn deregister(&self, _id: u64) {}
    }

    struct Fx {
        h: Harness,
        nav: Rc<RefCell<Option<StackNav>>>,
        general: Rc<Cell<u32>>,
        handle: NavHandle,
        urls: Rc<Urls>,
        _realized: runtime_scene::Realized<host_mock::Node>,
    }

    fn resize(h: &Harness, width: f32) {
        h.world.enter(|| viewport_ctx().set(ViewportSize { width, height: 800.0 }));
        h.flush();
    }

    /// A list at `/` with two categories, `GENERAL` the default, started at
    /// `path`.
    fn start(path: &str, width: f32, default: DefaultDetail) -> Fx {
        set_initial_path(Some(path.to_string()));
        let urls: Rc<Urls> = Rc::default();
        install_url_sync_service(Rc::new(Probe(urls.clone())));
        let h = Harness::new();
        h.shared.splice.set(true);
        resize(&h, width);
        let general: Rc<Cell<u32>> = Rc::default();
        let nav: Rc<RefCell<Option<StackNav>>> = Rc::default();
        let slot = nav.clone();
        let handle: Rc<RefCell<Option<NavHandle>>> = Rc::default();
        let fill = handle.clone();
        let region = Presenter::new(|p| view().child(p.outlet()).build()).modal(false);
        let element = stack_navigator(&HOME)
            .screen(HOME, leaf("HOME"))
            .screen(GENERAL, probe("GENERAL", general.clone()))
            .screen(SECURITY, leaf("SECURITY"))
            .present(GENERAL, Presentation::adaptive(region.clone()))
            .present(SECURITY, Presentation::adaptive(region))
            .default_detail(default)
            .layout(move || {
                *slot.borrow_mut() = inject::<StackNav>();
                let presented = (slot.borrow().as_ref().expect("provided").presented)();
                view().child(navigator_outlet()).child(presented).build()
            })
            .on_handle(move |n| *fill.borrow_mut() = Some(n))
            .build();
        let realized = h.mount(element);
        h.flush();
        let handle = handle.borrow_mut().take().expect("filled at mount");
        Fx { h, nav, general, handle, urls, _realized: realized }
    }

    impl Fx {
        /// Depth, the entry's path and the front screen's.
        fn at(&self) -> (usize, String, String) {
            let nav = self.nav.borrow().clone().expect("layout ran");
            (nav.depth.peek(), nav.active_path.peek(), nav.front_path.peek())
        }

        fn back(&self) {
            self.handle.pop();
            self.h.flush();
        }

        fn urls(&self) -> Vec<String> {
            std::mem::take(&mut *self.urls.0.borrow_mut())
        }
    }

    fn at(depth: usize, active: &str, front: &str) -> (usize, String, String) {
        (depth, active.to_string(), front.to_string())
    }

    /// T-27: cold links on a wide window.
    #[test]
    fn cold_links_on_a_wide_window_bring_the_list_and_the_default() {
        let default = || DefaultDetail::new(GENERAL, ());
        let fx = start("/", 1200.0, default());
        assert_eq!(fx.at(), at(1, "/", "/general"));
        assert_eq!(fx.general.get(), 1);
        clear_url_sync_service();

        // Another category: the list beneath it, and Back shows the default.
        let fx = start("/security", 1200.0, default());
        assert_eq!(fx.at(), at(2, "/security", "/security"));
        fx.back();
        assert_eq!(fx.at(), at(1, "/", "/general"));
        clear_url_sync_service();

        // The default's own path: an entry, which Back makes the default.
        let fx = start("/general", 1200.0, default());
        assert_eq!(fx.at(), at(2, "/general", "/general"));
        fx.back();
        assert_eq!(fx.at(), at(1, "/", "/general"), "the same screen is the default");
        assert_eq!(fx.general.get(), 1);
        clear_url_sync_service();
    }

    /// T-35: `fold_own_link`.
    #[test]
    fn a_link_to_the_defaults_own_path_folds_into_it_on_a_wide_window() {
        let default = || DefaultDetail::new(GENERAL, ()).fold_own_link(true);

        let fx = start("/general", 1200.0, default());
        assert_eq!(fx.at(), at(1, "/", "/general"));
        assert_eq!(fx.general.get(), 1, "built once");
        // The history gets both, so the fold is a pop.
        assert_eq!(fx.urls(), ["seeded / /general at /general", "pop"]);

        // A warm link folds too.
        deliver("myapp://general");
        fx.h.flush();
        assert_eq!(fx.at(), at(1, "/", "/general"));
        assert_eq!(fx.urls(), ["push /general", "pop"]);
        assert_eq!(fx.general.get(), 1);
        clear_url_sync_service();

        // Compact: an entry, until the window widens.
        let fx = start("/general", 400.0, default());
        assert_eq!(fx.at(), at(2, "/general", "/general"));
        fx.urls();
        resize(&fx.h, 1200.0);
        assert_eq!(fx.at(), at(1, "/", "/general"));
        assert_eq!(fx.urls(), ["pop"]);
        assert_eq!(fx.general.get(), 1);
        clear_url_sync_service();
    }
}

// ---------------------------------------------------------------------------
// Fragment addresses: an adaptive screen is written over its page
// (docs/specs/4302-adaptive-presentation.md, BR-35 to BR-41 / T-37, T-38,
// T-40)
// ---------------------------------------------------------------------------

mod fragment_links {
    use super::*;
    use runtime_shared::__serde_json::{self as serde_json, json, Value};
    use runtime_shared::primitives::navigator::{set_initial_path, NavCommand, QueryParams};
    use runtime_shared::ViewportSize;
    use runtime_vocabulary::handlers::nav_url_sync::{
        clear_url_sync_service, install_url_sync_service, CommittedKind, NavSyncRegistration, UrlSyncService,
    };
    use runtime_vocabulary::prims::{DefaultDetail, NavHandle, Presentation, Presenter};
    use runtime_vocabulary::robot::bridge::invoke_command;
    use runtime_vocabulary::viewport::viewport_ctx;

    const FILES_TABS: Route<()> = Route::new("tabs", "/");
    const CHAT: Route<()> = Route::new("chat", "");
    const FILES: Route<()> = Route::new("files", "/files");
    const PREFS: Route<()> = Route::new("settings", "/settings");
    const LIST: Route<()> = Route::new("categories", "");
    const PROFILE: Route<()> = Route::new("profile", "/profile");
    const SECURITY: Route<()> = Route::new("security", "/security");

    const WIDE: f32 = 1200.0;
    const COMPACT: f32 = 400.0;

    /// What URL sync hears: the calls that write an address.
    #[derive(Default)]
    struct Heard(RefCell<Vec<String>>);

    struct Service {
        heard: Rc<Heard>,
        /// The address bar at launch.
        page: &'static str,
        fragment: Option<&'static str>,
    }

    impl UrlSyncService for Service {
        fn register(&self, _reg: NavSyncRegistration) -> Option<u64> {
            Some(1)
        }
        fn current_url(&self) -> Option<String> {
            Some(self.page.to_string())
        }
        fn current_fragment(&self) -> Option<String> {
            self.fragment.map(str::to_string)
        }
        fn before_command(&self, _id: u64, cmd: &NavCommand) -> bool {
            self.heard.0.borrow_mut().push(match cmd {
                NavCommand::Push { url, .. } => format!("push {url}"),
                NavCommand::Replace { url, .. } => format!("replace {url}"),
                NavCommand::Pop => "pop".into(),
                _ => "other".into(),
            });
            false
        }
        fn default_address(&self, _id: u64, path: &str, _query: &QueryParams, names_default: bool) {
            let which = if names_default { "default" } else { "list" };
            self.heard.0.borrow_mut().push(format!("{which} {path}"));
        }
        fn after_commit(&self, _id: u64, _kind: CommittedKind) {}
        fn deregister(&self, _id: u64) {}
    }

    fn harness(width: f32) -> Harness {
        runtime_vocabulary::robot::Robot::new().reset();
        let h = Harness::new();
        h.shared.splice.set(true);
        let (enter, flush) = (h.world.clone(), h.world.clone());
        runtime_vocabulary::robot::install_driver_env(move |f| enter.enter(|| f()), move || flush.flush());
        resize(&h, width);
        h
    }

    fn resize(h: &Harness, width: f32) {
        h.world.enter(|| viewport_ctx().set(ViewportSize { width, height: 800.0 }));
        h.flush();
    }

    fn navigators() -> Vec<Value> {
        let all = invoke_command("list_navigators", &json!({})).unwrap();
        serde_json::from_str::<Value>(&all).unwrap().as_array().unwrap().clone()
    }

    fn navigator(base: &str, type_name: &str) -> Value {
        navigators()
            .into_iter()
            .find(|n| n["base"] == base && n["type_name"] == type_name)
            .unwrap_or_else(|| panic!("no {type_name} at {base:?}: {:?}", navigators()))
    }

    fn stack_paths(navigator: &Value) -> Vec<String> {
        navigator["stack"].as_array().unwrap().iter().map(|e| e["path"].as_str().unwrap().to_string()).collect()
    }

    fn region() -> Presenter {
        Presenter::new(|p| view().child(p.outlet()).build()).modal(false)
    }

    /// A root stack of tabs (chat, files) with Settings over it: a stack of
    /// its own, Profile the default.
    fn settings_app(default: DefaultDetail) -> (Rc<RefCell<Option<NavHandle>>>, Element) {
        let inner: Rc<RefCell<Option<NavHandle>>> = Rc::default();
        let fill = inner.clone();
        let tabs = |_: ()| {
            swap_navigator(&CHAT)
                .screen(CHAT, leaf("CHAT"))
                .screen(FILES, leaf("FILES"))
                .layout(|| view().child(navigator_outlet()).build())
                .build()
        };
        let settings = move |_: ()| {
            let fill = fill.clone();
            stack_navigator(&LIST)
                .screen(LIST, leaf("CATEGORIES"))
                .screen(PROFILE, leaf("PROFILE"))
                .screen(SECURITY, leaf("SECURITY"))
                .present(PROFILE, Presentation::adaptive(region()))
                .present(SECURITY, Presentation::adaptive(region()))
                .default_detail(default.clone())
                .layout(|| {
                    let stack = inject::<StackNav>().expect("around the layout");
                    let presented = (stack.presented)();
                    view().child(navigator_outlet()).child(presented).build()
                })
                .on_handle(move |n| *fill.borrow_mut() = Some(n))
                .build()
        };
        let element = stack_navigator(&FILES_TABS)
            .screen(FILES_TABS, tabs)
            .screen(PREFS, settings)
            .present(PREFS, Presentation::adaptive(Presenter::new(|p| view().child(p.outlet()).build())))
            .layout(|| {
                let stack = inject::<StackNav>().expect("around the layout");
                let presented = (stack.presented)();
                view().child(navigator_outlet()).child(presented).build()
            })
            .build();
        (inner, element)
    }

    fn profile_default() -> DefaultDetail {
        DefaultDetail::new(PROFILE, ())
    }

    /// T-37 (UC-15, UC-16, BR-37): Files is the page, with its query, and
    /// Settings and Security are over it — cold and warm, wide and compact,
    /// with an address bar and without one.
    #[test]
    fn a_fragment_link_opens_its_screen_over_the_page() {
        const LINK: &str = "/files?sort=name#settings/security";
        for (cold, width, service) in [true, false]
            .into_iter()
            .flat_map(|c| [WIDE, COMPACT].map(|w| (c, w)))
            .flat_map(|(c, w)| [true, false].map(|s| (c, w, s)))
        {
            std::thread::spawn(move || {
                let case = format!("cold {cold}, width {width}, service {service}");
                let h = harness(width);
                if service {
                    install_url_sync_service(Rc::new(Service {
                        heard: Rc::default(),
                        page: if cold { "/files?sort=name" } else { "/" },
                        fragment: cold.then_some("settings/security"),
                    }));
                }
                if cold {
                    if service {
                        set_initial_path(Some("/files?sort=name".to_string()));
                    } else {
                        runtime_shared::inbound_link::launch("myapp://files?sort=name#settings/security");
                    }
                }
                let (_inner, element) = settings_app(profile_default());
                let realized = h.mount(element);
                h.flush();
                if !cold {
                    assert!(deliver("myapp://files?sort=name#settings/security"), "{case}");
                    h.flush();
                }

                let tabs = navigator("/", "swap_navigator");
                assert_eq!(tabs["active_path"], "/files", "{case}");
                assert_eq!(tabs["query"], json!({ "sort": "name" }), "{case}");
                assert_eq!(
                    stack_paths(&navigator("", "stack_navigator")),
                    ["/", "/settings"],
                    "{case}: Settings over the tabs"
                );
                let settings = navigator("/settings", "stack_navigator");
                assert_eq!(stack_paths(&settings), ["/settings", "/settings/security"], "{case}");
                assert_eq!(settings["href"], LINK, "{case}");

                h.world.enter(|| drop(realized));
                clear_url_sync_service();
            })
            .join()
            .expect("case");
        }
    }

    #[test]
    fn a_pop_from_a_cold_category_goes_to_the_list() {
        let h = harness(WIDE);
        install_url_sync_service(Rc::new(Service { heard: Rc::default(), page: "/settings/security", fragment: None }));
        set_initial_path(Some("/settings/security".to_string()));
        let (inner, element) = settings_app(profile_default());
        let realized = h.mount(element);
        h.flush();
        assert_eq!(settings_nav(), (2, "/#settings/security".to_string()), "{:?}", navigators());
        inner.borrow().as_ref().expect("mounted").pop();
        h.flush();
        assert_eq!(settings_nav(), (1, "/#settings/profile".to_string()), "{:?}", navigators());
        h.world.enter(|| drop(realized));
        clear_url_sync_service();
    }

    /// BR-42: a fragment no route claims opens nothing.
    #[test]
    fn a_fragment_no_adaptive_route_claims_opens_nothing() {
        let h = harness(WIDE);
        runtime_shared::inbound_link::launch("myapp://files#team");
        let (_inner, element) = settings_app(profile_default());
        let realized = h.mount(element);
        h.flush();
        assert_eq!(stack_paths(&navigator("", "stack_navigator")), ["/"]);
        assert_eq!(navigator("/", "swap_navigator")["href"], "/files");
        h.world.enter(|| drop(realized));
    }

    const PROJECTS: Route<()> = Route::new("projects", "/projects");
    const PROJECT: Route<()> = Route::new("project", "/projects/42");
    const SLUG: Route<()> = Route::new("slug", "/:slug");

    fn project_app(in_fragment: bool) -> (Rc<RefCell<Option<StackNav>>>, Element) {
        let ctx: Rc<RefCell<Option<StackNav>>> = Rc::default();
        let slot = ctx.clone();
        let presentation = || Presentation::adaptive(region());
        let element = stack_navigator(&HOME)
            .screen(HOME, leaf("HOME"))
            .screen(PROJECTS, leaf("PROJECTS"))
            .screen(PROJECT, leaf("PROJECT"))
            .screen(SLUG, leaf("SLUG"))
            .present(PROJECT, presentation().in_fragment(in_fragment))
            .present(SLUG, presentation())
            .layout(move || {
                *slot.borrow_mut() = inject::<StackNav>();
                let presented = (slot.borrow().as_ref().unwrap().presented)();
                view().child(navigator_outlet()).child(presented).build()
            })
            .build();
        (ctx, element)
    }

    /// T-38 (UC-17, BR-36, BR-38): an adaptive screen's own path opens it
    /// over its parent, and its address moves into the fragment unless the
    /// route opted out or begins with a parameter.
    #[test]
    fn an_own_path_opens_the_screen_and_only_one_in_the_fragment_is_rewritten() {
        for (path, in_fragment, stack, href) in [
            ("/projects/42", true, vec!["/", "/projects", "/projects/42"], "/projects#projects/42"),
            ("/projects/42", false, vec!["/", "/projects", "/projects/42"], "/projects/42"),
            ("/acme", true, vec!["/", "/acme"], "/acme"),
        ] {
            std::thread::spawn(move || {
                let h = harness(WIDE);
                set_initial_path(Some(path.to_string()));
                let (_ctx, element) = project_app(in_fragment);
                let realized = h.mount(element);
                h.flush();
                let nav = navigator("", "stack_navigator");
                assert_eq!(stack_paths(&nav), stack, "{path} {in_fragment}");
                assert_eq!(nav["href"], href, "{path} {in_fragment}");
                h.world.enter(|| drop(realized));
            })
            .join()
            .expect("case");
        }
    }

    /// BR-36: a route whose path begins with a parameter can't be asked into
    /// the fragment.
    #[test]
    #[should_panic(expected = "begins with a parameter")]
    fn in_fragment_on_a_parameter_route_panics() {
        let h = harness(WIDE);
        let element = stack_navigator(&HOME)
            .screen(HOME, leaf("HOME"))
            .screen(SLUG, leaf("SLUG"))
            .present(SLUG, Presentation::adaptive(region()).in_fragment(true))
            .build();
        let _realized = h.mount(element);
        h.flush();
    }

    /// The Settings app at `/`, Settings open, with what URL sync heard.
    fn open_settings(width: f32, default: DefaultDetail) -> (Harness, Rc<Heard>, runtime_scene::Realized<host_mock::Node>) {
        let h = harness(width);
        let heard: Rc<Heard> = Rc::default();
        install_url_sync_service(Rc::new(Service { heard: heard.clone(), page: "/", fragment: None }));
        let (_inner, element) = settings_app(default);
        let realized = h.mount(element);
        h.flush();
        deliver("myapp://#settings");
        h.flush();
        (h, heard, realized)
    }

    fn settings_nav() -> (u64, String) {
        let nav = navigator("/settings", "stack_navigator");
        (nav["depth"].as_u64().unwrap(), nav["href"].as_str().unwrap().to_string())
    }

    fn take(heard: &Heard) -> Vec<String> {
        std::mem::take(&mut *heard.0.borrow_mut())
    }

    /// T-40 (BR-40): a default whose list is in the fragment is written while
    /// it shows, taken off by narrowing and put back by widening, each in
    /// place.
    #[test]
    fn a_default_over_a_list_in_the_fragment_is_written_while_it_shows() {
        let (h, heard, realized) = open_settings(WIDE, profile_default());
        assert_eq!(settings_nav(), (1, "/#settings/profile".to_string()));
        assert_eq!(take(&heard), ["push /settings", "default /settings/profile"]);

        resize(&h, COMPACT);
        assert_eq!(settings_nav(), (1, "/#settings".to_string()));
        assert_eq!(take(&heard), ["list /settings"]);

        resize(&h, WIDE);
        assert_eq!(settings_nav(), (1, "/#settings/profile".to_string()));
        assert_eq!(take(&heard), ["default /settings/profile"]);

        // A link to it is the default on a wide window, `fold_own_link` or
        // not.
        deliver("myapp://#settings/profile");
        h.flush();
        assert_eq!(settings_nav(), (1, "/#settings/profile".to_string()));
        h.world.enter(|| drop(realized));
        clear_url_sync_service();
    }

    #[test]
    fn a_link_to_a_written_default_is_an_entry_on_a_compact_window() {
        let (h, _heard, realized) = open_settings(COMPACT, profile_default());
        assert_eq!(settings_nav(), (1, "/#settings".to_string()));
        deliver("myapp://#settings/profile");
        h.flush();
        assert_eq!(settings_nav(), (2, "/#settings/profile".to_string()));
        h.world.enter(|| drop(realized));
        clear_url_sync_service();
    }

    /// BR-32 with the default in the address: the entry goes back to the
    /// list's before the default's is pushed.
    #[test]
    fn narrowing_that_keeps_the_default_writes_the_list_under_it() {
        let (h, heard, realized) = open_settings(WIDE, profile_default().push_when_narrowed(true));
        take(&heard);
        resize(&h, COMPACT);
        assert_eq!(settings_nav(), (2, "/#settings/profile".to_string()));
        assert_eq!(take(&heard), ["list /settings", "push /settings/profile"]);
        h.world.enter(|| drop(realized));
        clear_url_sync_service();
    }

    /// T-40: with `in_fragment(false)` the address is the list's.
    #[test]
    fn a_default_kept_out_of_the_address_leaves_the_lists() {
        let (h, heard, realized) = open_settings(WIDE, profile_default().in_fragment(false));
        assert_eq!(settings_nav(), (1, "/#settings".to_string()));
        assert_eq!(take(&heard), ["push /settings"]);
        h.world.enter(|| drop(realized));
        clear_url_sync_service();
    }

    /// T-40: a list that is a page keeps its own address, unless the app
    /// asks for the default's.
    #[test]
    fn a_default_over_a_page_list_is_written_only_when_asked() {
        for (asked, href) in [(false, "/"), (true, "/#projects/42")] {
            std::thread::spawn(move || {
                let h = harness(WIDE);
                let element = stack_navigator(&HOME)
                    .screen(HOME, leaf("HOME"))
                    .screen(PROJECT, leaf("PROJECT"))
                    .present(PROJECT, Presentation::adaptive(region()))
                    .default_detail(if asked {
                        DefaultDetail::new(PROJECT, ()).in_fragment(true)
                    } else {
                        DefaultDetail::new(PROJECT, ())
                    })
                    .layout(|| {
                        let stack = inject::<StackNav>().expect("around the layout");
                        let presented = (stack.presented)();
                        view().child(navigator_outlet()).child(presented).build()
                    })
                    .build();
                let realized = h.mount(element);
                h.flush();
                assert_eq!(navigator("", "stack_navigator")["href"], href);
                h.world.enter(|| drop(realized));
            })
            .join()
            .expect("case");
        }
    }

    // --- A stack in a tab, whose detail is presented ---

    const FILE_LIST: Route<()> = Route::new("file-list", "");
    const FILE: Route<()> = Route::new("file", "/7");

    /// Tabs at the root: chat, and files, a stack whose file is presented.
    fn tabs_app() -> Element {
        let files = |_: ()| {
            stack_navigator(&FILE_LIST)
                .screen(FILE_LIST, leaf("FILE LIST"))
                .screen(FILE, leaf("FILE 7"))
                .present(FILE, Presentation::adaptive(region()))
                .layout(|| {
                    let stack = inject::<StackNav>().expect("around the layout");
                    let presented = (stack.presented)();
                    view().child(navigator_outlet()).child(presented).build()
                })
                .build()
        };
        swap_navigator(&HOME)
            .screen(HOME, leaf("CHAT"))
            .screen(FILES, files)
            .mount_policy(MountPolicy::LazyDisposing)
            .layout(|| view().child(navigator_outlet()).build())
            .build()
    }

    /// The tab was mounted by its own command, with nothing left of the path
    /// to pass on, and the fragment was dropped with it.
    #[test]
    fn regression_a_link_into_a_tab_not_yet_mounted_opens_its_adaptive_screen() {
        let h = harness(WIDE);
        let realized = h.mount(tabs_app());
        h.flush();
        deliver("myapp://files#files/7");
        h.flush();
        assert_eq!(stack_paths(&navigator("/files", "stack_navigator")), ["/files", "/files/7"]);
        h.world.enter(|| drop(realized));
    }

    #[test]
    fn a_launch_opens_an_adaptive_screen_in_a_tab() {
        let h = harness(WIDE);
        runtime_shared::inbound_link::launch("myapp://files?x=1#files/7");
        let realized = h.mount(tabs_app());
        h.flush();
        let nav = navigator("/files", "stack_navigator");
        assert_eq!(stack_paths(&nav), ["/files", "/files/7"]);
        assert_eq!(nav["href"], "/files?x=1#files/7");
        h.world.enter(|| drop(realized));
    }

    /// The tab's stack mounts after the root did, once its data loads. The
    /// launch path had been reached by then, and its fragment went with it.
    #[test]
    fn regression_a_launch_fragment_waits_for_a_stack_that_mounts_late() {
        let h = harness(WIDE);
        runtime_shared::inbound_link::launch("myapp://files#files/7");
        let ready: Rc<Cell<Option<runtime_world::Signal<bool>>>> = Rc::default();
        let fill = ready.clone();
        let el = swap_navigator(&HOME)
            .screen(HOME, leaf("CHAT"))
            .screen(FILES, move |_| {
                let on = runtime_world::signal(false);
                fill.set(Some(on));
                view()
                    .child(runtime_scene::keyed(
                        move || if on.get() { vec![0u32] } else { Vec::new() },
                        |k| *k,
                        move |_| {
                            stack_navigator(&FILE_LIST)
                                .screen(FILE_LIST, leaf("FILE LIST"))
                                .screen(FILE, leaf("FILE 7"))
                                .present(FILE, Presentation::adaptive(region()))
                                .build()
                        },
                    ))
                    .build()
            })
            .layout(|| view().child(navigator_outlet()).build())
            .build();
        let realized = h.mount(el);
        h.flush();
        h.world.enter(|| ready.get().unwrap().set(true));
        h.flush();
        assert_eq!(stack_paths(&navigator("/files", "stack_navigator")), ["/files", "/files/7"]);
        h.world.enter(|| drop(realized));
    }

    /// `/:slug` in a stack inside the root's index screen, whose base is `/`,
    /// read every anchor as a screen (BR-36).
    #[test]
    fn regression_an_anchor_is_no_screen_of_a_slug_route_under_the_index() {
        let h = harness(WIDE);
        let el = swap_navigator(&HOME)
            .screen(HOME, |_| {
                stack_navigator(&INDEX)
                    .screen(INDEX, leaf("LIST"))
                    .screen(SLUG, leaf("SLUG"))
                    .present(SLUG, Presentation::adaptive(region()))
                    .build()
            })
            .layout(|| view().child(navigator_outlet()).build())
            .build();
        runtime_shared::inbound_link::launch("myapp://#team");
        let realized = h.mount(el);
        h.flush();
        assert_eq!(stack_paths(&navigator("/", "stack_navigator")), ["/"]);
        h.world.enter(|| drop(realized));
    }

    /// A link to a page was compared with the page under the adaptive screen
    /// on show: it counted as reached, and nothing changed on screen.
    #[test]
    fn regression_a_plain_link_under_an_adaptive_screen_shows_its_page() {
        let h = harness(WIDE);
        runtime_shared::inbound_link::launch("myapp://projects#projects/42");
        let (_ctx, element) = project_app(true);
        let realized = h.mount(element);
        h.flush();
        assert!(deliver("myapp://projects"));
        h.flush();
        let nav = navigator("", "stack_navigator");
        assert_eq!(stack_paths(&nav), ["/", "/projects", "/projects/42", "/projects"]);
        assert_eq!(nav["href"], "/projects");
        h.world.enter(|| drop(realized));
    }
}
