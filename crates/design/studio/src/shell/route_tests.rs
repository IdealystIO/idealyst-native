//! Route handling against staged writes (#3912). A signal write stages
//! until the turn's flush, so a `peek` later in the same handler still
//! reads the old value. The studio's route handlers used to set
//! `s.route` and then build the frames' request from `s.route.peek()`,
//! which sent the previous route. Each test here runs its handler in one
//! turn and reads the request before any flush. That is the order a
//! browser callback runs in: the handler, then `request_flush`.
//!
//! Off wasm the bridge keeps the last request in memory (`bridge::request`),
//! so the tests read exactly what a render frame would.

use serde_json::{json, Value};

use runtime_core::{viewport_size, ViewportSize};

use super::{go_back, on_design, on_project, remount, watch_state, Studio};
use crate::bridge;

const APP: &str = "design/app.app.json";

/// An app with two routes, `home` first.
fn app_source() -> String {
    json!({"app":{"routes":[
        {"id":"home","label":"Home","path":"/","screen":"design/home.screen.json"},
        {"id":"setup","label":"Setup","path":"/setup","screen":"design/setup.screen.json"}]},
        "screens":{}})
    .to_string()
}

fn revision(source: &str) -> String {
    json!({"revision": 1, "path": APP, "source": source}).to_string()
}

/// The route the frames' request names, `None` for none.
fn requested_route() -> Option<String> {
    let request: Value = serde_json::from_str(&bridge::request()).expect("a request was written");
    request["route"].as_str().map(str::to_owned)
}

fn harness() -> (host_mock::Harness, Studio) {
    bridge::fake::reset();
    bridge::set_request(String::new());
    let h = host_mock::Harness::new();
    let s = h.world.enter(|| Studio::new(APP.to_string()));
    h.flush();
    (h, s)
}

/// An app's first revision picks its first route and must draw it. Before
/// the fix the request was built from the committed route (`""`) and
/// named none.
#[test]
fn set_then_peek_staged_read_first_revision_requests_first_route() {
    let (h, s) = harness();
    h.world.enter(|| on_design(s, "revision", &revision(&app_source())));
    assert_eq!(requested_route().as_deref(), Some("home"), "the request names the route this revision picked");
    h.flush();
    assert_eq!(h.world.enter(|| s.route.peek()), "home");
}

/// A revision that drops the chosen route falls back to the first and must
/// request it, not the route that no longer exists.
#[test]
fn set_then_peek_staged_read_dropped_route_requests_fallback() {
    let (h, s) = harness();
    h.world.enter(|| s.route.set("gone".to_string()));
    h.flush();
    h.world.enter(|| on_design(s, "revision", &revision(&app_source())));
    assert_eq!(requested_route().as_deref(), Some("home"));
}

/// A revision keeps a chosen route the app still has.
#[test]
fn revision_keeps_a_chosen_route_the_app_still_has() {
    let (h, s) = harness();
    h.world.enter(|| s.route.set("setup".to_string()));
    h.flush();
    h.world.enter(|| on_design(s, "revision", &revision(&app_source())));
    assert_eq!(requested_route().as_deref(), Some("setup"));
}

/// Following an agent's write to a route's screen shows that route. Before
/// the fix the request still named the route shown before.
#[test]
fn set_then_peek_staged_read_follow_requests_the_written_route() {
    let (h, s) = harness();
    h.world.enter(|| on_design(s, "revision", &revision(&app_source())));
    h.flush();
    assert_eq!(h.world.enter(|| s.route.peek()), "home");
    let models = json!({
        "models": [{"path": APP, "kind": "app"}, {"path": "design/setup.screen.json", "kind": "screen"}],
        "written": ["design/setup.screen.json"],
    });
    h.world.enter(|| on_project(s, "models", &models.to_string()));
    assert_eq!(requested_route().as_deref(), Some("setup"));
    h.flush();
    assert_eq!(h.world.enter(|| s.route.peek()), "setup");
}

/// Two remounts in one turn both count: the epoch is bumped from the
/// staged value, not from a `peek` of the committed one.
#[test]
fn set_then_peek_staged_read_remounts_in_one_turn_all_count() {
    let (h, s) = harness();
    h.world.enter(|| {
        remount(s);
        remount(s);
    });
    h.flush();
    assert_eq!(h.world.enter(|| s.epoch.peek()), 2);
}

/// Two screens, `a` open.
fn two_screens(written: &str) -> String {
    json!({
        "models": [
            {"path": "design/a.screen.json", "kind": "screen", "format": 3, "revision": 2},
            {"path": "design/b.screen.json", "kind": "screen", "format": 3, "revision": 2},
        ],
        "written": [written],
    })
    .to_string()
}

fn open_on(path: &str) -> (host_mock::Harness, Studio) {
    let (h, s) = harness();
    h.world.enter(|| {
        s.current.set(path.to_string());
        watch_state(s);
    });
    h.flush();
    (h, s)
}

fn write_b(h: &host_mock::Harness, s: Studio) -> String {
    h.world.enter(|| on_project(s, "models", &two_screens("design/b.screen.json")));
    h.flush();
    h.world.enter(|| s.current.peek())
}

/// #4147 bug 8: with Follow edits on, a URL naming a missing, theme or token
/// file jumped to the first app.
#[test]
fn regression_4147_8_a_hash_naming_no_design_opens_nothing_else() {
    let models = json!({
        "models": [{"path": APP, "kind": "app", "format": 3}],
        "themes": [{"path": "design/themes/brand.theme.json", "kind": "theme"}, {"path": "design/tokens.json", "kind": "tokens"}],
        "written": [],
    })
    .to_string();
    for hash in ["design/gone.screen.json", "design/themes/brand.theme.json", "design/tokens.json"] {
        let (h, s) = open_on(hash);
        h.world.enter(|| on_project(s, "models", &models));
        h.flush();
        assert_eq!(h.world.enter(|| s.current.peek()), hash);
    }
}

#[test]
fn follow_edits_opens_what_was_written_and_off_marks_it() {
    let (h, s) = open_on("design/a.screen.json");
    assert_eq!(write_b(&h, s), "design/b.screen.json");
    let (h, s) = open_on("design/a.screen.json");
    h.world.enter(|| s.follow.set(false));
    h.flush();
    assert_eq!(write_b(&h, s), "design/a.screen.json");
    let seen = h.world.enter(|| s.seen.peek());
    assert_eq!(seen.get("design/b.screen.json"), Some(&0), "marked as changed: {seen:?}");
}

#[test]
fn follow_edits_holds_still_while_a_setting_has_focus() {
    let (h, s) = open_on("design/a.screen.json");
    let pane = h.world.enter(|| s.labels.peek().settings);
    bridge::fake::focus(Some(&pane));
    assert_eq!(write_b(&h, s), "design/a.screen.json");
    bridge::fake::focus(None);
    assert_eq!(write_b(&h, s), "design/b.screen.json");
}

#[test]
fn follow_edits_holds_still_for_five_seconds_after_a_frame_is_used() {
    let (h, s) = open_on("design/a.screen.json");
    bridge::fake::set_now(10_000.0);
    bridge::fake::use_frame();
    bridge::fake::set_now(14_999.0);
    assert_eq!(write_b(&h, s), "design/a.screen.json");
    bridge::fake::set_now(15_000.0);
    assert_eq!(write_b(&h, s), "design/b.screen.json");
}

#[test]
fn go_back_returns_and_turns_follow_edits_off() {
    let (h, s) = open_on("design/a.screen.json");
    assert_eq!(write_b(&h, s), "design/b.screen.json");
    h.world.enter(|| go_back(s, &|| s.open_file("design/a.screen.json".into())));
    h.flush();
    assert_eq!(h.world.enter(|| s.current.peek()), "design/a.screen.json");
    assert!(!h.world.enter(|| s.follow.peek()));
}

#[test]
fn width_panes_and_follow_edits_read_back_from_storage() {
    let (h, s) = open_on("");
    h.world.enter(|| s.restore("/project"));
    h.flush();
    h.world.enter(|| {
        s.pick_width("custom".into());
        s.custom.set(500.0);
        s.follow.set(false);
        s.files.set(false);
        s.settings.set(false);
    });
    h.flush();
    let next = h.world.enter(|| {
        let next = Studio::new(String::new());
        watch_state(next);
        next
    });
    h.flush();
    h.world.enter(|| next.restore("/project"));
    h.flush();
    h.world.enter(|| {
        assert_eq!((next.mode.peek().as_str(), next.custom.peek()), ("custom", 500.0));
        assert!(!next.follow.peek() && !next.files.peek() && !next.settings.peek());
    });
}

#[test]
fn defaults_apply_when_storage_refuses() {
    let (h, s) = open_on("");
    // A desktop window: a phone with nothing stored starts at Fit.
    h.world.enter(|| viewport_size().set(ViewportSize::new(1440.0, 900.0)));
    bridge::fake::refuse_storage(true);
    h.world.enter(|| s.restore("/project"));
    h.flush();
    h.world.enter(|| s.files.set(false));
    h.flush();
    let next = h.world.enter(|| Studio::new(String::new()));
    h.world.enter(|| next.restore("/project"));
    h.flush();
    h.world.enter(|| {
        assert!(next.follow.peek() && next.files.peek() && next.settings.peek());
        assert_eq!(next.mode.peek(), "both");
    });
}
