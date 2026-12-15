//! Waiting until the app has settled, before the robot acts or asserts.
//!
//! A screen draws first and fills in its data a moment later, so a tap
//! aimed where a control was lands on whatever slid into that spot. The
//! robot waits in the app (Espresso's idling resources, Flutter's
//! `pumpAndSettle` and Playwright's "stable" check are the precedents):
//!
//! - **Named work.** App code holds a [`busy`] guard across work a test may
//!   wait on by name (`busy("sheet-period-load")`); `wait_settled` with
//!   `ids` waits for exactly those.
//! - **Subtree** waits re-resolve the selector on each look and compare
//!   mount identities and frames. Components contribute their collector's
//!   activity once, even when they own many primitives.
//! - **Everything** (`wait_settled` with no ids, and each action's default
//!   wait): no foreground [`busy`] guard, no `net` request on the network
//!   (`test_net::in_flight`: every `#[server]` call and resource fetch; not
//!   a request a test holds, nor a `.background()` one), and no animation
//!   that finishes running ([`runtime_shared::animation::settling_count`];
//!   a `Repeat::Forever` loop is left out). Sockets, SSE, subscriptions and
//!   timers are never counted. Running stylesheet transitions count.
//!
//! Settled means nothing is pending on two looks a frame apart and nothing
//! new started between them; an action's wait also needs its target's
//! frame to be the same on both looks, so the point it taps is where the
//! element rests. Each look first runs [`settle`] (the host's
//! `flush_sync`), so staged writes are committed rather than waited on.
//!
//! One wait is bounded by `timeout_ms` (default [`DEFAULT_TIMEOUT_MS`],
//! at most [`MAX_TIMEOUT_MS`]): the transports drop a reply after 5 s. When
//! it runs out the answer is an error starting [`NOT_SETTLED`] that names
//! what is still pending; the action has not run, so a client sends it
//! again until its own test timeout.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use runtime_shared::__serde_json as serde_json;
use runtime_shared::primitives::portal::ViewportRect;

use super::{settle, ElementId, REGISTRY};

/// What every "not settled" answer starts with, so a client can tell it
/// from an action's own failure and send the call again.
pub const NOT_SETTLED: &str = "not settled";

/// A wait's bound when the call gives none, ms.
pub const DEFAULT_TIMEOUT_MS: u64 = 3_000;

/// The longest one wait may take, ms: under the 5 s the relay and the TCP
/// bridge hold a request open, so the answer always reaches the client.
pub const MAX_TIMEOUT_MS: u64 = 4_000;

/// The gap between two looks, ms: about a frame. A timer, not an
/// animation frame: a browser pauses animation frames in a hidden tab but
/// still runs timers, and the robot drives apps nobody is looking at.
const LOOK_GAP_MS: i32 = 16;

// ---------------------------------------------------------------------------
// busy guards
// ---------------------------------------------------------------------------

#[derive(Default)]
struct Guards {
    next: u64,
    /// `(guard, id, background)` of every live guard.
    live: Vec<(u64, Option<String>, bool)>,
    /// How many guards each id has started, ever.
    started: HashMap<String, u64>,
}

/// Process-wide (a guard may be dropped on another thread, inside a future).
static GUARDS: Mutex<Option<Guards>> = Mutex::new(None);
/// Foreground guards started, ever: "something new started" for the
/// everything wait.
static FOREGROUND_STARTED: AtomicU64 = AtomicU64::new(0);

fn guards<R>(f: impl FnOnce(&mut Guards) -> R) -> R {
    let mut g = GUARDS.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(Guards::default))
}

/// Work a test may wait on by name, unsettled while this is held. See
/// [`busy`].
#[must_use = "the work counts as unsettled only while the guard is held"]
pub struct Busy {
    guard: u64,
    hold: Option<runtime_world::robot_owner::Hold>,
}

/// Mark work as unsettled under `id` until the returned guard drops.
///
/// Hold it across the work, in the future that does it, so a cancelled or
/// dropped future releases it too:
///
/// ```ignore
/// let period = resource(month, move |m, _| async move {
///     let _b = robot::busy("sheet-period-load");
///     load_period(m).await
/// });
/// ```
///
/// A test then waits for it by name (`wait_settled(["sheet-period-load"])`
/// over the bridge, `App::wait_settled` in robot-test), and every robot
/// action waits for it as part of "everything" unless the guard is
/// [`background`](Busy::background). An id is a name like a `test_id`:
/// stable, saying what a person would call the work. Does nothing in a
/// build without the robot.
pub fn busy(id: impl Into<String>) -> Busy {
    guard(Some(id.into()))
}

fn guard(id: Option<String>) -> Busy {
    let guard = guards(|g| {
        g.next += 1;
        if let Some(name) = &id {
            *g.started.entry(name.clone()).or_default() += 1;
        }
        g.live.push((g.next, id, false));
        g.next
    });
    FOREGROUND_STARTED.fetch_add(1, Ordering::AcqRel);
    Busy {
        guard,
        hold: runtime_world::robot_owner::current().map(|o| o.hold()),
    }
}

/// Hold foreground work for the current component without assigning a public id.
pub fn busy_owned() -> Busy {
    guard(None)
}

impl Busy {
    /// Leave this work out of "everything": a wait names it to wait for it.
    /// For work that recurs or stays open (one round of a poll, a socket's
    /// first sync), which would otherwise keep every action waiting.
    pub fn background(mut self) -> Self {
        self.hold = None;
        let was_foreground = guards(|g| match g.live.iter_mut().find(|(id, _, _)| *id == self.guard) {
            Some((_, _, bg)) => !std::mem::replace(bg, true),
            None => false,
        });
        if was_foreground {
            // Undo `busy`'s count: it never was foreground work.
            FOREGROUND_STARTED.fetch_sub(1, Ordering::AcqRel);
        }
        self
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        let guard = self.guard;
        guards(|g| g.live.retain(|(id, _, _)| *id != guard));
    }
}

// ---------------------------------------------------------------------------
// One look
// ---------------------------------------------------------------------------

/// What a wait waits for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Settle {
    /// Everything the app counts (module docs).
    All,
    /// Only the [`busy`] guards with these ids, foreground or background.
    Ids(Vec<String>),
    /// Re-resolve this locator on every look, including after a remount.
    Subtree(serde_json::Value),
}

/// The app at one moment, as a wait compares two of them.
#[derive(Clone, Debug, PartialEq)]
struct Look {
    pending: Vec<String>,
    /// Grows whenever matching work starts.
    started: u64,
    frame: Option<ViewportRect>,
    subtree: Vec<(u64, Option<ViewportRect>)>,
}

/// Name each id once, with a count when several guards hold it.
fn named(ids: impl Iterator<Item = String>) -> Vec<String> {
    let mut counts: Vec<(String, usize)> = Vec::new();
    for id in ids {
        match counts.iter_mut().find(|(n, _)| *n == id) {
            Some((_, c)) => *c += 1,
            None => counts.push((id, 1)),
        }
    }
    counts
        .into_iter()
        .map(|(id, n)| {
            if n > 1 {
                format!("`{id}` ×{n}")
            } else {
                format!("`{id}`")
            }
        })
        .collect()
}

/// What is still pending for `what`, worst first (named work, requests,
/// animations), and the started stamp. Does not flush.
pub(crate) fn pending(what: &Settle) -> (Vec<String>, u64) {
    match what {
        Settle::All => {
            let busy: Vec<String> = guards(|g| {
                g.live
                    .iter()
                    .filter(|(_, _, bg)| !bg)
                    .map(|(_, id, _)| id.clone().unwrap_or_else(|| "component work".into()))
                    .collect()
            });
            let mut out = named(busy.into_iter());
            out.extend(test_net::in_flight());
            let checks: Vec<_> = REGISTRY.with(|r| {
                r.borrow()
                    .entries
                    .iter()
                    .flatten()
                    .filter_map(|e| e.actions.style_transition_active.clone())
                    .collect()
            });
            if checks.into_iter().any(|check| check()) {
                out.push("style transition".into());
            }
            let anims = runtime_shared::animation::settling_count();
            if anims > 0 {
                out.push(if anims == 1 {
                    "1 animation".into()
                } else {
                    format!("{anims} animations")
                });
            }
            (out, FOREGROUND_STARTED.load(Ordering::Acquire) + test_net::started())
        }
        Settle::Subtree(selector) => {
            let sample = subtree(selector);
            (sample.pending, sample.started)
        }
        Settle::Ids(ids) => guards(|g| {
            let live = g
                .live
                .iter()
                .filter_map(|(_, id, _)| id.as_ref().filter(|name| ids.contains(name)).cloned());
            let started = ids.iter().map(|id| g.started.get(id).copied().unwrap_or(0)).sum();
            (named(live), started)
        }),
    }
}

fn target_frame(target: Option<ElementId>) -> Option<ViewportRect> {
    let id = target?;
    REGISTRY
        .with(|r| r.borrow().get(id).and_then(|e| e.actions.absolute_frame.clone()))
        .and_then(|f| f())
}

fn subtree(selector: &serde_json::Value) -> Look {
    let mut sample = Look {
        pending: vec![],
        started: 0,
        frame: None,
        subtree: vec![],
    };
    let query = match super::bridge::parse_query(selector) {
        Ok(q) => q,
        Err(e) => {
            sample.pending.push(e);
            return sample;
        }
    };
    let matches = super::Robot::new().find_all(query);
    let index = selector["nth"].as_u64();
    if index.is_none() && matches.len() > 1 && selector["test_id"].is_string() {
        sample
            .pending
            .push("ambiguous test_id, scope with within or nth".into());
        return sample;
    }
    let Some(root) = matches.get(index.unwrap_or(0) as usize) else {
        sample.pending.push("no element matches".into());
        return sample;
    };
    let nodes = REGISTRY.with(|r| {
        let reg = r.borrow();
        // An ancestor that already owns the container is outside the
        // selected component. Stop there when peeling transparent wrappers.
        let outside = reg
            .get(root.id)
            .and_then(|e| e.parent)
            .and_then(|p| reg.mounts.get(&p))
            .and_then(|(_, owner)| owner.as_ref());
        let mut stack = vec![root.id];
        let mut nodes = Vec::new();
        let mut owners = std::collections::HashSet::new();
        while let Some(id) = stack.pop() {
            let Some(entry) = reg.get(id) else { continue };
            let (mount, owner) = &reg.mounts[&id];
            nodes.push((id, *mount, entry.actions.style_transition_active.clone()));
            let mut cursor = owner.as_ref();
            while let Some(scope) = cursor {
                if outside.is_some_and(|outer| outer.same(scope)) || !owners.insert(scope.collector) {
                    break;
                }
                let (live, starts) = scope.counts();
                sample.started += starts as u64;
                if live > 0 {
                    sample.pending.push(format!("{live} component operations"));
                }
                cursor = scope.parent.as_deref();
            }
            stack.extend(entry.children.iter().rev());
        }
        nodes
    });
    sample.subtree = nodes
        .into_iter()
        .map(|(id, mount, check)| {
            if check.is_some_and(|check| check()) {
                sample.pending.push("style transition".into());
            }
            (mount, target_frame(Some(id)))
        })
        .collect();
    sample
}

fn look(what: &Settle, target: Option<ElementId>) -> Look {
    settle();
    if let Settle::Subtree(selector) = what {
        return subtree(selector);
    }
    let (pending, started) = pending(what);
    Look {
        pending,
        started,
        frame: target_frame(target),
        subtree: vec![],
    }
}

fn frame_str(f: Option<ViewportRect>) -> String {
    match f {
        Some(r) => format!("({}, {}, {}×{})", r.x, r.y, r.width, r.height),
        None => "no frame".into(),
    }
}

/// The "not settled" answer for the last two looks.
fn not_settled(after_ms: u64, prev: Option<&Look>, last: &Look) -> String {
    let mut why: Vec<String> = Vec::new();
    if !last.pending.is_empty() {
        why.push(format!("still pending: {}", last.pending.join(", ")));
    }
    if let Some(prev) = prev {
        if prev.frame != last.frame {
            why.push(format!(
                "the element is still moving ({} then {})",
                frame_str(prev.frame),
                frame_str(last.frame)
            ));
        } else if prev.subtree != last.subtree {
            why.push("the subtree changed or moved".into());
        } else if prev.started != last.started && last.pending.is_empty() {
            why.push("new work keeps starting".into());
        }
    }
    if why.is_empty() {
        why.push("no quiet frame yet".into());
    }
    format!("{NOT_SETTLED} after {after_ms} ms: {}", why.join("; "))
}

/// Two looks a frame apart agree that the app has settled.
fn quiet(prev: &Look, now: &Look) -> bool {
    prev.pending.is_empty()
        && now.pending.is_empty()
        && prev.started == now.started
        && prev.frame == now.frame
        && prev.subtree == now.subtree
}

/// One immediate check, for a caller that can't wait (in-process
/// `invoke_command`): flush, then `Ok` when nothing is pending now.
pub(crate) fn check_now(what: &Settle) -> Result<(), String> {
    let now = look(what, None);
    if now.pending.is_empty() {
        Ok(())
    } else {
        Err(not_settled(0, None, &now))
    }
}

// ---------------------------------------------------------------------------
// The wait
// ---------------------------------------------------------------------------

/// The bound a call asked for (`timeout_ms`), defaulted and capped.
pub(crate) fn timeout_of(args: &serde_json::Value) -> Result<u64, String> {
    match &args["timeout_ms"] {
        serde_json::Value::Null => Ok(DEFAULT_TIMEOUT_MS),
        v => v
            .as_u64()
            .map(|ms| ms.min(MAX_TIMEOUT_MS))
            .ok_or_else(|| format!("'timeout_ms' must be a whole number of ms, got {v}")),
    }
}

/// What a call waits for: `ids` (`wait_settled`) or `settle` (an action),
/// an array of strings; everything when absent or empty.
pub(crate) fn settle_of(args: &serde_json::Value, key: &str) -> Result<Settle, String> {
    if key == "ids" && !args["selector"].is_null() {
        if !args["ids"].is_null() {
            return Err("choose ids or selector".into());
        }
        let selector = &args["selector"];
        super::bridge::parse_query(selector)?;
        if !selector["nth"].is_null() && selector["nth"].as_u64().is_none() {
            return Err("nth must be a nonnegative integer".into());
        }
        return Ok(Settle::Subtree(selector.clone()));
    }
    match &args[key] {
        serde_json::Value::Null => Ok(Settle::All),
        serde_json::Value::Array(ids) => {
            let ids: Vec<String> = ids
                .iter()
                .map(|v| {
                    v.as_str()
                        .map(str::to_string)
                        .ok_or_else(|| format!("'{key}' must list ids as strings, got {v}"))
                })
                .collect::<Result<_, _>>()?;
            Ok(if ids.is_empty() { Settle::All } else { Settle::Ids(ids) })
        }
        v => Err(format!("'{key}' must be an array of ids, got {v}")),
    }
}

struct Wait {
    what: Settle,
    target: Option<ElementId>,
    timeout_ms: u64,
    began_us: u64,
    /// Looks taken: a floor on the time waited where the clock reads 0.
    looks: u64,
    prev: Option<Look>,
    done: Box<dyn FnOnce(Result<u64, String>)>,
}

impl Wait {
    fn waited_ms(&self) -> u64 {
        let by_clock = runtime_shared::time::now_micros().saturating_sub(self.began_us) / 1_000;
        by_clock.max(self.looks.saturating_sub(1) * LOOK_GAP_MS as u64)
    }

    fn step(mut self) {
        let now = look(&self.what, self.target);
        self.looks += 1;
        if let Some(prev) = &self.prev {
            if quiet(prev, &now) {
                let waited = self.waited_ms();
                return (self.done)(Ok(waited));
            }
        }
        let waited = self.waited_ms();
        if waited >= self.timeout_ms {
            let msg = not_settled(waited, self.prev.as_ref(), &now);
            return (self.done)(Err(msg));
        }
        self.prev = Some(now);
        runtime_shared::scheduling::after_ms_detached(LOOK_GAP_MS, move || self.step());
    }
}

/// Wait until `what` has settled (and `target`'s frame has held still),
/// then call `done` with the ms waited, or with a [`NOT_SETTLED`] error
/// once `timeout_ms` passes. Needs the host's scheduler: without one (a
/// unit test that never installed it) a timer would run at once, so the
/// wait is one [`check_now`].
pub(crate) fn wait(
    what: Settle,
    target: Option<ElementId>,
    timeout_ms: u64,
    done: impl FnOnce(Result<u64, String>) + 'static,
) {
    if !runtime_shared::scheduling::is_scheduler_installed() {
        return done(check_now(&what).map(|()| 0));
    }
    Wait {
        what,
        target,
        timeout_ms,
        began_us: runtime_shared::time::now_micros(),
        looks: 0,
        prev: None,
        done: Box::new(done),
    }
    .step();
}
