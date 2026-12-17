//! `app.net()`: hold, delay or fail the app's HTTP requests by URL — the
//! robot's `net.*` functions, typed. Every request the app sends through
//! the `net` SDK is matched, server functions included (`/_srv/<name>`).
//!
//! ```ignore
//! let search = app.net().hold("/_srv/*search");
//! app.test_id("search").type_text("copper");
//! app.net().wait_held(search);                 // the search is in flight
//! app.test_id("filter-status").click();        // the filter bar rebuilds
//! app.net().release(search);
//! app.test_id("search").assert_value("copper");
//! app.net().clear();
//! ```

use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{json, Value};

use crate::App;

/// A rule's id, from [`Net::hold`] and friends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NetRule(pub u64);

/// A request a rule is holding.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct HeldRequest {
    pub request: u64,
    pub rule: u64,
    pub method: String,
    pub url: String,
}

/// The app's HTTP, through the robot. From [`App::net`].
pub struct Net<'a> {
    pub(crate) app: &'a mut App,
}

impl Net<'_> {
    fn intercept(&mut self, args: Value) -> NetRule {
        let v = self.app.call_function("net.intercept", args);
        NetRule(v["rule"].as_u64().unwrap_or_else(|| panic!("net.intercept: unexpected shape {v}")))
    }

    /// Hold requests whose URL contains `url` (`*` matches any run) until
    /// [`release`](Self::release).
    pub fn hold(&mut self, url: &str) -> NetRule {
        self.intercept(json!({ "url": url, "action": "hold" }))
    }

    /// Hold requests whose URL contains `url` for `by`, then send them.
    pub fn delay(&mut self, url: &str, by: Duration) -> NetRule {
        self.intercept(json!({ "url": url, "action": "delay", "ms": by.as_millis() as u64 }))
    }

    /// Answer requests whose URL contains `url` with HTTP `status` (and
    /// `body`), without sending them.
    pub fn fail_status(&mut self, url: &str, status: u16, body: &str) -> NetRule {
        self.intercept(json!({ "url": url, "action": "fail", "status": status, "body": body }))
    }

    /// Fail requests whose URL contains `url` with a transport error:
    /// `"network"`, `"timeout"` or `"offline"`.
    pub fn fail_error(&mut self, url: &str, error: &str) -> NetRule {
        self.intercept(json!({ "url": url, "action": "fail", "error": error }))
    }

    /// Add a rule with the full `net.intercept` arguments (`method`,
    /// `times`, …).
    pub fn intercept_with(&mut self, args: Value) -> NetRule {
        self.intercept(args)
    }

    /// The requests held now, oldest first.
    pub fn held(&mut self) -> Vec<HeldRequest> {
        let v = self.app.call_function("net.held", json!({}));
        serde_json::from_value(v.clone()).unwrap_or_else(|e| panic!("net.held: unexpected shape {v}: {e}"))
    }

    /// Wait (up to the app's timeout) until `rule` holds a request, and
    /// return the first. The app sends asynchronously after a click, so a
    /// test waits for the request to arrive before acting on it in flight.
    pub fn wait_held(&mut self, rule: NetRule) -> HeldRequest {
        let desc = format!("net.wait_held({})", rule.0);
        self.wait_for_held(&desc, rule, 1).swap_remove(0)
    }

    /// Wait (up to the app's timeout) until `rule` holds at least `n`
    /// requests at once, and return them, oldest first. For one rule that
    /// catches several requests in turn while it holds them all (a board's
    /// load, then an editor's read, then the refetch on close): wait for
    /// 1, act, wait for 2, act, wait for 3. A request released or answered
    /// meanwhile no longer counts; to wait for the one after a given
    /// request, see [`wait_held_after`](Self::wait_held_after).
    pub fn wait_held_count(&mut self, rule: NetRule, n: usize) -> Vec<HeldRequest> {
        let desc = format!("net.wait_held_count({}, {n})", rule.0);
        self.wait_for_held(&desc, rule, n.max(1))
    }

    /// Wait (up to the app's timeout) until `rule` holds a request sent
    /// after `seen` (request ids grow with every request), and return the
    /// first such. Works whether or not `seen` was released.
    ///
    /// ```ignore
    /// let load = app.net().wait_held(rule);
    /// app.net().release(rule);
    /// app.test_id("refresh").click();
    /// let refetch = app.net().wait_held_after(rule, &load);
    /// ```
    pub fn wait_held_after(&mut self, rule: NetRule, seen: &HeldRequest) -> HeldRequest {
        let desc = format!("net.wait_held_after({}, {})", rule.0, seen.request);
        let deadline = Instant::now() + self.app.timeout;
        let _wait = crate::trace::wait(&desc);
        loop {
            if let Some(h) = self.held().into_iter().find(|h| h.rule == rule.0 && h.request > seen.request) {
                return h;
            }
            if Instant::now() >= deadline {
                panic!("{desc}: rule {} held no request after {} within {:?}", rule.0, seen.request, self.app.timeout);
            }
            crate::trace::poll(Duration::from_millis(25), crate::trace::After::NotYet);
        }
    }

    /// The wait under [`wait_held`](Self::wait_held) and
    /// [`wait_held_count`](Self::wait_held_count): `rule`'s held requests
    /// once there are `n`.
    fn wait_for_held(&mut self, desc: &str, rule: NetRule, n: usize) -> Vec<HeldRequest> {
        let deadline = Instant::now() + self.app.timeout;
        let _wait = crate::trace::wait(desc);
        loop {
            let held: Vec<HeldRequest> = self.held().into_iter().filter(|h| h.rule == rule.0).collect();
            if held.len() >= n {
                return held;
            }
            if Instant::now() >= deadline {
                panic!("{desc}: rule {} holds {} of {n} requests after {:?}", rule.0, held.len(), self.app.timeout);
            }
            crate::trace::poll(Duration::from_millis(25), crate::trace::After::NotYet);
        }
    }

    /// Send on every request `rule` holds. Returns how many.
    pub fn release(&mut self, rule: NetRule) -> u64 {
        let v = self.app.call_function("net.release", json!({ "rule": rule.0 }));
        v["released"].as_u64().unwrap_or(0)
    }

    /// Answer every request `rule` holds with HTTP `status` instead.
    pub fn release_with_status(&mut self, rule: NetRule, status: u16, body: &str) -> u64 {
        let v = self.app.call_function("net.release", json!({ "rule": rule.0, "status": status, "body": body }));
        v["released"].as_u64().unwrap_or(0)
    }

    /// Remove a rule; what it holds stays held.
    pub fn remove(&mut self, rule: NetRule) {
        self.app.call_function("net.remove", json!({ "rule": rule.0 }));
    }

    /// Remove every rule and send every held request on.
    pub fn clear(&mut self) {
        self.app.call_function("net.clear", json!({}));
    }
}
