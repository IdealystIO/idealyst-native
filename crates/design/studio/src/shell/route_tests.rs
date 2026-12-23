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

use super::{on_design, on_project, remount, Studio};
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
