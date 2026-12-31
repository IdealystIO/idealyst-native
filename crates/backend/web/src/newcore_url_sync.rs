//! Browser URL sync for outlet navigators — the web implementation of
//! `runtime_vocabulary::handlers::nav_url_sync`'s [`UrlSyncService`].
//!
//! Installed by [`crate::newcore::start_in`] and registered into by the
//! swap/stack mount handlers. It provides owned-slice comparison,
//! self-pop echo swallowing, reconciling echo suppression and the
//! cold-start history seed. Wiring notes:
//!
//! - Dispatch STAGES (the driver commits on the next flush), so the
//!   reconciling state is captured at dispatch time as
//!   [`UrlSyncService::before_command`]'s suppress bit — the driver
//!   skips `after_commit` for reconciler echoes.
//! - The handlers mount synchronously, so the history seed runs inline
//!   at registration.
//! - Deep-link boot needs nothing here: `url_provider::install_url_provider`
//!   seeds `runtime_shared`'s initial-path slot from
//!   `window.location.pathname`, and the vocabulary navigator handlers peek
//!   it during `resolve_initial`. Both installs sit in the same
//!   `BuiltinSet::nav_services` closure at the boot seam and both run
//!   before the app builds, so that ordering holds. Deep-link REBUILD
//!   does need this module: the slot is cleared once the root subtree is
//!   up, so a navigator mounting later reads the live address bar
//!   through `UrlSyncService::current_url` (implemented below over the
//!   same [`HistoryPort`], which is what lets the tests drive it).
//! - A programmatic pop's `history.back()` is ASYNCHRONOUS (Chrome
//!   round-trips it through the browser process; 80–200 ms under CPU
//!   load), so every history write issued while one is in flight is
//!   serialized behind its echo — see [`HistoryOp`].
//! - Every entry this module creates is TAGGED in `history.state` (see
//!   [`EntryTag`]), so a popstate is attributed by the entry it landed
//!   on, not by counting: only a landing on the exact entry our
//!   in-flight back targets is its echo; anything else is the user's
//!   navigation and is reconciled, even while our back is pending.
//! - Popstate dispatch only STAGES commands, so the listener calls
//!   [`crate::newcore::schedule_flush`] afterwards — popstate is a raw
//!   DOM event outside every wrapped author callback.
//! - An adaptive screen is written in the fragment, over the page it opened
//!   on (`nav_address`, `/files#settings/profile`). Only this module
//!   converts: `active_owned`, the recorded history and every command stay in
//!   a screen's own path. A navigator says which of its paths go there
//!   (`NavSyncRegistration::in_fragment`) and whether it sits inside such a
//!   screen, where everything does.
//! - Scroll position is not this module's: the navigators move the scroll
//!   surface around their outlet themselves, on every backend, and keep
//!   each history entry's offset in their own record. A dispatch this
//!   module reports as its echo is a history walk, and
//!   `UrlSyncService::history_walk` tells them which way it went
//!   ([`walk_between`]), so a walk lands on the right entry even when the
//!   same URL is both behind and ahead.
//! - [`install`] sets `history.scrollRestoration = "manual"`. The browser's
//!   own restore (`"auto"`) can't do this job: it restores only the
//!   document's scroll, while a page scroller is usually a `scroll_view`
//!   element around the outlet; it restores when `popstate` fires, before
//!   the navigator has committed the screen it lands on, so a page whose
//!   content isn't built yet is clamped short; and its write and the
//!   navigator's would land on the same scroller in an order neither
//!   controls. The browser does keep its restore across a reload, which
//!   the navigators' in-memory record doesn't.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use runtime_shared::primitives::navigator::{
    split_query, with_query, NavCommand, QueryParams,
};
use runtime_vocabulary::handlers::nav_address::{self, screen_of, split};
use runtime_vocabulary::handlers::nav_url_sync::{
    CommittedKind, DefaultAddress, FragmentSource, HistoryWalk, NavSyncKind, NavSyncRegistration, UrlSyncService,
};

// ---------------------------------------------------------------------------
// Browser History surface (same calls url_provider.rs makes)
// ---------------------------------------------------------------------------
//
// Routed through a swappable port so the browser-history CONTRACT is
// testable: the op sequence (`push:/x`, `replace:/x`, `back`) is the
// observable, and a real `window.history` cannot report it — nor can a
// test let a root pop actually leave the page. The tests' `SimHistory`
// fake drives this module through [`HistoryPort`].
//
// Production installs nothing: the `None` slot means the real calls
// below, unchanged (one thread-local read per history op, and history
// ops happen once per navigation).

/// The platform History API surface. `None` (production) ⇒ the real
/// `window.history` calls.
pub(crate) struct HistoryPort {
    pub(crate) current_path: Box<dyn Fn() -> String>,
    /// The CURRENT entry's tag (`history.state`), `None` when untagged.
    pub(crate) current_tag: Box<dyn Fn() -> Option<EntryTag>>,
    pub(crate) push_state: Box<dyn Fn(&str, EntryTag)>,
    pub(crate) replace_state: Box<dyn Fn(&str, EntryTag)>,
    pub(crate) history_back: Box<dyn Fn()>,
}

thread_local! {
    static HISTORY_PORT: RefCell<Option<HistoryPort>> = const { RefCell::new(None) };
}

/// Install a fake history surface (tests). Cleared by [`reset`].
///
/// Test-only: production leaves the slot `None` (see the module note
/// above), so this is gated rather than left to trip `dead_code`.
#[cfg(test)]
pub(crate) fn install_history_port(port: HistoryPort) {
    HISTORY_PORT.with(|p| *p.borrow_mut() = Some(port));
}

/// The current platform URL, path AND query.
///
/// The query is included because it carries the screen's navigation state
/// (see `ScreenState`): reading `location.pathname()` alone made a cold
/// load of `/items/5?tab=notes` silently drop `tab`, so a shared or
/// reloaded link rebuilt the screen without the state it encoded. Routing
/// still runs on the path — every consumer splits with `split_query`.
fn pathname() -> String {
    if let Some(p) = HISTORY_PORT.with(|p| p.borrow().as_ref().map(|p| (p.current_path)())) {
        // The fake's current entry may carry a fragment; `location`'s
        // `pathname` + `search` never do, and routing must not see one.
        return p.split('#').next().unwrap_or("").to_string();
    }
    web_glue::dom::window()
        .and_then(|w| {
            let loc = w.location();
            let path = loc.pathname().ok()?;
            // `search` includes its own leading `?` and is `""` when absent.
            let search = loc.search().unwrap_or_default();
            Some(format!("{path}{search}"))
        })
        .unwrap_or_else(|| "/".to_string())
}

/// The current entry's fragment, `#name` or `""`: what the address bar
/// shows after the path and query. Kept when this module rewrites the
/// entry it boots on, so a cold load of `/about#team` keeps its anchor
/// (`nav_anchor` reads it from the launch URL and scrolls there).
fn current_hash() -> String {
    if let Some(p) = HISTORY_PORT.with(|p| p.borrow().as_ref().map(|p| (p.current_path)())) {
        return p.find('#').map(|i| p[i..].to_string()).filter(|h| h.len() > 1).unwrap_or_default();
    }
    web_glue::dom::window().and_then(|w| w.location().hash().ok()).unwrap_or_default()
}

/// The anchor the dispatch being written carries
/// (`nav_url_sync::staging_fragment`), without its `#`.
fn staging_anchor() -> Option<String> {
    runtime_vocabulary::handlers::nav_url_sync::staging_fragment().map(|f| f.trim_start_matches('#').to_string())
}

/// The whole address the browser shows: path, query and fragment.
fn browser_address() -> String {
    pathname() + &current_hash()
}

/// The address as it stands once every write issued so far has applied. A
/// `history.back()` of ours in flight leaves `location` behind it.
fn current_address() -> String {
    PENDING_BACK
        .with(|c| c.get())
        .and_then(|_| LOGICAL.with(|a| a.borrow().clone()))
        .unwrap_or_else(browser_address)
}

fn set_logical(address: &str) {
    LOGICAL.with(|a| *a.borrow_mut() = Some(address.to_string()));
}

/// The adaptive screen `address` has open, as `/path?query`, with its
/// anchor. Only meaningful while a navigator shows one: an anchor name
/// reads the same way.
fn screen_in(address: &str) -> Option<(String, Option<String>)> {
    split(address).fragment.and_then(screen_of).map(|s| (s.screen, s.anchor.map(str::to_string)))
}

// ---------------------------------------------------------------------------
// Entry tags (exact popstate attribution)
// ---------------------------------------------------------------------------
//
// WHY (bug: a user Back/Forward racing a programmatic pop was swallowed):
// `popstate` says nothing about WHICH traversal caused it, so it cannot be
// attributed by counting (taking the first popstate after our
// `history.back()` as its echo). Chrome resolves every traversal
// against the entry the previous one is heading to, fixed at call time
// (probed in headless Chrome, from `/p1` with `/p2`,`/p3` ahead:
// `forward(); back()` → ONE popstate, on `/p2` — the back resolved to the
// committed entry and was dropped; `go(2); back()` → `/p3` then `/p2`).
// So when the user's traversal is ahead of ours (pressed just before an
// app handler popped), the first popstate is the USER's. Counting
// swallows it: the screen shows the popped-to route while the address
// bar names the user's — and when Chrome drops our back, nothing ever
// repairs it.
//
// So every entry this module creates carries `{ s, i, ps, pi }` under
// [`STATE_KEY`] in its `history.state` — its own key (`s` = a random
// per-document session, `i` = a per-session counter) and its
// predecessor's key. A self back records the CURRENT entry's predecessor
// as its exact target; a popstate is its echo only if it lands on that
// entry. Anything else is a user navigation: reconcile it, and cancel the
// pending back's bookkeeping (see [`handle_popstate`]).
//
// The predecessor link lives in the entry, not in module state, so it
// survives everything that keeps `history.state`: a reload, a
// back/forward-cache restore, a later document of this tab. The session
// half of the key is what keeps a reloaded document's restarted counter
// from colliding with ids an earlier document already wrote.

/// The `history.state` property this module owns. The rest of an
/// object state belongs to whoever put it there (an app, a router,
/// `deep_link::replace_url`) and is preserved on replace.
///
/// The JS snippets below spell it literally (they are string literals);
/// the constant is what the tests read it by.
#[cfg(test)]
pub(crate) const STATE_KEY: &str = "__idealyst_nav";

/// One history entry's identity: the document session that minted it
/// and that session's counter. Both stay below 2^53, so they round-trip
/// through a JS number exactly.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct EntryKey {
    pub(crate) session: u64,
    pub(crate) id: u64,
}

/// The tag stored in an entry's `history.state`: its own key, plus the
/// key of the entry directly below it when that entry is ours (`None`
/// below the first entry the app tagged — the page it was loaded over).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct EntryTag {
    pub(crate) key: EntryKey,
    pub(crate) prev: Option<EntryKey>,
}

web_glue::import! {
    // 1 and the current entry's tag as "s,i,ps,pi" (prev fields empty
    // when absent) written to `out`; 0 when untagged or no window.
    fn js_read_entry_tag(out: usize) -> u32 =
        "(o) => { if (typeof window === 'undefined') return 0; \
           const st = window.history.state; \
           const t = st !== null && typeof st === 'object' ? st.__idealyst_nav : undefined; \
           if (t === null || typeof t !== 'object' || typeof t.s !== 'number' || typeof t.i !== 'number') return 0; \
           const p = typeof t.ps === 'number' && typeof t.pi === 'number'; \
           G.retStr(p ? `${t.s},${t.i},${t.ps},${t.pi}` : `${t.s},${t.i},,`, o); return 1; }";
    // push (r = 0) or replace (r = 1) with the tag. A push starts a new
    // entry, so its state is the tag alone. A replace keeps the entry's
    // other state: a plain object is copied with the tag set; a non-plain
    // state (a string, an array, a class instance some app stored) is
    // written back untouched and the entry stays untagged — it cannot
    // carry the tag without changing the app's value. `replaceState`
    // throws a SecurityError for a cross-origin URL; swallowed like the
    // untagged calls always were. `ku` = keep the URL: the call omits it,
    // so the entry's address — fragment included — is untouched.
    #[catch]
    fn js_write_entry(r: u32, s: f64, i: f64, hp: u32, ps: f64, pi: f64, ku: u32, up: usize, ul: usize) =
        "(r, s, i, hp, ps, pi, ku, up, ul) => { if (typeof window === 'undefined') return; \
           const h = window.history, url = ku ? undefined : G.str(up, ul); \
           const tag = { s, i, ps: hp ? ps : null, pi: hp ? pi : null }; \
           let st = { __idealyst_nav: tag }; \
           if (r) { const cur = h.state; \
             if (cur !== null && cur !== undefined) { \
               const proto = typeof cur === 'object' ? Object.getPrototypeOf(cur) : undefined; \
               st = proto === Object.prototype || proto === null \
                 ? Object.assign({}, cur, { __idealyst_nav: tag }) : cur; } \
             if (ku) h.replaceState(st, ''); else h.replaceState(st, '', url); } \
           else h.pushState(st, '', url); }";
    // A random session id in [1, 2^53 - 1).
    fn js_session_seed() -> f64 = "() => 1 + Math.floor(Math.random() * 9007199254740990)";
}

thread_local! {
    /// The tag of the entry the browser was on as of the last write or
    /// `popstate` this module saw: the entry a walk leaves.
    static SHOWN_TAG: Cell<Option<EntryTag>> = const { Cell::new(None) };
    /// The direction of the walk being reconciled, for
    /// `UrlSyncService::history_walk` (`Unknown` outside one).
    static WALK: Cell<HistoryWalk> = const { Cell::new(HistoryWalk::Unknown) };
    /// This document's session id (lazily drawn; 0 = not yet).
    static SESSION: Cell<u64> = const { Cell::new(0) };
    /// The next entry id this session mints.
    static NEXT_HISTORY_ID: Cell<u64> = const { Cell::new(1) };
}

fn session() -> u64 {
    SESSION.with(|s| {
        if s.get() == 0 {
            let seed = if web_glue::dom::window().is_some() {
                (unsafe { js_session_seed() }) as u64
            } else {
                1
            };
            s.set(seed.max(1));
        }
        s.get()
    })
}

/// Start a new document session (tests: simulate a reload — the counter
/// restarts at 1, exactly as a fresh document's would).
#[cfg(test)]
pub(crate) fn begin_session_for_tests(session: u64) {
    SESSION.with(|s| s.set(session));
    NEXT_HISTORY_ID.with(|c| c.set(1));
}

fn mint_key() -> EntryKey {
    let id = NEXT_HISTORY_ID.with(|c| {
        let v = c.get();
        c.set(v + 1);
        v
    });
    EntryKey { session: session(), id }
}

/// The current entry's tag; `None` for an entry no session of this app
/// tagged (one the page was loaded over, or one app code wrote itself).
fn current_tag() -> Option<EntryTag> {
    if let Some(t) = HISTORY_PORT.with(|p| p.borrow().as_ref().map(|p| (p.current_tag)())) {
        return t;
    }
    web_glue::dom::window()?;
    let mut hit = 0;
    let raw = web_glue::string::receive(|o| hit = unsafe { js_read_entry_tag(o) });
    if hit == 0 {
        return None;
    }
    parse_tag(&raw)
}

/// Which way the browser walked from entry `from` to entry `to`.
///
/// A step of one entry is read off the predecessor links: `to` is the
/// entry `from` was pushed over (Back), or was pushed over `from`
/// (Forward). A jump of several entries is read off the counter: within
/// one document session a later entry always has the larger id, as a push
/// drops every entry ahead before it adds its own. Across sessions (a
/// reload in between) with no link between them, it can't be told.
pub(crate) fn walk_between(from: Option<EntryTag>, to: Option<EntryTag>) -> HistoryWalk {
    let (Some(from), Some(to)) = (from, to) else { return HistoryWalk::Unknown };
    if to.key == from.key {
        HistoryWalk::Unknown
    } else if from.prev == Some(to.key) {
        HistoryWalk::Back
    } else if to.prev == Some(from.key) {
        HistoryWalk::Forward
    } else if to.key.session == from.key.session {
        if to.key.id < from.key.id {
            HistoryWalk::Back
        } else {
            HistoryWalk::Forward
        }
    } else {
        HistoryWalk::Unknown
    }
}

fn parse_tag(raw: &str) -> Option<EntryTag> {
    let mut parts = raw.split(',');
    let num = |p: Option<&str>| p.and_then(|v| v.parse::<u64>().ok());
    let key = EntryKey { session: num(parts.next())?, id: num(parts.next())? };
    let prev = match (num(parts.next()), num(parts.next())) {
        (Some(session), Some(id)) => Some(EntryKey { session, id }),
        _ => None,
    };
    Some(EntryTag { key, prev })
}

/// Write `tag` with a push or a replace. `url: None` (replace only)
/// keeps the entry's address as it is.
fn write_entry(url: Option<&str>, tag: EntryTag, replace: bool) {
    let routed = HISTORY_PORT.with(|p| {
        p.borrow().as_ref().map(|p| {
            let url = url.map(str::to_string).unwrap_or_else(|| (p.current_path)());
            if replace {
                (p.replace_state)(&url, tag)
            } else {
                (p.push_state)(&url, tag)
            }
        })
    });
    if routed.is_some() || web_glue::dom::window().is_none() {
        SHOWN_TAG.with(|c| c.set(current_tag()));
        return;
    }
    let (p, l) = web_glue::string::abi(url.unwrap_or(""));
    let (hp, ps, pi) = match tag.prev {
        Some(k) => (1, k.session as f64, k.id as f64),
        None => (0, 0.0, 0.0),
    };
    let _ = unsafe {
        js_write_entry(
            replace as u32,
            tag.key.session as f64,
            tag.key.id as f64,
            hp,
            ps,
            pi,
            url.is_none() as u32,
            p,
            l,
        )
    };
    // Read back rather than assumed: a replace over an app's non-object
    // state leaves the entry untagged (`js_write_entry`).
    SHOWN_TAG.with(|c| c.set(current_tag()));
}

/// `pushState` a new entry, linked to the one it covers.
///
/// An untagged entry being covered is adopted first (tagged in place,
/// address untouched): without a key below it, a programmatic pop from
/// the new entry would have no exact landing to match. That is the
/// common case, not an edge — the root's boot claim only runs for a
/// launch-resolved root, so a root mounted after the launch slot cleared
/// (or a page whose first entry predates the app) pushes over an
/// untagged entry.
fn push_state(url: &str) {
    let below = match current_tag() {
        Some(t) => Some(t.key),
        None => {
            write_entry(None, EntryTag { key: mint_key(), prev: None }, true);
            // `None` when the entry's state is the app's own non-object
            // value, which the write leaves untagged.
            current_tag().map(|t| t.key)
        }
    };
    write_entry(Some(url), EntryTag { key: mint_key(), prev: below }, false);
}

/// `replaceState` the current entry. Same entry, same identity: a tagged
/// entry keeps its tag (its successors' `prev` links name that key — a
/// reload's boot claim must not orphan them); an untagged one is adopted
/// with a fresh key and an unknown predecessor.
fn replace_state(url: &str) {
    let tag = current_tag().unwrap_or_else(|| EntryTag { key: mint_key(), prev: None });
    write_entry(Some(url), tag, true);
}

// ---------------------------------------------------------------------------
// Serialized history ops (writes wait out an in-flight self-initiated back)
// ---------------------------------------------------------------------------
//
// WHY (bug: `pop()` then `push()` in one turn left the address bar on the
// screen BELOW the one shown): `history.back()` only QUEUES a traversal —
// the browser moves `location` and fires `popstate` later, after a
// browser-process round trip. A `pushState`/`replaceState` issued in that
// window lands on the entry being LEFT, and then the traversal moves the
// browser off it. Measured in headless Chrome: `back(); pushState("/p2")`
// from `/p1` over `/p0` ends on `/p0` with one popstate (and
// `back(); replaceState(..)` likewise), which the echo swallow then
// accepted as our own pop — the UI showed the pushed screen while the
// URL named the popped-to one, and the next browser Back went wrong.
// A user hits it with any handler that pops and then navigates (the
// common "replace this screen" shape), or by tapping a link while a
// back is still traversing — a window CPU load stretches past 200 ms.
//
// So while a self-initiated back is pending, browser history ops are
// queued in issue order and replayed when its echo arrives; a queued
// `Back` re-arms the wait, so `pop, push, pop` plays out as three
// sequential moves rather than two backs racing one push. Nothing is
// deferred in the steady state: with no back in flight each op applies
// synchronously, exactly as before (one TLS read per op).

/// One browser History API call, deferred while a self-initiated
/// `history.back()` has not traversed yet.
enum HistoryOp {
    Push(String),
    Replace(String),
    /// A programmatic pop's `history.back()`; applying it arms
    /// [`PENDING_BACK`] so its echo is swallowed. The [`Landing`] is what
    /// the address bar must read afterwards, when the browser's entry below
    /// may not be it.
    Back(Option<Landing>),
}

/// The address a pop has to leave in the address bar, where the browser's
/// entry below may not read so.
struct Landing {
    nav: u64,
    /// The revealed screen.
    owned: String,
    query: QueryParams,
    url: String,
    /// The pop left or revealed a screen in the fragment, so the whole
    /// address is compared.
    in_fragment: bool,
    /// The step was rebuilt after a reload: with nothing of ours below,
    /// write instead of going back.
    reload: bool,
}

/// A self-initiated `history.back()` whose popstate has not arrived.
#[derive(Clone, Copy)]
struct PendingBack {
    /// The entry it lands on: the predecessor recorded in the tag of the
    /// entry it left. `None` when that entry is untagged or does not know
    /// its predecessor — then nothing can be matched and the FIRST
    /// popstate is taken as the echo (the attribution this module had
    /// before entries were tagged; reachable only after app code or a
    /// fragment link wrote an entry we then navigated from).
    target: Option<EntryKey>,
}

/// Issue `op` now, or queue it behind the pending self-initiated back.
fn history_op(op: HistoryOp) {
    if let HistoryOp::Push(url) | HistoryOp::Replace(url) = &op {
        set_logical(url);
    }
    if PENDING_BACK.with(|c| c.get()).is_some() {
        QUEUED_HISTORY_OPS.with(|q| q.borrow_mut().push(op));
        return;
    }
    apply_history_op(op);
}

fn apply_history_op(op: HistoryOp) {
    match op {
        HistoryOp::Push(url) => push_state(&url),
        HistoryOp::Replace(url) => replace_state(&url),
        HistoryOp::Back(landing) => {
            // Read BEFORE the call: the entry being left names the one
            // the traversal lands on.
            let target = current_tag().and_then(|t| t.prev);
            // After a reload, with nothing of ours below, backing would
            // leave the app: the revealed screen takes over this entry.
            if let (Some(landing @ Landing { reload: true, .. }), None) = (&landing, target) {
                replace_state(&landing.url);
                return;
            }
            PENDING_BACK.with(|c| c.set(Some(PendingBack { target })));
            PENDING_LANDING.with(|c| *c.borrow_mut() = landing);
            history_back();
        }
    }
}

/// The pending self-back has traversed: replay the queued ops in issue
/// order, stopping after a `Back` (its own echo resumes the replay).
fn drain_queued_history_ops() {
    while PENDING_BACK.with(|c| c.get()).is_none() {
        let next = QUEUED_HISTORY_OPS.with(|q| {
            let mut q = q.borrow_mut();
            (!q.is_empty()).then(|| q.remove(0))
        });
        let Some(op) = next else { break };
        apply_history_op(op);
    }
}

/// The pending self-back landed: write the URL it had to leave there, if
/// the entry it landed on reads otherwise.
fn settle_landing() {
    let Some(landing) = PENDING_LANDING.with(|c| c.borrow_mut().take()) else { return };
    let Some(entry) = entry_by_id(landing.nav) else { return };
    let full = browser_address();
    let (now, want) = (split(&full), split(&landing.url));
    let page_differs = if landing.in_fragment {
        now.page != want.page
    } else {
        let (path, query) = split_query(now.page);
        entry.owned_of(path) != landing.owned || query != landing.query
    };
    if page_differs || ((landing.in_fragment || want.fragment.is_some()) && now.fragment != want.fragment) {
        replace_state(&landing.url);
    }
}

fn history_back() {
    if HISTORY_PORT.with(|p| p.borrow().as_ref().map(|p| (p.history_back)())).is_some() {
        return;
    }
    if let Some(w) = web_glue::dom::window() {
        if let Ok(h) = w.history() {
            let _ = h.back();
        }
    }
}

// ---------------------------------------------------------------------------
// Per-navigator entry
// ---------------------------------------------------------------------------

/// One recorded back-history step: the owned URL and query of the screen
/// a forward navigation covered.
#[derive(Clone)]
struct HistoryEntry {
    owned_url: String,
    query: QueryParams,
    /// The whole address when the screen was covered.
    address: String,
    front_in_fragment: bool,
    below: Below,
}

/// What the browser holds for a recorded step.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Below {
    /// Its own entry: a pop goes back to it.
    Entry,
    /// A step rebuilt after a reload, where the browser's own entries below
    /// may not be the ones the stack seated: a pop writes the step's address
    /// over whatever it lands on.
    Reloaded,
    /// No entry: a pop rewrites the current one.
    Nothing,
}

struct NavEntry {
    id: u64,
    kind: NavSyncKind,
    base: String,
    resolve_entry: Rc<dyn Fn(&str) -> Option<(&'static str, Box<dyn Any>, String)>>,
    dispatch: Rc<dyn Fn(NavCommand)>,
    /// The slice of the platform URL this navigator currently owns. PATH
    /// only — this is hierarchy math (which navigator owns which segments),
    /// and a query string in it would break the prefix/suffix arithmetic
    /// against the resolver's remainder.
    active_owned: RefCell<String>,
    /// The query currently in the address bar for this navigator's slice,
    /// tracked separately from `active_owned` so a navigation that changes
    /// ONLY the query is still recognized as a real navigation.
    active_query: RefCell<QueryParams>,
    history: RefCell<Vec<HistoryEntry>>,
    /// This navigator's id and the enclosing ones', outermost first.
    tree: Rc<Vec<u64>>,
    /// Inside an adaptive screen: every path here is in the fragment.
    inside: bool,
    in_fragment: Rc<dyn Fn(&str) -> bool>,
    default_detail: Option<Rc<dyn Fn() -> Option<DefaultAddress>>>,
    /// The screen on show is in the fragment.
    front_in_fragment: Cell<bool>,
}

impl NavEntry {
    /// The owned path of the screen under the ones in the fragment.
    fn page_beneath(&self) -> Option<String> {
        if !self.front_in_fragment.get() {
            return Some(self.active_owned.borrow().clone());
        }
        self.history.borrow().iter().rev().find(|h| !h.front_in_fragment).map(|h| h.owned_url.clone())
    }

    /// The step back to the screen showing now.
    fn covered(&self) -> HistoryEntry {
        HistoryEntry {
            owned_url: self.active_owned.borrow().clone(),
            query: self.active_query.borrow().clone(),
            address: current_address(),
            front_in_fragment: self.front_in_fragment.get(),
            below: Below::Entry,
        }
    }

    /// The address that shows this navigator's screen at full path `url`,
    /// and whether the screen is in the fragment. `above_root`: it covers,
    /// or takes the place of, a screen over the first.
    fn address_of(&self, url: &str, query: &QueryParams, above_root: bool) -> (String, bool) {
        let screen = with_query(url, query);
        let anchor = staging_anchor();
        let current = current_address();
        if self.inside || (above_root && (self.in_fragment)(url)) {
            // Where a page gives way to an adaptive screen, the page is the
            // one beneath: the covered entry's.
            let replaced = !runtime_vocabulary::handlers::nav_url_sync::covered_screen_stays();
            let below = (replaced && !self.inside && !self.front_in_fragment.get())
                .then(|| self.history.borrow().last().map(|h| split(&h.address).page.to_string()))
                .flatten();
            let page = below.unwrap_or_else(|| split(&current).page.to_string());
            return (nav_address::join(&page, Some(&screen), anchor.as_deref()), true);
        }
        // A page moving under an adaptive screen that stays on show keeps
        // the fragment: its opener encloses this navigator.
        let kept = REGISTRY
            .with(|r| {
                r.borrow().iter().any(|o| {
                    o.id != self.id
                        && !o.inside
                        && o.front_in_fragment.get()
                        && o.tree.len() < self.tree.len()
                        && self.tree.starts_with(&o.tree)
                })
            })
            .then(|| screen_in(&current).map(|(screen, _)| screen))
            .flatten();
        (nav_address::join(&screen, kept.as_deref(), anchor.as_deref()), false)
    }

    /// The portion of `url` THIS navigator owns: the full URL minus the
    /// unconsumed remainder a nested navigator resolves.
    fn owned_of(&self, url: &str) -> String {
        match (self.resolve_entry)(url) {
            Some((_, _, remainder)) if !remainder.is_empty() => url
                .strip_suffix(&remainder)
                .unwrap_or(url)
                .trim_end_matches('/')
                .to_string(),
            _ => url.trim_end_matches('/').to_string(),
        }
    }
}

thread_local! {
    static REGISTRY: RefCell<Vec<Rc<NavEntry>>> = const { RefCell::new(Vec::new()) };
    /// The `history.back()` we initiated whose `popstate` hasn't arrived
    /// yet. At most one: a second back queues behind it (see
    /// [`HistoryOp`]). Its echo is bookkeeping-only, never dispatch.
    static PENDING_BACK: Cell<Option<PendingBack>> = const { Cell::new(None) };
    /// The [`Landing`] of the pending back, if it has one.
    static PENDING_LANDING: RefCell<Option<Landing>> = const { RefCell::new(None) };
    /// The address as of the last write issued or landing seen
    /// ([`current_address`]).
    static LOGICAL: RefCell<Option<String>> = const { RefCell::new(None) };
    /// The writes of an adaptive screen opened by a nested navigator before
    /// the root claimed the boot entry: the page, then each entry to push.
    static BOOT_OPENS: RefCell<Vec<(String, Vec<String>)>> = const { RefCell::new(Vec::new()) };
    /// The entry this document loaded on already carried our tag, so the
    /// load is a reload of an entry this app wrote. Read before any
    /// navigator mounts, since mounting writes history.
    static LOADED_TAGGED: Cell<bool> = const { Cell::new(false) };
    /// History ops issued while a self-initiated back was in flight, in
    /// issue order (see [`HistoryOp`]).
    static QUEUED_HISTORY_OPS: RefCell<Vec<HistoryOp>> = const { RefCell::new(Vec::new()) };
    /// True while the popstate reconciler dispatches commands — those
    /// dispatches must not write history for their own echoes
    /// (`before_command` returns the suppress bit instead).
    static RECONCILING: Cell<bool> = const { Cell::new(false) };
    static NEXT_ENTRY_ID: Cell<u64> = const { Cell::new(1) };
    static INSTALLED: Cell<bool> = const { Cell::new(false) };
    /// Keeps the popstate + pageshow listeners alive for the page's
    /// lifetime.
    static POPSTATE_LISTENER: RefCell<Option<[web_glue::dom::Listener; 2]>> =
        const { RefCell::new(None) };
}

fn entry_by_id(id: u64) -> Option<Rc<NavEntry>> {
    REGISTRY.with(|r| r.borrow().iter().find(|e| e.id == id).cloned())
}

// ---------------------------------------------------------------------------
// Install
// ---------------------------------------------------------------------------

/// Install the URL-sync service + popstate wiring. Idempotent; called
/// from `newcore::start_in_with` / `hydrate_in_with` (before the app
/// mounts, so every navigator registers). Safe headless (no `window` ⇒ listener no-op;
/// history calls no-op).
pub(crate) fn install() {
    LOADED_TAGGED.with(|c| c.set(current_tag().is_some()));
    runtime_vocabulary::handlers::nav_url_sync::install_url_sync_service(Rc::new(WebUrlSync));
    if INSTALLED.with(|c| c.get()) {
        return;
    }
    let Some(window) = web_glue::dom::window() else { return };
    INSTALLED.with(|c| c.set(true));
    // The navigators restore scroll themselves (`nav_scroll` in the
    // vocabulary); the browser restoring the document's own offset on the
    // same popstate would fight them.
    if let Ok(history) = window.history() {
        let _ = history.set_scroll_restoration("manual");
    }
    let popstate = crate::glue_dom::listen(&window, "popstate", web_glue::dom::ListenerOptions::default(), move |_| {
        handle_popstate(&browser_address());
    });
    let pageshow = crate::glue_dom::listen(&window, "pageshow", web_glue::dom::ListenerOptions::default(), move |ev| {
        let restored = ev
            .as_ref()
            .get("persisted")
            .ok()
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        if restored {
            handle_page_restored();
        }
    });
    POPSTATE_LISTENER.with(|slot| *slot.borrow_mut() = Some([popstate, pageshow]));
}

/// Uninstall the service + drop all sync entries (host `stop()` /
/// tests). The page-lifetime popstate listener stays; with no service
/// and an empty registry it is inert.
pub(crate) fn reset() {
    runtime_vocabulary::handlers::nav_url_sync::clear_url_sync_service();
    REGISTRY.with(|r| r.borrow_mut().clear());
    PENDING_BACK.with(|c| c.set(None));
    PENDING_LANDING.with(|c| *c.borrow_mut() = None);
    QUEUED_HISTORY_OPS.with(|q| q.borrow_mut().clear());
    RECONCILING.with(|c| c.set(false));
    SHOWN_TAG.with(|c| c.set(None));
    WALK.with(|c| c.set(HistoryWalk::Unknown));
    LOGICAL.with(|a| *a.borrow_mut() = None);
    BOOT_OPENS.with(|o| o.borrow_mut().clear());
    HISTORY_PORT.with(|p| *p.borrow_mut() = None);
}

// ---------------------------------------------------------------------------
// The service (register / before_command / after_command)
// ---------------------------------------------------------------------------

struct WebUrlSync;

impl UrlSyncService for WebUrlSync {
    fn register(&self, reg: NavSyncRegistration) -> Option<u64> {
        let id = NEXT_ENTRY_ID.with(|c| {
            let v = c.get();
            c.set(v + 1);
            v
        });
        let entry = Rc::new(NavEntry {
            id,
            kind: reg.kind,
            base: reg.base.clone(),
            resolve_entry: reg.resolve_entry,
            dispatch: reg.dispatch,
            active_owned: RefCell::new(String::new()),
            active_query: RefCell::new(split_query(&reg.active_path).1),
            history: RefCell::new(Vec::new()),
            tree: reg.tree,
            inside: reg.inside,
            in_fragment: reg.in_fragment,
            default_detail: reg.default_detail,
            front_in_fragment: Cell::new(reg.inside),
        });
        *entry.active_owned.borrow_mut() = entry.owned_of(&reg.active_path);
        REGISTRY.with(|r| r.borrow_mut().push(entry.clone()));
        if reg.from_link {
            extend_link_address(&entry, &reg.active_path);
        }
        if reg.inside {
            record_inside(&entry, &reg.seeded_paths);
        } else {
            seed_history(&entry, &reg.seeded_paths, reg.from_launch_url, reg.from_link);
        }
        Some(id)
    }

    /// The live address bar, path AND query — routed through
    /// [`pathname`] so the [`HistoryPort`] fake answers it in tests
    /// exactly as `window.location` does in production.
    ///
    /// This is what lets a navigator REBUILT mid-session (a
    /// `LazyDisposing` section the user pressed Back into) resolve the
    /// URL it is actually under instead of its configured initial. See
    /// `UrlSyncService::current_url`.
    fn current_url(&self) -> Option<String> {
        // A `history.back()` WE initiated has not traversed yet — the
        // browser applies it asynchronously and fires the echoed
        // `popstate` later, so `location` still names the screen being
        // popped AWAY from. Answering with it would hand a navigator
        // mounting inside the revealed screen a path from the future it
        // is leaving. `None` ⇒ `resolve_initial` falls back to the
        // configured initial, which is the right answer for a screen the
        // stack is revealing from its own recorded entry.
        //
        // A RECONCILING dispatch needs no such guard: there the browser
        // moved FIRST and `location` is already authoritative.
        if PENDING_BACK.with(|c| c.get()).is_some() {
            return None;
        }
        Some(pathname())
    }

    fn current_fragment(&self) -> Option<String> {
        // As `current_url`: nothing to read while a back of ours is in
        // flight.
        if PENDING_BACK.with(|c| c.get()).is_some() {
            return None;
        }
        split(&browser_address()).fragment.map(str::to_string)
    }

    fn before_command(&self, id: u64, cmd: &NavCommand) -> bool {
        if RECONCILING.with(|c| c.get()) {
            // Reconciler echo: history is already correct (the browser
            // moved first); suppress the driver's after_commit too.
            return true;
        }
        let Some(entry) = entry_by_id(id) else { return false };
        match cmd {
            NavCommand::Push { url, query, .. } | NavCommand::Select { url, query, .. } => {
                // Re-selecting the already-active URL is a handler no-op
                // (the swap ignores it) — don't push a duplicate history
                // entry. Pushing the same URL onto a STACK is legitimate
                // depth growth, so Push is exempted.
                //
                // The query participates in the comparison: selecting the
                // same route with different state IS a navigation (the
                // screen re-reads its state without remounting), and it
                // deserves its own history entry so Back undoes it.
                let owned = entry.owned_of(url);
                if matches!(cmd, NavCommand::Select { .. })
                    && owned == *entry.active_owned.borrow()
                    && *query == *entry.active_query.borrow()
                {
                    return false;
                }
                let covered = entry.covered();
                entry.history.borrow_mut().push(covered);
                let (address, in_fragment) = entry.address_of(url, query, true);
                *entry.active_owned.borrow_mut() = owned;
                *entry.active_query.borrow_mut() = query.clone();
                entry.front_in_fragment.set(in_fragment);
                history_op(HistoryOp::Push(address));
            }
            NavCommand::Replace { url, query, .. } => {
                let above_root = !entry.history.borrow().is_empty();
                let (address, in_fragment) = entry.address_of(url, query, above_root);
                *entry.active_owned.borrow_mut() = entry.owned_of(url);
                *entry.active_query.borrow_mut() = query.clone();
                entry.front_in_fragment.set(in_fragment);
                history_op(HistoryOp::Replace(address));
            }
            NavCommand::Reset { url, query, .. } => {
                entry.history.borrow_mut().clear();
                let (address, in_fragment) = entry.address_of(url, query, false);
                *entry.active_owned.borrow_mut() = entry.owned_of(url);
                *entry.active_query.borrow_mut() = query.clone();
                entry.front_in_fragment.set(in_fragment);
                history_op(HistoryOp::Replace(address));
            }
            NavCommand::Pop => {
                // The handler commits the pop on the flush; we move the
                // browser back NOW and swallow the echoed popstate.
                // Guarded on our own recorded history so a root pop (a
                // handler no-op) never backs out of the app. Queued like
                // any write when an earlier back is still in flight: an
                // op queued before it (a push) must reach the browser
                // first or this back would undo the wrong entry.
                //
                // The bookkeeping happens here rather than at commit:
                // `show` from two screens deep is a pop and a replace
                // dispatched together, and the replace must write over the
                // revealed screen's slice, not be written over by it.
                let revealed = entry.history.borrow_mut().pop();
                if let Some(h) = revealed {
                    pop_to(&entry, h);
                }
            }
            NavCommand::Custom(_) => {}
        }
        false
    }

    /// Nothing to do: every command's history bookkeeping happens at
    /// dispatch, in [`before_command`](Self::before_command), in the order
    /// the commands were issued.
    fn after_commit(&self, _id: u64, _kind: CommittedKind) {}

    /// An anchor on the screen already showing: the current entry gains
    /// the fragment in place. A replace, not a push: an entry this module
    /// didn't record would put every later programmatic pop's
    /// `history.back()` one entry short.
    fn show_fragment(&self, fragment: &str) {
        let current = current_address();
        let page = split(&current).page;
        let adaptive = screen_on_show(&current);
        let anchor = fragment.trim_start_matches('#');
        history_op(HistoryOp::Replace(nav_address::join(page, adaptive.as_deref(), Some(anchor))));
    }

    fn default_address(&self, id: u64, path: &str, query: &QueryParams, names_default: bool) {
        let Some(entry) = entry_by_id(id) else { return };
        let current = current_address();
        let screen = with_query(path, query);
        let shown = screen_in(&current);
        // A navigator inside the screen has already extended its path.
        if names_default && shown.as_ref().is_some_and(|(s, _)| s.starts_with(&format!("{path}/"))) {
            return;
        }
        let anchor = shown.filter(|(s, _)| *s == screen).and_then(|(_, a)| a);
        let (address, in_fragment) = if names_default {
            (nav_address::join(split(&current).page, Some(&screen), anchor.as_deref()), true)
        } else {
            let above_root = !entry.history.borrow().is_empty();
            entry.address_of(path, query, above_root)
        };
        *entry.active_owned.borrow_mut() = entry.owned_of(path);
        *entry.active_query.borrow_mut() = query.clone();
        entry.front_in_fragment.set(in_fragment);
        if address != current {
            history_op(HistoryOp::Replace(address));
        }
    }

    fn opened(&self, id: u64, screens: &[String], fragment: &str, source: FragmentSource) {
        let Some(entry) = entry_by_id(id) else { return };
        let current = current_address();
        let page = split(&current).page.to_string();
        let anchor = screen_of(fragment).and_then(|s| s.anchor);
        let recorded = match source {
            FragmentSource::History => true,
            // A reload's entries are already in the browser.
            FragmentSource::Launch => LOADED_TAGGED.with(|c| c.get()),
            FragmentSource::Link => false,
        };
        // A navigator inside the top screen mounted first: the address names
        // what it shows.
        let deepest = screens.last().and_then(|top| screen_in(&current).filter(|(s, _)| extends(s, top)));
        let mut under = page.clone();
        let mut pushes = Vec::new();
        for (i, screen) in screens.iter().enumerate() {
            let (path, query) = split_query(screen);
            let in_fragment = entry.inside || (entry.in_fragment)(path);
            let top = i + 1 == screens.len();
            let address = if in_fragment {
                let shown = deepest.as_ref().filter(|_| top).map_or(screen, |(deep, _)| deep);
                nav_address::join(&page, Some(shown), anchor.filter(|_| top))
            } else {
                screen.clone()
            };
            let step = HistoryEntry {
                address: std::mem::replace(&mut under, address.clone()),
                below: if recorded { Below::Reloaded } else { Below::Entry },
                ..entry.covered()
            };
            entry.history.borrow_mut().push(step);
            *entry.active_owned.borrow_mut() = entry.owned_of(path);
            *entry.active_query.borrow_mut() = query;
            entry.front_in_fragment.set(in_fragment);
            pushes.push(address);
        }
        if recorded {
            return;
        }
        set_logical(&under);
        let root_claimed = REGISTRY.with(|r| r.borrow().iter().any(|e| e.tree.len() == 1));
        if root_claimed {
            open_entries(&page, &pushes);
        } else {
            BOOT_OPENS.with(|o| o.borrow_mut().push((page, pushes)));
        }
    }

    /// The direction of the `popstate` being reconciled ([`walk_between`]).
    fn history_walk(&self) -> HistoryWalk {
        WALK.with(|c| c.get())
    }

    fn deregister(&self, id: u64) {
        // `try_with`: teardown can run during thread death, when the
        // TLS is already destroyed and `with` would abort.
        let _ = REGISTRY.try_with(|r| {
            r.borrow_mut().retain(|e| e.id != id);
        });
    }
}

/// The screen `address` names in its fragment, when a navigator that can
/// show it there has one on show. Otherwise the fragment is an anchor.
fn screen_on_show(address: &str) -> Option<String> {
    let (screen, _) = screen_in(address)?;
    let path = split_query(&screen).0;
    REGISTRY
        .with(|r| r.borrow().iter().any(|e| !e.inside && e.front_in_fragment.get() && (e.in_fragment)(path)))
        .then_some(screen)
}

/// Whether the path of `deep` goes on past the path of `path`.
fn extends(deep: &str, path: &str) -> bool {
    let (deep, path) = (split_query(deep).0, split_query(path).0.trim_end_matches('/'));
    deep.strip_prefix(path).is_some_and(|rest| rest.len() > 1 && rest.starts_with('/'))
}

/// A navigator mounted by an inbound link shows `active`, which the parent's
/// command couldn't name: the address goes on to it, in the same entry. The
/// innermost navigator registers first, so an address that already goes
/// further stays.
fn extend_link_address(entry: &NavEntry, active: &str) {
    if entry.tree.len() == 1 {
        return;
    }
    let current = current_address();
    let now = split(&current);
    let address = if entry.inside {
        let shown = screen_in(&current);
        // With no screen in the address yet, `opened` writes it, from here.
        if shown.as_ref().is_some_and(|(s, _)| !extends(active, s)) {
            return;
        }
        nav_address::join(now.page, Some(active), shown.and_then(|(_, anchor)| anchor).as_deref())
    } else if extends(active, now.page) && !(entry.in_fragment)(split_query(active).0) {
        now.fragment.map_or_else(|| active.to_string(), |f| format!("{active}#{f}"))
    } else {
        return;
    };
    history_op(HistoryOp::Replace(address));
}

/// The boot entry keeps the page's address, and each screen opened over it
/// gets an entry of its own.
fn open_entries(page: &str, screens: &[String]) {
    history_op(HistoryOp::Replace(page.to_string()));
    for address in screens {
        history_op(HistoryOp::Push(address.clone()));
    }
}

/// Take the browser back to the step `h`, which the stack is popping to.
fn pop_to(entry: &NavEntry, h: HistoryEntry) {
    let leaving = entry.front_in_fragment.replace(h.front_in_fragment);
    *entry.active_owned.borrow_mut() = h.owned_url.clone();
    *entry.active_query.borrow_mut() = h.query.clone();
    // Closing a screen in the fragment leaves the page as it is now: a
    // navigator under it may have moved since the step was recorded.
    let address = if leaving && h.below != Below::Reloaded {
        let current = current_address();
        let page = split(&current).page;
        match split(&h.address).fragment {
            Some(fragment) => format!("{page}#{fragment}"),
            None => page.to_string(),
        }
    } else {
        h.address
    };
    if h.below == Below::Nothing {
        history_op(HistoryOp::Replace(address));
        return;
    }
    set_logical(&address);
    let reload = h.below == Below::Reloaded;
    history_op(HistoryOp::Back((reload || leaving).then(|| Landing {
        nav: entry.id,
        owned: h.owned_url,
        query: h.query,
        url: address,
        in_fragment: leaving || h.front_in_fragment,
        reload,
    })));
}

/// The screens a navigator inside an adaptive screen mounted beneath its
/// first one. The browser has no entry for them: a pop rewrites the current
/// one, so the address doesn't go on naming the screen that left.
fn record_inside(entry: &NavEntry, seeded: &[String]) {
    let Some((_, below)) = seeded.split_last() else { return };
    entry.history.borrow_mut().extend(below.iter().map(|screen| {
        let (path, query) = split_query(screen);
        HistoryEntry {
            owned_url: entry.owned_of(path),
            query,
            address: nav_address::join("", Some(screen), None),
            front_in_fragment: true,
            below: Below::Nothing,
        }
    }));
}

/// The browser history a navigator's mount has to make up.
///
/// A COLD START has exactly one history entry, so a back-stack a link
/// synthesized has no browser counterpart. The root claims that entry and
/// pushes one per screen. A root that remounts MID-session (an auth-signal
/// refresh rebuilding the shell over a deep URL) resolves the live address
/// bar and sits under history the browser already holds: `from_launch_url`
/// is off, and replacing and re-pushing there would split the user's current
/// entry in two. A nested navigator adds entries only for the adaptive
/// screens it mounted over its page, at launch or from an inbound link, since
/// the one the parent owns must stay.
fn seed_history(entry: &Rc<NavEntry>, seeded: &[String], from_launch_url: bool, from_link: bool) {
    let root = entry.tree.len() == 1;
    let Some((active, below)) = seeded.split_last().filter(|_| from_launch_url || !root) else {
        if root {
            BOOT_OPENS.with(|o| o.borrow_mut().clear());
        }
        return;
    };
    // Capture the FULL platform address BEFORE any write (so a deeper
    // nested remainder survives). The fragment survives too: on a cold load
    // it names an adaptive screen, or the anchor the page opens at.
    let full = if from_link { current_address() } else { browser_address() };
    // A reload (or a restore of this tab) lands on an entry an earlier
    // document of this app already tagged; the entries below it are still
    // in the browser, so none are added.
    let reload = !from_link && LOADED_TAGGED.with(|c| c.get());
    // The page each step shows, and the step's address.
    let mut page = String::new();
    let mut steps: Vec<(String, bool)> = Vec::new();
    for (i, screen) in below.iter().enumerate() {
        if i > 0 && (entry.in_fragment)(split_query(screen).0) {
            steps.push((nav_address::join(&page, Some(screen), None), true));
        } else {
            page = screen.clone();
            steps.push((screen.clone(), false));
        }
    }
    let now = split(&full);
    let top = split_query(now.page).0;
    // An adaptive screen's own path: it still opens it, and the address
    // moves the screen into the fragment.
    let top_in_fragment = !below.is_empty() && (entry.in_fragment)(&entry.active_owned.borrow());
    let top_address = if top_in_fragment && !top.is_empty() {
        // A link's address stops at the part the parent wrote.
        let screen = if from_link && !extends(now.page, active) { active.as_str() } else { now.page };
        nav_address::join(&page, Some(screen), now.fragment)
    } else {
        full.clone()
    };
    entry.front_in_fragment.set(top_in_fragment);
    // The last page, which the adaptive screens open over.
    let page_at = steps.iter().rposition(|(_, in_fragment)| !in_fragment).unwrap_or(0);
    let pushed = if root {
        match steps.first() {
            Some((bottom, _)) if !reload => {
                // Tags: the replace keeps the boot entry's key (or adopts
                // it), and each push links to the entry below, so a
                // programmatic pop knows its exact landing.
                replace_state(bottom);
                for (address, _) in &steps[1..] {
                    push_state(address);
                }
                push_state(&top_address);
            }
            // Plain mount or reload: claim the current history entry
            // (clears a stray hash and tags the entry; any other state on
            // it is kept — see `js_write_entry`) WITHOUT rewriting the path
            // — replacing with our own slice would clobber a nested
            // navigator's remainder on a cold deep link.
            _ => replace_state(&top_address),
        }
        set_logical(&top_address);
        !reload
    } else if top_in_fragment && (from_launch_url || from_link) && !reload {
        let mut entries: Vec<String> = steps[page_at + 1..].iter().map(|(address, _)| address.clone()).collect();
        entries.push(top_address.clone());
        set_logical(&top_address);
        if REGISTRY.with(|r| r.borrow().iter().any(|e| e.tree.len() == 1)) {
            open_entries(&page, &entries);
        } else {
            BOOT_OPENS.with(|o| o.borrow_mut().push((page.clone(), entries)));
        }
        true
    } else {
        false
    };
    let recorded = match (reload, pushed) {
        (_, true) => Below::Entry,
        (true, false) if root => Below::Reloaded,
        _ => Below::Nothing,
    };
    entry.history.borrow_mut().extend(steps.into_iter().zip(below).enumerate().map(|(i, ((address, in_fragment), screen))| {
        let (path, query) = split_query(screen);
        // The parent's one entry is for the last page.
        let below = if root || i >= page_at { recorded } else { Below::Nothing };
        HistoryEntry { owned_url: entry.owned_of(path), query, address, front_in_fragment: in_fragment, below }
    }));
    if root {
        for (page, screens) in BOOT_OPENS.with(|o| std::mem::take(&mut *o.borrow_mut())) {
            open_entries(&page, &screens);
        }
    }
}

// ---------------------------------------------------------------------------
// Popstate reconciliation
// ---------------------------------------------------------------------------

/// Translate a browser-initiated URL change into staged `NavCommand`s on
/// the navigator(s) whose owned slice changed. Public within the crate
/// for the browser tests, which drive it directly as well
/// as through real `history.back()` events.
pub(crate) fn handle_popstate(new_address: &str) {
    // Which way the browser went, from the entry it was on to the one it
    // landed on; read before anything below writes history.
    let landed = current_tag();
    let left = SHOWN_TAG.with(|c| c.replace(landed));
    let walk = walk_between(left, landed);
    WALK.with(|c| c.set(walk));
    let _walk_reset = WalkReset;
    if let Some(pending) = PENDING_BACK.with(|c| c.take()) {
        let echo = match pending.target {
            Some(target) => current_tag().map(|t| t.key) == Some(target),
            None => true,
        };
        if echo {
            settle_landing();
            // Our own `history.back()` landed — before_command already
            // did the bookkeeping (and after_commit restores scroll on
            // the flush). Writes issued meanwhile can apply now.
            //
            // The one landing a tag cannot attribute: a user Back that
            // reaches the browser first lands on this same entry. It is
            // indistinguishable from our echo and is swallowed, which is
            // right at that moment (the pop already shows this entry);
            // our own back then arrives with nothing pending and is
            // reconciled as a further Back. Both moves happened, and the
            // screens agree with the address bar after each.
            drain_queued_history_ops();
            return;
        }
        // The user's traversal reached the browser ahead of ours (see
        // "Entry tags"): it is a real navigation, reconciled below. Our
        // back's bookkeeping is cancelled, not carried: Chrome resolves
        // our back against the user's landing and may drop it outright
        // (`forward(); back()` gives ONE popstate), so an armed wait
        // could hang forever — stalling the queue and blinding
        // `current_url`. If it does still traverse, its popstate arrives
        // with nothing pending and is reconciled like any other, so the
        // screen follows the address bar either way. The queued writes
        // are dropped: they encode navigations the app made on top of
        // the pop, relative to an entry the user has just left; replayed
        // now they would stack on the user's landing and undo it.
        QUEUED_HISTORY_OPS.with(|q| q.borrow_mut().clear());
        PENDING_LANDING.with(|c| *c.borrow_mut() = None);
    }

    // Routing runs on the path half of the page and of the fragment's
    // screen; each query half is that screen's restored state.
    let previous = LOGICAL.with(|a| a.borrow().clone()).unwrap_or_else(|| new_address.to_string());
    set_logical(new_address);
    let address = split(new_address);
    let (page_path, page_query) = split_query(address.page);
    let screen = address.fragment.and_then(screen_of).map(|s| split_query(&s.screen).0.to_string());
    let screen_query = address
        .fragment
        .and_then(screen_of)
        .map(|s| split_query(&s.screen).1)
        .unwrap_or_default();

    let mut entries: Vec<Rc<NavEntry>> = REGISTRY.with(|r| r.borrow().iter().cloned().collect());
    entries.sort_by_key(|e| e.tree.len());
    // The navigator the fragment's screen opens in: the outermost whose
    // route for it is written there.
    let opener = screen
        .as_deref()
        .and_then(|screen| entries.iter().find(|e| !e.inside && (e.in_fragment)(screen)).cloned());

    // An untagged entry is a new link (an edited address, a plain `#x`
    // one). On the same page, a fragment no route claims is an anchor: it
    // moves nothing, and leaves an adaptive screen's address in place.
    let untagged = landed.is_none();
    if untagged && opener.is_none() && split(&previous).page == address.page {
        if let Some(anchor) = address.fragment {
            if let Some(screen) = screen_on_show(&previous) {
                let joined = nav_address::join(address.page, Some(&screen), Some(anchor));
                replace_state(&joined);
                set_logical(&joined);
            }
            return;
        }
    }
    if untagged && opener.is_some() {
        // Linked to the entry it covers, so a programmatic pop knows where
        // it lands.
        let tag = EntryTag { key: mint_key(), prev: left.map(|t| t.key) };
        write_entry(None, tag, true);
    }

    let mut landing = Reconcile { address: new_address, previous: &previous, walk, dispatched: false };
    // The pages move first, so the adaptive screen opens over its own.
    for entry in entries.iter().filter(|e| !e.inside && opener.as_ref().map_or(true, |o| o.id != e.id)) {
        landing.apply(entry, page_path, &page_query, false);
    }
    if let (Some(opener), Some(screen)) = (&opener, &screen) {
        if let Some(page) = opener.page_beneath() {
            if (opener.resolve_entry)(page_path).is_some() && opener.owned_of(page_path) != page {
                landing.apply(opener, page_path, &page_query, false);
            }
        }
        landing.apply(opener, screen, &screen_query, true);
    }
    for entry in entries.iter().filter(|e| e.inside) {
        match &screen {
            Some(screen) if (entry.resolve_entry)(screen).is_some() => {
                landing.apply(entry, screen, &screen_query, true)
            }
            _ => landing.apply(entry, page_path, &page_query, true),
        }
    }

    // The staged commands commit on a flush; popstate fires outside
    // every wrapped author callback, so queue one explicitly.
    if landing.dispatched {
        crate::newcore::schedule_flush();
    }
}

/// One landing being applied to the navigators.
struct Reconcile<'a> {
    /// The address landed on, and the one left.
    address: &'a str,
    previous: &'a str,
    walk: HistoryWalk,
    dispatched: bool,
}

impl Reconcile<'_> {
    /// Bring `entry` to the screen at full path `path`.
    fn apply(&mut self, entry: &NavEntry, path: &str, query: &QueryParams, in_fragment: bool) {
        // The default detail is the list's screen as far as history goes:
        // the stack decides whether it shows, and then says so.
        let default = entry.default_detail.as_ref().and_then(|d| d());
        let as_list = default.filter(|d| {
            if !in_fragment || d.path != path {
                return false;
            }
            let list = entry.owned_of(&d.list);
            let history = entry.history.borrow();
            let has_list = *entry.active_owned.borrow() == list || history.iter().any(|h| h.owned_url == list);
            let has_entry = history.iter().any(|h| h.owned_url == entry.owned_of(path));
            has_list && !has_entry && (self.walk != HistoryWalk::Forward || d.wide)
        });
        let (path, query, in_fragment) = match &as_list {
            Some(d) => (d.list.as_str(), QueryParams::default(), entry.inside || (entry.in_fragment)(&d.list)),
            None => (path, query.clone(), in_fragment),
        };
        // Not under this navigator's routes at all → not ours.
        let Some((name, params, _remainder)) = (entry.resolve_entry)(path) else { return };
        let owned = entry.owned_of(path);
        // Our slice is unchanged AND the state is unchanged → the change
        // belongs to a NESTED navigator; touching our screen would tear its
        // subtree down mid-transition. Skip.
        //
        // The query is part of the check: a Back that only alters the query
        // is a real change to THIS navigator's screen state, and skipping it
        // would leave the screen showing state the address bar disagrees
        // with.
        if owned == *entry.active_owned.borrow() && query == *entry.active_query.borrow() {
            entry.front_in_fragment.set(in_fragment);
        } else {
            let relative = owned.strip_prefix(entry.base.as_str()).unwrap_or(&owned).to_string();
            // Backward: the screen matches a step in our recorded history,
            // by the whole address if one has it. A stack goes back by
            // POPPING that many entries (the browser collapses a multi-entry
            // jump into one popstate); a depth-less swap re-SELECTs the
            // previous route.
            let match_idx = {
                let history = entry.history.borrow();
                history
                    .iter()
                    .rposition(|h| h.owned_url == owned && h.address == self.address)
                    .or_else(|| history.iter().rposition(|h| h.owned_url == owned))
            };
            if let Some(idx) = match_idx {
                RECONCILING.with(|c| c.set(true));
                match entry.kind {
                    NavSyncKind::Swap => (entry.dispatch)(NavCommand::Select {
                        name,
                        url: relative,
                        params,
                        query: query.clone(),
                    }),
                    NavSyncKind::Stack => {
                        let pops = entry.history.borrow().len() - idx;
                        for _ in 0..pops {
                            (entry.dispatch)(NavCommand::Pop);
                        }
                    }
                }
                RECONCILING.with(|c| c.set(false));
                // Bookkeeping: drop the popped-over entries.
                entry.history.borrow_mut().truncate(idx);
            } else {
                // Forward (or unknown) navigation: the verb matches the
                // navigator kind (`Select` for swap, `Push` for stacks).
                let covered = HistoryEntry { address: self.previous.to_string(), ..entry.covered() };
                let cmd = match entry.kind {
                    NavSyncKind::Swap => NavCommand::Select { name, url: relative, params, query: query.clone() },
                    NavSyncKind::Stack => NavCommand::Push { name, url: relative, params, query: query.clone() },
                };
                RECONCILING.with(|c| c.set(true));
                (entry.dispatch)(cmd);
                RECONCILING.with(|c| c.set(false));
                entry.history.borrow_mut().push(covered);
            }
            self.dispatched = true;
            *entry.active_owned.borrow_mut() = owned;
            *entry.active_query.borrow_mut() = query;
            entry.front_in_fragment.set(in_fragment);
        }
        // A window too narrow for the default shows the list: say so.
        if let Some(d) = as_list.filter(|d| !d.wide) {
            let page = split(self.address).page;
            let list = in_fragment.then_some(d.list.as_str());
            history_op(HistoryOp::Replace(nav_address::join(page, list, None)));
        }
    }
}

/// Clears [`WALK`] when a reconciliation ends, however it returns.
struct WalkReset;

impl Drop for WalkReset {
    fn drop(&mut self) {
        let _ = WALK.try_with(|c| c.set(HistoryWalk::Unknown));
    }
}

/// A document restored from the back/forward cache resumes with this
/// module's state as it was frozen. A self back in flight when the page
/// was left never delivers its popstate here (the browser went
/// cross-document instead), so it is cancelled with its queued writes;
/// then the restored entry is reconciled against the screens on show, a
/// no-op when they already agree.
pub(crate) fn handle_page_restored() {
    if PENDING_BACK.with(|c| c.take()).is_some() {
        QUEUED_HISTORY_OPS.with(|q| q.borrow_mut().clear());
        PENDING_LANDING.with(|c| *c.borrow_mut() = None);
    }
    handle_popstate(&browser_address());
}

// ===========================================================================
// Browser-side regression tests. Run as tests.rs's module docs describe
// (`cargo test --target wasm32-unknown-unknown`, not `wasm-pack test`).
// ===========================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::newcore::{start, stop};
    use runtime_shared::Route;
    use runtime_vocabulary::builders::{navigator_outlet, stack_navigator};
    use runtime_vocabulary::prims::NavHandle;
    use wasm_bindgen_test::*;
    use web_glue::JsCast;

    wasm_bindgen_test_configure!(run_in_browser);

    const ROOT: Route<()> = Route::<()>::new("root", "/");
    const DETAIL: Route<()> = Route::<()>::new("detail", "/detail");

    fn setup_mount() -> web_glue::dom::Element {
        let document = web_glue::dom::window().unwrap().document().unwrap();
        if let Some(prior) = document.get_element_by_id("app") {
            prior.remove();
        }
        let el = document.create_element("div").unwrap();
        el.set_id("app");
        document.body().unwrap().append_child(&el).unwrap();
        // History isolation: tests share the page; pin the path so a
        // prior test's pushState never leaks into this one's asserts.
        replace_state("/");
        el
    }

    async fn sleep_ms(ms: i32) {
        let promise = web_glue::js::Promise::new(&mut |resolve, _reject| {
            web_glue::dom::window()
                .unwrap()
                .set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, ms)
                .unwrap();
        });
        let _ = web_glue::JsFuture::new(&promise).await;
    }

    /// Run `trigger` and await the `popstate` it causes.
    ///
    /// WHY (bug: these real-history tests flaked under CPU load with
    /// `left: "/detail", right: "/"`): `history.back()` only queues a
    /// traversal; Chrome moves `location` and fires `popstate` after a
    /// browser-process round trip. The tests used to sleep a fixed 60–80
    /// ms and assert; instrumented runs under load (six concurrent
    /// suites + CPU burners) measured back→`location` change at 83, 125,
    /// 142 and 202 ms, always arriving eventually. Awaiting the event
    /// itself removes the race, and also guarantees no test ends — and
    /// hands the page to the next test — with its traversal still in
    /// flight.
    ///
    /// Registered after the module's page-lifetime listener (installed
    /// by the first `start`), so `handle_popstate` and the flush it
    /// queues as a microtask have both run by the time this resolves.
    /// The deadline is a hang guard, not a timing assumption: missing it
    /// is a failure.
    async fn await_popstate(trigger: impl FnOnce()) {
        const DEADLINE_MS: i32 = 5_000;
        let window = web_glue::dom::window().unwrap();
        let resolve: Rc<RefCell<Option<web_glue::js::Function>>> = Rc::new(RefCell::new(None));
        let promise = web_glue::js::Promise::new(&mut |res, _rej| {
            *resolve.borrow_mut() = Some(res);
        });
        let fired = Rc::new(Cell::new(false));
        let settle = {
            let resolve = resolve.clone();
            move || {
                if let Some(r) = resolve.borrow_mut().take() {
                    let _ = r.call0(&web_glue::JsValue::UNDEFINED);
                }
            }
        };
        let _listener = {
            let (fired, settle) = (fired.clone(), settle.clone());
            crate::glue_dom::listen(&window, "popstate", web_glue::dom::ListenerOptions::default(), move |_| {
                fired.set(true);
                settle();
            })
        };
        let deadline = web_glue::Closure::once(move |_| settle());
        let timer = window.set_timeout(&deadline, DEADLINE_MS);
        trigger();
        let _ = web_glue::JsFuture::new(&promise).await;
        window.clear_timeout(timer);
        assert!(fired.get(), "no popstate within {DEADLINE_MS} ms of the history move");
    }

    // -----------------------------------------------------------------
    // Simulated browser history. Drives this module through
    // [`HistoryPort`], so the op LOG is observable and a root pop can't
    // navigate the test page away.
    // -----------------------------------------------------------------

    /// A fake History API: entries (URL + `history.state` tag) + index +
    /// an op log.
    ///
    /// Traversals behave as Chrome's do (probed in headless Chrome, see
    /// the module's "Entry tags" note): `back()` and a user's Back/Forward
    /// only QUEUE a traversal — `location` (the index) stays put until the
    /// TEST delivers it ([`deliver_next`] / [`deliver_self_back`]), which
    /// moves the index and fires the popstate. Each traversal's target is
    /// fixed when it is issued, relative to the target of the one queued
    /// before it (or the committed entry when none is), so a write slipped
    /// in before delivery is exposed exactly as the real browser exposes
    /// it (`back(); pushState(x)` from `/p1` over `/p0` lands on `/p0`).
    /// A traversal that resolves to the committed entry is dropped
    /// (`forward(); back()` gives one popstate); one that resolves outside
    /// the list would leave the document, which this fake models as a
    /// dropped traversal.
    #[derive(Default)]
    struct SimHistory {
        entries: Vec<String>,
        /// Each entry's tag, parallel to `entries` (`None` = untagged:
        /// written before the app loaded, or by code that is not ours).
        tags: Vec<Option<EntryTag>>,
        index: usize,
        log: Vec<String>,
        /// Queued traversals, oldest first.
        pending: Vec<SimTraversal>,
    }

    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    enum Mover {
        /// Our module's `history.back()`.
        App,
        /// The browser's Back/Forward buttons (or a long-press jump).
        User,
    }

    #[derive(Clone, Copy, Debug)]
    struct SimTraversal {
        target: usize,
        by: Mover,
    }

    impl SimHistory {
        fn current(&self) -> String {
            self.entries
                .get(self.index)
                .cloned()
                .unwrap_or_else(|| "/".to_string())
        }
        fn current_tag(&self) -> Option<EntryTag> {
            self.tags.get(self.index).copied().flatten()
        }
        fn pushes(&self) -> usize {
            self.log.iter().filter(|l| l.starts_with("push:")).count()
        }
        fn backs(&self) -> usize {
            self.log.iter().filter(|l| *l == "back").count()
        }
        /// Queue a traversal by `delta`, Chrome-style (see the type docs).
        fn traverse(&mut self, delta: isize, by: Mover) {
            let base = self.pending.last().map(|t| t.target).unwrap_or(self.index);
            let target = base as isize + delta;
            if target < 0 || target as usize >= self.entries.len() {
                return;
            }
            let target = target as usize;
            if !self.pending.is_empty() && target == self.index {
                return;
            }
            self.pending.push(SimTraversal { target, by });
        }
    }

    /// Install the fake seeded at `initial`; returns the shared history
    /// for assertions. Call BEFORE `start` so the registration's
    /// cold-start history claim lands in the fake.
    fn install_sim_history(initial: &str) -> Rc<RefCell<SimHistory>> {
        install_sim_history_over(&[], initial)
    }

    /// The fake seeded with UNTAGGED entries `below` the app's first
    /// entry `initial` — what a page loaded over earlier same-document
    /// history (a pre-boot `pushState`, a fragment link) looks like.
    fn install_sim_history_over(below: &[&str], initial: &str) -> Rc<RefCell<SimHistory>> {
        let mut entries: Vec<String> = below.iter().map(|s| s.to_string()).collect();
        entries.push(initial.to_string());
        let sim = Rc::new(RefCell::new(SimHistory {
            tags: vec![None; entries.len()],
            index: entries.len() - 1,
            entries,
            log: Vec::new(),
            pending: Vec::new(),
        }));
        arm_sim_history(&sim);
        sim
    }

    /// Point [`HistoryPort`] at an EXISTING fake. `stop()` clears the
    /// port (it is host state), so a test that reboots the app over the
    /// same simulated browser history must re-arm it — otherwise the
    /// module falls back to the real `window.location`, which the test
    /// page pins at `/`.
    fn arm_sim_history(sim: &Rc<RefCell<SimHistory>>) {
        let (s1, s2, s3, s4, s5) = (sim.clone(), sim.clone(), sim.clone(), sim.clone(), sim.clone());
        install_history_port(HistoryPort {
            current_path: Box::new(move || s1.borrow().current()),
            current_tag: Box::new(move || s5.borrow().current_tag()),
            push_state: Box::new(move |url, tag| {
                let mut h = s2.borrow_mut();
                let idx = h.index;
                h.entries.truncate(idx + 1);
                h.tags.truncate(idx + 1);
                h.entries.push(url.to_string());
                h.tags.push(Some(tag));
                h.index += 1;
                h.log.push(format!("push:{url}"));
            }),
            replace_state: Box::new(move |url, tag| {
                let mut h = s3.borrow_mut();
                let idx = h.index;
                h.entries[idx] = url.to_string();
                h.tags[idx] = Some(tag);
                h.log.push(format!("replace:{url}"));
            }),
            history_back: Box::new(move || {
                let mut h = s4.borrow_mut();
                h.traverse(-1, Mover::App);
                h.log.push("back".to_string());
            }),
        });
    }

    /// Fresh mount + fake history + cleared initial-path slot. The slot
    /// is per-thread and this binary shares one page, so a deep-link
    /// test would otherwise leak into its neighbours.
    fn setup_sim(initial: &str) -> (web_glue::dom::Element, Rc<RefCell<SimHistory>>) {
        let mount = setup_mount();
        runtime_shared::primitives::navigator::set_initial_path(None);
        let sim = install_sim_history(initial);
        (mount, sim)
    }

    /// Simulate the user pressing browser Back: move the fake's index
    /// and deliver the popstate the browser would. The reconciler stages
    /// commands; `flush_sync` is the driver turn that commits them.
    fn browser_back(sim: &Rc<RefCell<SimHistory>>) {
        {
            let mut h = sim.borrow_mut();
            assert!(h.pending.is_empty(), "immediate Back with traversals queued: {:?}", h.pending);
            assert!(h.index > 0, "browser_back below the first entry");
            h.index -= 1;
        }
        let path = sim.borrow().current();
        handle_popstate(&path);
        crate::newcore::flush_sync();
    }

    /// The user presses Back (`delta < 0`) or Forward (`delta > 0`), or
    /// jumps several entries from the button's long-press menu — QUEUED
    /// like any traversal; [`deliver_next`] lands it.
    fn user_go(sim: &Rc<RefCell<SimHistory>>, delta: isize) {
        sim.borrow_mut().traverse(delta, Mover::User);
    }

    /// Land the oldest queued traversal: the browser moves to its target
    /// and fires the popstate, then the driver turn runs. Returns who
    /// issued it.
    fn deliver_next(sim: &Rc<RefCell<SimHistory>>) -> Mover {
        let by = {
            let mut h = sim.borrow_mut();
            assert!(!h.pending.is_empty(), "no traversal in flight, log: {:?}", h.log);
            let t = h.pending.remove(0);
            h.index = t.target;
            t.by
        };
        let path = sim.borrow().current();
        handle_popstate(&path);
        crate::newcore::flush_sync();
        by
    }

    /// Deliver the oldest queued traversal, which must be a programmatic
    /// `history.back()`: the browser lands on its target and fires the
    /// popstate (the echo the module must swallow).
    fn deliver_self_back(sim: &Rc<RefCell<SimHistory>>) {
        let first = sim.borrow().pending.first().map(|t| t.by);
        assert_eq!(first, Some(Mover::App), "no history.back() in flight, log: {:?}", sim.borrow().log);
        deliver_next(sim);
    }

    /// Simulate browser Forward.
    fn browser_forward(sim: &Rc<RefCell<SimHistory>>) {
        {
            let mut h = sim.borrow_mut();
            assert!(h.pending.is_empty(), "immediate Forward with traversals queued: {:?}", h.pending);
            assert!(
                h.index + 1 < h.entries.len(),
                "browser_forward past the last entry"
            );
            h.index += 1;
        }
        let path = sim.borrow().current();
        handle_popstate(&path);
        crate::newcore::flush_sync();
    }

    /// Whether a self-initiated back is still awaiting its echo.
    fn self_back_pending() -> bool {
        PENDING_BACK.with(|c| c.get()).is_some()
    }

    fn text_of(mount: &web_glue::dom::Element) -> String {
        mount.text_content().unwrap_or_default()
    }

    /// A two-screen stack app; the captured `NavHandle` drives it.
    fn boot_stack_app(mount: &web_glue::dom::Element) -> NavHandle {
        let _ = mount;
        let handle: Rc<RefCell<Option<NavHandle>>> = Rc::new(RefCell::new(None));
        let handle_for_build = handle.clone();
        start(move || {
            stack_navigator(&ROOT)
                .screen(ROOT, |_| {
                    runtime_vocabulary::text().content("root-screen").build()
                })
                .screen(DETAIL, |_| {
                    runtime_vocabulary::text().content("detail-screen").build()
                })
                .layout(|| navigator_outlet().build())
                .on_handle({
                    // The build closure is `Fn` (a hot patch re-runs the
                    // app root), so an inner `move` must take a fresh
                    // clone rather than the captured one.
                    let handle_for_build = handle_for_build.clone();
                    move |h| *handle_for_build.borrow_mut() = Some(h)
                })
                .build()
        });
        let h = handle.borrow_mut().take().expect("NavHandle filled at mount");
        h
    }

    /// Push writes `pushState` at dispatch time and the driver commits
    /// the screen on the flush — `regression`: without the URL service
    /// the path would stay `/`.
    #[wasm_bindgen_test]
    async fn regression_push_writes_pushstate_and_commits() {
        let mount = setup_mount();
        let nav = boot_stack_app(&mount);
        sleep_ms(10).await;
        assert!(
            mount.text_content().unwrap().contains("root-screen"),
            "initial screen seated"
        );

        nav.push(&DETAIL, ());
        // before_command ran synchronously at dispatch: URL already moved.
        assert_eq!(pathname(), "/detail", "pushState at dispatch time");
        // A real event's dispatch-site glue queues the flush; a direct
        // NavHandle call from test code must flush explicitly.
        crate::newcore::flush_sync();
        assert!(
            mount.text_content().unwrap().contains("detail-screen"),
            "detail committed by the driver"
        );

        // Programmatic pop: history.back() + swallowed popstate echo.
        await_popstate(|| {
            nav.pop();
            crate::newcore::flush_sync();
        })
        .await;
        assert_eq!(pathname(), "/", "programmatic pop moved the browser back");
        assert!(
            mount.text_content().unwrap().contains("root-screen"),
            "pop revealed the root"
        );
        stop();
    }

    /// Regression (pop then push in one turn left the address bar on the
    /// popped-to screen): `pop()`'s `history.back()` had not traversed
    /// when `push()` wrote `pushState`, so the push landed on the entry
    /// being left and the traversal then moved the REAL browser to `/`
    /// under the detail screen — its popstate swallowed as the pop's
    /// echo. Drives real Chrome history; fails pre-fix with
    /// `left: "/", right: "/detail"`.
    #[wasm_bindgen_test]
    async fn regression_pop_then_push_in_one_turn_keeps_the_url_on_the_pushed_screen() {
        let mount = setup_mount();
        let nav = boot_stack_app(&mount);
        nav.push(&DETAIL, ());
        crate::newcore::flush_sync();
        assert_eq!(pathname(), "/detail");

        await_popstate(|| {
            nav.pop();
            nav.push(&DETAIL, ());
            crate::newcore::flush_sync();
        })
        .await;
        assert!(text_of(&mount).contains("detail-screen"), "push committed: {}", text_of(&mount));
        assert_eq!(pathname(), "/detail", "the URL names the screen on show");

        // The browser's history agrees with the stack: Back reveals root.
        await_popstate(|| web_glue::dom::window().unwrap().history().unwrap().back().unwrap()).await;
        assert_eq!(pathname(), "/", "back from the re-pushed detail");
        assert!(text_of(&mount).contains("root-screen"), "back popped to root: {}", text_of(&mount));
        stop();
    }

    /// Browser-initiated back (`history.back()` with NO programmatic
    /// pop) reconciles into a staged `Pop` and the flush commits it.
    #[wasm_bindgen_test]
    async fn regression_popstate_navigates_back() {
        let mount = setup_mount();
        let nav = boot_stack_app(&mount);
        sleep_ms(10).await;
        nav.push(&DETAIL, ());
        crate::newcore::flush_sync();
        assert!(mount.text_content().unwrap().contains("detail-screen"));

        // popstate → reconciler → staged Pop → microtask flush
        await_popstate(|| web_glue::dom::window().unwrap().history().unwrap().back().unwrap()).await;
        assert_eq!(pathname(), "/", "browser back landed on the root URL");
        assert!(
            mount.text_content().unwrap().contains("root-screen"),
            "popstate reconciled into a Pop"
        );
        stop();
    }

    /// Regression (real Chrome): the user's Forward is issued, and before
    /// its popstate arrives an app handler pops. Chrome resolves the
    /// pop's `history.back()` against the Forward's landing — the entry
    /// already committed — and drops it, so the one popstate that comes
    /// is the user's. The counting swallow took it for the pop's echo and
    /// left the root on screen under `/deep`, permanently. `forward()`
    /// stands in for the toolbar button: both are resolved against the
    /// pending traversal in the browser process, and calling both in one
    /// task is what makes the ordering deterministic (the renderer cannot
    /// commit the Forward until the task ends). Pre-fix: "S-root".
    ///
    /// Which traversal wins is the browser's call, and WebKit decides the
    /// other way: the pop's later back supersedes the user's Forward, and
    /// its one popstate lands on `/` (Safari 26.3). What must hold in both
    /// is that the screen is the one the URL names, nothing is left
    /// waiting for an echo, and the next traversal moves both together.
    /// In Chrome the landing itself is asserted too, so the test keeps
    /// exercising the swallow it was written for.
    #[wasm_bindgen_test]
    async fn regression_user_forward_racing_a_programmatic_pop_is_applied_not_swallowed() {
        let mount = setup_mount();
        let nav = boot_stack4();
        nav.push(&DETAIL, ());
        crate::newcore::flush_sync();
        nav.push(&DEEP, ());
        crate::newcore::flush_sync();
        let history = web_glue::dom::window().unwrap().history().unwrap();
        await_popstate(|| history.back().unwrap()).await;
        assert_eq!(pathname(), "/detail");
        assert!(text_of(&mount).contains("S-detail"), "{}", text_of(&mount));

        await_popstate(|| {
            history.forward().unwrap();
            nav.pop();
            crate::newcore::flush_sync();
        })
        .await;
        let landed = pathname();
        if !crate::tests::in_webkit() {
            assert_eq!(landed, "/deep", "Chrome drops the pop's back: the user's Forward landed");
        }
        let screen = match landed.as_str() {
            "/deep" => "S-deep",
            "/" => "S-root",
            other => panic!("the race landed on {other}, which neither traversal names"),
        };
        assert!(
            text_of(&mount).contains(screen),
            "the screen follows the URL {landed}: {}",
            text_of(&mount)
        );
        assert!(!self_back_pending(), "no wait left armed for a dropped back");

        // History and screens agree: the next traversal is an ordinary
        // one. From `/deep`, Back pops to `/detail`; from `/`, the
        // superseded Forward is still ahead, and taking it pushes `/detail`.
        if landed == "/deep" {
            await_popstate(|| history.back().unwrap()).await;
        } else {
            await_popstate(|| history.forward().unwrap()).await;
        }
        assert_eq!(pathname(), "/detail");
        assert!(text_of(&mount).contains("S-detail"), "{}", text_of(&mount));
        stop();
    }

    /// The tags on the REAL History API: a replace keeps an app's object
    /// state and adds the tag beside it; a push links its entry to the one
    /// below; a non-object state an app stored is left exactly as it was
    /// (and the entry untagged) rather than overwritten.
    #[wasm_bindgen_test]
    async fn entry_tags_ride_history_state_without_clobbering_app_state() {
        let _mount = setup_mount();
        let eval = |body: &str| {
            web_glue::js::Function::new_no_args(body)
                .call0(&web_glue::JsValue::UNDEFINED)
                .unwrap()
                .as_string()
                .unwrap_or_default()
        };
        eval("history.replaceState({ app: 'kept' }, '', '/'); return '';");
        assert_eq!(current_tag(), None, "an app's state alone carries no tag");

        replace_state("/");
        let below = current_tag().expect("replace adopted the entry");
        assert_eq!(below.prev, None, "nothing known below an adopted entry");
        assert_eq!(
            eval("return String(history.state.app);"),
            "kept",
            "the app's state survives the replace"
        );
        assert_eq!(
            eval(&format!("return typeof history.state['{STATE_KEY}'].i;")),
            "number"
        );

        push_state("/tagged");
        let pushed = current_tag().expect("push tagged");
        assert_eq!(pushed.prev, Some(below.key), "the push links to the entry it covers");
        assert_ne!(pushed.key, below.key);
        assert_eq!(eval("return String(history.state.app);"), "undefined", "a new entry starts clean");

        replace_state("/tagged-again");
        assert_eq!(current_tag(), Some(pushed), "a replace keeps the entry's identity");
        assert_eq!(pathname(), "/tagged-again");

        eval("history.replaceState('app-string', '', location.pathname); return '';");
        replace_state("/tagged-3");
        assert_eq!(eval("return JSON.stringify(history.state);"), "\"app-string\"");
        assert_eq!(current_tag(), None);
        assert_eq!(pathname(), "/tagged-3");

        // Adoption keeps the address — fragment included.
        eval("history.replaceState(null, '', '/adopt#frag'); return '';");
        push_state("/after-adopt");
        let after = current_tag().expect("pushed");
        assert!(after.prev.is_some(), "the untagged entry below was adopted first");
        let history = web_glue::dom::window().unwrap().history().unwrap();
        await_popstate(|| history.back().unwrap()).await;
        assert_eq!(eval("return location.pathname + location.hash;"), "/adopt#frag");
        assert_eq!(current_tag().map(|t| t.key), after.prev, "landed on the adopted entry");
    }

    /// Cold-start deep link: the initial-path slot resolves the URL's
    /// screen at boot, and the registration seeds browser history with
    /// the index entry BELOW it so back works immediately. The slot is
    /// seeded manually here — in a real boot the `nav_services` closure's
    /// `install_url_provider` does it from `location.pathname`, but that
    /// install is page-once and this test binary shares one page.
    #[wasm_bindgen_test]
    async fn regression_deep_link_boot_resolves_and_seeds_history() {
        let mount = setup_mount();
        // An entry no document of this app has tagged: a first visit.
        web_glue::js::Function::new_no_args("history.replaceState(null, '', '/detail');")
            .call0(&web_glue::JsValue::UNDEFINED)
            .unwrap();
        runtime_shared::primitives::navigator::set_initial_path(Some("/detail".to_string()));
        let _nav = boot_stack_app(&mount);
        sleep_ms(10).await;
        assert!(
            mount.text_content().unwrap().contains("detail-screen"),
            "deep link mounted the URL's screen, not the configured initial"
        );
        assert_eq!(pathname(), "/detail", "URL untouched by the seed");

        // The seed placed the index entry under us: browser back reveals it.
        await_popstate(|| web_glue::dom::window().unwrap().history().unwrap().back().unwrap()).await;
        assert_eq!(pathname(), "/", "back landed on the seeded index entry");
        assert!(
            mount.text_content().unwrap().contains("root-screen"),
            "back from a deep link reveals the synthesized index screen"
        );
        stop();
    }

    /// Regression: a reload of a pushed screen pushed the screen onto the
    /// history again, so each reload added one entry and Back needed one
    /// more press per reload (BR-23).
    #[wasm_bindgen_test]
    fn regression_reload_of_a_pushed_screen_adds_no_history_entry() {
        // The page's one-time launch seed happens at the first `start`;
        // run it now so it can't overwrite the link set below.
        crate::url_provider::install_url_provider();
        let (mount, sim) = setup_sim("/detail");
        runtime_shared::primitives::navigator::set_initial_path(Some("/detail".to_string()));
        let _nav = boot_stack_app(&mount);
        runtime_shared::primitives::navigator::set_initial_path(None);
        let (pushes, entries) = (sim.borrow().pushes(), sim.borrow().entries.len());
        assert_eq!((pushes, entries), (1, 2), "a first visit seeds: {:?}", sim.borrow().log);
        for _ in 0..3 {
            stop();
            let mount = setup_mount();
            arm_sim_history(&sim);
            runtime_shared::primitives::navigator::set_initial_path(Some("/detail".to_string()));
            let _nav = boot_stack_app(&mount);
            runtime_shared::primitives::navigator::set_initial_path(None);
            assert!(text_of(&mount).contains("detail-screen"), "{}", text_of(&mount));
        }
        assert_eq!(sim.borrow().entries.len(), entries, "{:?}", sim.borrow().log);
        assert_eq!(sim.borrow().pushes(), pushes, "{:?}", sim.borrow().log);
        browser_back(&sim);
        assert_eq!(sim.borrow().current(), "/");
        stop();
    }

    const PROJECTS: Route<()> = Route::<()>::new("projects", "/projects");
    const PROJECT: Route<()> = Route::<()>::new("project", "/projects/42");
    const NOTE: Route<()> = Route::<()>::new("note", "/note");
    const OTHER: Route<()> = Route::<()>::new("other", "/other");

    /// `/` and `/projects` pages; the project, note and other screens are
    /// presented over them.
    fn boot_presented_app() -> NavHandle {
        use runtime_shared::Breakpoint;
        use runtime_vocabulary::prims::{Presentation, Presenter};
        let handle: Rc<RefCell<Option<NavHandle>>> = Rc::new(RefCell::new(None));
        let fill = handle.clone();
        start(move || {
            let presenter = Presenter::new(|p| runtime_vocabulary::view().child(p.outlet()).build());
            let page = |label: &'static str| move |_: ()| runtime_vocabulary::text().content(label).build();
            // Presented at any width: the headless window is narrow.
            let over = |p: Presenter| Presentation::adaptive(p).wide_from(Breakpoint::Xs);
            stack_navigator(&ROOT)
                .screen(ROOT, page("root-screen"))
                .screen(PROJECTS, page("projects-screen"))
                .screen(PROJECT, page("project-screen"))
                .screen(NOTE, page("note-screen"))
                .screen(OTHER, page("other-screen"))
                .present(PROJECT, over(presenter.clone()))
                .present(NOTE, over(presenter.clone()))
                .present(OTHER, over(presenter))
                .layout(|| navigator_outlet().build())
                .on_handle({
                    let fill = fill.clone();
                    move |h| *fill.borrow_mut() = Some(h)
                })
                .build()
        });
        let h = handle.borrow_mut().take();
        h.expect("NavHandle filled at mount")
    }

    /// T-12 (BR-23): a first visit to a presented route's URL adds its
    /// seeded entries; reloads add none; Back lands on the parent.
    #[wasm_bindgen_test]
    fn a_presented_links_seeded_entries_survive_reloads() {
        crate::url_provider::install_url_provider();
        let (_mount, sim) = setup_sim("/projects/42");
        let boot = || {
            runtime_shared::primitives::navigator::set_initial_path(Some("/projects/42".to_string()));
            let _nav = boot_presented_app();
            runtime_shared::primitives::navigator::set_initial_path(None);
        };
        boot();
        assert_eq!(sim.borrow().entries, ["/", "/projects", "/projects#projects/42"], "{:?}", sim.borrow().log);
        for _ in 0..3 {
            stop();
            let _mount = setup_mount();
            arm_sim_history(&sim);
            boot();
        }
        assert_eq!(sim.borrow().entries.len(), 3, "{:?}", sim.borrow().log);
        browser_back(&sim);
        assert_eq!(sim.borrow().current(), "/projects");
        stop();
    }

    /// T-13 (BR-17): `show` from two presented entries deep pops and
    /// replaces in one step. The address bar, the next Back and the URL a
    /// later pop returns to are all the new detail's.
    #[wasm_bindgen_test]
    async fn show_from_two_deep_leaves_the_new_details_url() {
        let (mount, sim) = setup_sim("/");
        let nav = boot_presented_app();
        // On web a surface opens from the first frame on.
        sleep_ms(50).await;
        for route in [&PROJECTS, &PROJECT, &NOTE] {
            nav.push(route, ());
            crate::newcore::flush_sync();
        }
        nav.show(&OTHER, ());
        crate::newcore::flush_sync();
        deliver_self_back(&sim);
        assert_eq!(sim.borrow().current(), "/projects#other", "{:?}", sim.borrow().log);
        assert!(text_of(&mount).contains("other-screen"), "{}", text_of(&mount));
        // What the stack recorded as covered is what a pop returns to.
        nav.push(&NOTE, ());
        crate::newcore::flush_sync();
        nav.pop();
        crate::newcore::flush_sync();
        deliver_self_back(&sim);
        assert_eq!(sim.borrow().current(), "/projects#other", "{:?}", sim.borrow().log);
        browser_back(&sim);
        assert_eq!(sim.borrow().current(), "/projects", "{:?}", sim.borrow().log);
        assert!(!text_of(&mount).contains("other-screen"), "{}", text_of(&mount));
        stop();
    }

    /// A mounted list-detail app.
    struct ListDetail {
        nav: NavHandle,
        /// The world's own window size, which its layout follows.
        viewport: runtime_world::Signal<runtime_shared::ViewportSize>,
    }

    impl ListDetail {
        /// Lay out for a window this wide. The headless window can't be
        /// resized, so this writes what the resize listener would.
        fn resize(&self, width: f32) {
            self.viewport.set(runtime_shared::ViewportSize::new(width, 800.0));
            crate::newcore::flush_sync();
        }
    }

    /// A list whose row opens a detail through `presenter`, on a wide
    /// window. The detail has a field and a button that opens a menu.
    async fn boot_list_detail(presenter: fn() -> runtime_vocabulary::prims::Presenter) -> ListDetail {
        use runtime_vocabulary::prims::Presentation;
        use runtime_vocabulary::{button, overlay, text, text_input, view};
        let handle: Rc<RefCell<Option<NavHandle>>> = Rc::new(RefCell::new(None));
        let fill = handle.clone();
        let viewport = Rc::new(std::cell::Cell::new(None));
        let sized = viewport.clone();
        start(move || {
            sized.set(Some(runtime_vocabulary::viewport::viewport_ctx().size_signal()));
            let (for_row, fill) = (fill.clone(), fill.clone());
            stack_navigator(&ROOT)
                .screen(ROOT, move |_| {
                    let nav = for_row.clone();
                    let open = move || nav.borrow().clone().expect("mounted").push(&DETAIL, ());
                    view().child(button().label("row").on_press(open)).build()
                })
                .screen(DETAIL, |_| {
                    let menu = runtime_world::signal(false);
                    view()
                        .child(text().content("detail-screen"))
                        .child(text_input().value("half typed"))
                        .child(button().label("open menu").on_press(move || menu.set(true)))
                        .child(runtime_scene::keyed(
                            move || if menu.get() { vec![0u32] } else { Vec::new() },
                            |k| *k,
                            move |_| overlay().on_dismiss(move || menu.set(false)).child(text().content("the menu")).build(),
                        ))
                        .build()
                })
                .present(DETAIL, Presentation::adaptive(presenter()))
                .on_handle(move |h| *fill.borrow_mut() = Some(h))
                .build()
        });
        let nav = handle.borrow().clone().expect("NavHandle filled at mount");
        let app = ListDetail { nav, viewport: viewport.get().expect("built") };
        app.resize(1280.0);
        // On web a surface opens from the first frame on.
        sleep_ms(50).await;
        app
    }

    /// Beside the list, with no portal of its own.
    fn region() -> runtime_vocabulary::prims::Presenter {
        runtime_vocabulary::prims::Presenter::new(|p| runtime_vocabulary::view().child(p.outlet()).build()).modal(false)
    }

    /// In a portal that takes focus while it is open.
    fn dialog() -> runtime_vocabulary::prims::Presenter {
        use runtime_shared::primitives::portal::{PortalTarget, ViewportPlacement};
        runtime_vocabulary::prims::Presenter::new(|p| {
            let dismiss = p.dismiss.clone();
            runtime_vocabulary::builders::portal(PortalTarget::Viewport(ViewportPlacement::Center))
                .trap_focus(true)
                .on_dismiss(move || dismiss())
                .child(p.outlet())
                .build()
        })
    }

    /// Whether an element on the page draws `text` by itself. The runner
    /// writes its log, test names included, into the same page.
    fn shows(text: &str) -> bool {
        let all = body().query_selector_all("span, div, p").unwrap();
        (0..all.length()).filter_map(|i| all.item(i)).any(|e| e.text_content().as_deref() == Some(text))
    }

    fn body() -> web_glue::dom::Element {
        web_glue::dom::window().unwrap().document().unwrap().body().unwrap().unchecked_into()
    }

    /// The open detail's text field, beside its menu button. Tests share the
    /// page, and others leave fields of their own on it.
    fn detail_field() -> web_glue::dom::Element {
        let screen = button_named("open menu").parent_element().expect("the detail screen");
        screen.query_selector("input").unwrap().expect("the detail's field")
    }

    /// The button named `label`, anywhere on the page (a portal is outside
    /// the mount).
    fn button_named(label: &str) -> web_glue::dom::HtmlElement {
        let all = body().query_selector_all("button").unwrap();
        (0..all.length())
            .filter_map(|i| all.item(i))
            .find(|b| b.text_content().as_deref() == Some(label))
            .unwrap_or_else(|| panic!("no button {label:?} in {}", text_of(&body())))
            .unchecked_into()
    }

    fn has_focus(element: &web_glue::dom::Node) -> bool {
        let active = web_glue::dom::window().unwrap().document().unwrap().active_element();
        active.is_some_and(|a| element.is_same_node(Some(a.as_ref())))
    }

    /// Press and release Escape on what has focus, as the browser would.
    async fn press_escape() {
        let document = web_glue::dom::window().unwrap().document().unwrap();
        let target = document.active_element().unwrap_or_else(body);
        for phase in ["keydown", "keyup"] {
            let init = web_glue::dom::KeyboardEventInit::new();
            init.set_key("Escape");
            init.set_bubbles(true);
            init.set_cancelable(true);
            let ev = web_glue::dom::KeyboardEvent::new_with_keyboard_event_init_dict(phase, &init).unwrap();
            target.dispatch_event(&ev).unwrap();
        }
        crate::newcore::flush_sync();
        sleep_ms(20).await;
    }

    /// T-9 (BR-13), the browser half: one Escape closes the menu inside a
    /// region, the next the region. The app's key listener and the portals'
    /// one are two window listeners. The second round installs them in the
    /// other order: the portals' stays, and the app's is new with each
    /// opened region.
    #[wasm_bindgen_test]
    async fn one_escape_closes_the_menu_then_the_region() {
        let (_mount, sim) = setup_sim("/");
        let _app = boot_list_detail(region).await;
        for round in 1..=2 {
            button_named("row").click();
            crate::newcore::flush_sync();
            button_named("open menu").click();
            crate::newcore::flush_sync();
            assert!(shows("the menu") && shows("detail-screen"), "round {round}: both open");

            press_escape().await;
            assert!(!shows("the menu"), "round {round}: the menu closes");
            assert!(shows("detail-screen"), "round {round}: the region stays");

            press_escape().await;
            assert!(!shows("detail-screen"), "round {round}: then the region closes");
            // The pop's own history step, before the next push.
            deliver_self_back(&sim);
        }
        stop();
    }

    /// T-15 (BR-19): the row that opened a detail has focus again when the
    /// detail closes, drawn as a region or as a dialog that traps focus.
    #[wasm_bindgen_test]
    async fn focus_returns_to_the_row_when_the_detail_closes() {
        for (name, presenter) in [("region", region as fn() -> _), ("dialog", dialog)] {
            let (_mount, sim) = setup_sim("/");
            let app = boot_list_detail(presenter).await;
            let row = button_named("row");
            row.focus().unwrap();
            row.click();
            crate::newcore::flush_sync();
            sleep_ms(20).await;
            let field = detail_field();
            field.clone().unchecked_into::<web_glue::dom::HtmlElement>().focus().unwrap();
            assert!(has_focus(&field), "{name}: test setup");
            assert!(row.is_connected(), "{name}: presented, with the list beneath");

            app.nav.pop();
            crate::newcore::flush_sync();
            deliver_self_back(&sim);
            sleep_ms(20).await;
            assert!(!shows("detail-screen"), "{name}: closed");
            assert!(has_focus(&row), "{name}: focus is back on the row");
            stop();
        }
    }

    /// T-15 (BR-8, BR-19): a field being typed into keeps focus, its text
    /// and its selection when the window crosses the breakpoint and the
    /// live detail moves, both ways.
    #[wasm_bindgen_test]
    async fn a_field_keeps_focus_and_selection_across_a_crossing() {
        for (name, presenter) in [("region", region as fn() -> _), ("dialog", dialog)] {
            let (_mount, _sim) = setup_sim("/");
            let app = boot_list_detail(presenter).await;
            let row = button_named("row");
            app.nav.push(&DETAIL, ());
            crate::newcore::flush_sync();
            sleep_ms(20).await;
            assert!(row.is_connected(), "{name}: presented, with the list beneath");
            let field: web_glue::dom::HtmlInputElement =
                detail_field().unchecked_into();
            field.focus().unwrap();
            field.set_selection_range(2, 6).unwrap();
            let in_dialog = || field.closest("[data-portal-id]").unwrap().is_some();
            for width in [500.0, 1280.0] {
                app.resize(width);
                sleep_ms(20).await;
                assert_eq!(in_dialog(), name == "dialog" && width > 1000.0, "{name} at {width}: it moved");
                assert!(field.is_connected(), "{name} at {width}: the same field");
                assert!(has_focus(&field), "{name} at {width}: still focused");
                assert_eq!(field.value(), "half typed");
                let selection = (field.selection_start().ok().flatten(), field.selection_end().ok().flatten());
                assert_eq!(selection, (Some(2), Some(6)), "{name} at {width}");
            }
            stop();
        }
    }

    const GENERAL: Route<()> = Route::<()>::new("general", "/general");
    const NOTIFICATIONS: Route<()> = Route::<()>::new("notifications", "/notifications");
    const SECURITY: Route<()> = Route::<()>::new("security", "/security");
    const CATEGORIES: Route<()> = Route::<()>::new("categories", "");

    /// `/projects`, with `/settings` presented over it: a stack of its own
    /// whose categories open in a region, General the default (UC-10).
    struct SettingsApp {
        outer: NavHandle,
        inner: Rc<RefCell<Option<NavHandle>>>,
        /// The settings layout's `StackNav`.
        nav: Rc<RefCell<Option<runtime_vocabulary::prims::StackNav>>>,
        viewport: runtime_world::Signal<runtime_shared::ViewportSize>,
    }

    impl SettingsApp {
        /// Boot at an address that already has Settings open, and wait for
        /// the frames it and its own stack open in.
        async fn restart(default: runtime_vocabulary::prims::DefaultDetail) -> Self {
            let app = Self::boot(default).await;
            sleep_ms(50).await;
            app
        }

        async fn boot(default: runtime_vocabulary::prims::DefaultDetail) -> Self {
            use runtime_shared::Breakpoint;
            use runtime_vocabulary::prims::{Presentation, StackNav};
            use runtime_vocabulary::{text, view};
            let outer: Rc<RefCell<Option<NavHandle>>> = Rc::default();
            let inner: Rc<RefCell<Option<NavHandle>>> = Rc::default();
            let nav: Rc<RefCell<Option<StackNav>>> = Rc::default();
            let viewport = Rc::new(Cell::new(None));
            let (fill, fill_inner, fill_nav, sized) = (outer.clone(), inner.clone(), nav.clone(), viewport.clone());
            start(move || {
                sized.set(Some(runtime_vocabulary::viewport::viewport_ctx().size_signal()));
                let (fill, fill_inner, fill_nav, default) =
                    (fill.clone(), fill_inner.clone(), fill_nav.clone(), default.clone());
                let page = |label: &'static str| move |_: ()| text().content(label).build();
                let settings = move |_: ()| {
                    let (fill, nav) = (fill_inner.clone(), fill_nav.clone());
                    let beside = region();
                    stack_navigator(&CATEGORIES)
                        .screen(CATEGORIES, page("categories-screen"))
                        .screen(GENERAL, page("general-screen"))
                        .screen(NOTIFICATIONS, page("notifications-screen"))
                        .screen(SECURITY, page("security-screen"))
                        .present(GENERAL, Presentation::adaptive(beside.clone()))
                        .present(NOTIFICATIONS, Presentation::adaptive(beside.clone()))
                        .present(SECURITY, Presentation::adaptive(beside))
                        .default_detail(default.clone())
                        .layout(move || {
                            let stack = runtime_world::inject::<StackNav>().expect("around the layout");
                            let presented = (stack.presented)();
                            *nav.borrow_mut() = Some(stack);
                            view().child(navigator_outlet()).child(presented).build()
                        })
                        .on_handle(move |h| *fill.borrow_mut() = Some(h))
                        .build()
                };
                stack_navigator(&PROJECTS)
                    .screen(PROJECTS, page("projects-screen"))
                    .screen(SETTINGS, settings)
                    .present(SETTINGS, Presentation::adaptive(dialog()).wide_from(Breakpoint::Xs))
                    .on_handle(move |h| *fill.borrow_mut() = Some(h))
                    .build()
            });
            let outer = outer.borrow().clone().expect("NavHandle filled at mount");
            let app = Self { outer, inner, nav, viewport: viewport.get().expect("built") };
            app.resize(1280.0);
            // On web a surface opens from the first frame on.
            sleep_ms(50).await;
            app
        }

        fn resize(&self, width: f32) {
            self.viewport.set(runtime_shared::ViewportSize::new(width, 800.0));
            crate::newcore::flush_sync();
        }

        async fn open(&self) {
            self.outer.push(&SETTINGS, ());
            crate::newcore::flush_sync();
            // The settings stack waits for a frame of its own.
            sleep_ms(50).await;
        }

        fn choose(&self, route: &Route<()>) {
            self.inner.borrow().as_ref().expect("settings is open").show(route, ());
            crate::newcore::flush_sync();
        }

        /// The settings layout's own back arrow.
        fn arrow(&self) {
            let pop = self.nav.borrow().as_ref().expect("settings is open").pop.clone();
            pop();
            crate::newcore::flush_sync();
        }
    }

    /// Whether the settings list shows with `detail` and nothing else beside
    /// it.
    fn beside_the_categories(detail: &str) -> bool {
        let all = ["general-screen", "notifications-screen", "security-screen"];
        shows("categories-screen") && all.iter().all(|s| shows(s) == (*s == detail))
    }

    /// T-28 (UC-10, UC-12, BR-26): the default adds no history entry; two
    /// categories share one, and Back goes to the default, then out.
    #[wasm_bindgen_test]
    async fn back_from_a_category_shows_the_default_then_closes_settings() {
        let (_mount, sim) = setup_sim("/projects");
        let app = SettingsApp::boot(runtime_vocabulary::prims::DefaultDetail::new(GENERAL, ())).await;
        app.open().await;
        assert!(beside_the_categories("general-screen"), "{}", text_of(&body()));
        assert_eq!(sim.borrow().entries, ["/projects", "/projects#settings/general"], "{:?}", sim.borrow().log);
        app.choose(&NOTIFICATIONS);
        assert_eq!(sim.borrow().current(), "/projects#settings/notifications");
        app.choose(&SECURITY);
        assert_eq!(sim.borrow().entries, ["/projects", "/projects#settings/general", "/projects#settings/security"]);
        assert!(beside_the_categories("security-screen"), "{}", text_of(&body()));

        browser_back(&sim);
        assert_eq!(sim.borrow().current(), "/projects#settings/general");
        assert!(beside_the_categories("general-screen"), "{}", text_of(&body()));
        browser_back(&sim);
        assert_eq!(sim.borrow().current(), "/projects");
        assert!(!shows("categories-screen"), "settings closed: {}", text_of(&body()));
        assert!(shows("projects-screen"));
        stop();
    }

    /// T-34 (BR-33), the browser half: a picked category has the list's
    /// entry, so Back leaves. After narrowing, a pop in the app writes the
    /// list's address over it.
    #[wasm_bindgen_test]
    async fn back_leaves_settings_from_a_picked_category() {
        let default = || runtime_vocabulary::prims::DefaultDetail::new(GENERAL, ()).back_leaves(true);
        let (_mount, sim) = setup_sim("/projects");
        let app = SettingsApp::boot(default()).await;
        app.open().await;
        app.choose(&SECURITY);
        assert_eq!(sim.borrow().entries, ["/projects", "/projects#settings/security"], "{:?}", sim.borrow().log);
        browser_back(&sim);
        assert_eq!(sim.borrow().current(), "/projects");
        assert!(!shows("categories-screen"), "{}", text_of(&body()));

        app.open().await;
        app.choose(&SECURITY);
        app.resize(500.0);
        assert!(shows("security-screen") && !shows("categories-screen"), "pushed: {}", text_of(&body()));
        app.arrow();
        assert!(shows("categories-screen") && !shows("security-screen"), "{}", text_of(&body()));
        assert_eq!(sim.borrow().entries, ["/projects", "/projects#settings"], "{:?}", sim.borrow().log);
        stop();
    }

    /// T-35 (BR-34, UC-14), the browser half: a link to the default's own
    /// path becomes the default at the list's address, and one Back leaves.
    #[wasm_bindgen_test]
    async fn a_link_to_the_default_folds_to_the_lists_address() {
        crate::url_provider::install_url_provider();
        let (_mount, sim) = setup_sim("/settings/general");
        runtime_shared::primitives::navigator::set_initial_path(Some("/settings/general".to_string()));
        let default = runtime_vocabulary::prims::DefaultDetail::new(GENERAL, ()).fold_own_link(true);
        let _app = SettingsApp::boot(default).await;
        assert!(beside_the_categories("general-screen"), "{}", text_of(&body()));
        assert_eq!(sim.borrow().current(), "/projects#settings/general", "{:?}", sim.borrow().log);
        browser_back(&sim);
        assert_eq!(sim.borrow().current(), "/projects");
        assert!(!shows("categories-screen"), "{}", text_of(&body()));
        stop();
    }

    /// T-41 (UC-15, BR-39): Settings over a sorted page, a category, a
    /// reload, Back twice and Forward twice.
    #[wasm_bindgen_test]
    async fn an_adaptive_screen_is_written_over_its_page_through_a_reload() {
        // Installed before the launch path is seeded, or its own seed wins.
        crate::url_provider::install_url_provider();
        const PAGE: &str = "/projects?sort=name";
        const GENERAL_AT: &str = "/projects?sort=name#settings/general";
        const SECURITY_AT: &str = "/projects?sort=name#settings/security";
        let default = || runtime_vocabulary::prims::DefaultDetail::new(GENERAL, ());
        let (_mount, sim) = setup_sim(PAGE);
        let app = SettingsApp::boot(default()).await;
        app.open().await;
        assert_eq!(sim.borrow().entries, [PAGE, GENERAL_AT], "{:?}", sim.borrow().log);
        app.choose(&SECURITY);
        assert_eq!(sim.borrow().entries, [PAGE, GENERAL_AT, SECURITY_AT], "{:?}", sim.borrow().log);

        stop();
        let _mount = setup_mount();
        arm_sim_history(&sim);
        runtime_shared::primitives::navigator::set_initial_path(Some(PAGE.to_string()));
        let _app = SettingsApp::restart(default()).await;
        runtime_shared::primitives::navigator::set_initial_path(None);
        assert!(beside_the_categories("security-screen"), "{}", text_of(&body()));
        assert_eq!(sim.borrow().entries.len(), 3, "a reload adds none: {:?}", sim.borrow().log);
        assert_eq!(sim.borrow().current(), SECURITY_AT);

        browser_back(&sim);
        assert_eq!(sim.borrow().current(), GENERAL_AT);
        assert!(beside_the_categories("general-screen"), "{}", text_of(&body()));
        browser_back(&sim);
        assert_eq!(sim.borrow().current(), PAGE);
        assert!(!shows("categories-screen") && shows("projects-screen"), "{}", text_of(&body()));
        browser_forward(&sim);
        sleep_ms(50).await;
        assert!(beside_the_categories("general-screen"), "{}", text_of(&body()));
        browser_forward(&sim);
        assert!(beside_the_categories("security-screen"), "{}", text_of(&body()));
        assert_eq!(sim.borrow().current(), SECURITY_AT);
        assert_eq!(sim.borrow().entries.len(), 3, "{:?}", sim.borrow().log);
        stop();
    }

    /// T-41 (BR-39): a tab change under a non-modal surface moves the page
    /// and keeps the fragment, and closing leaves the new page.
    #[wasm_bindgen_test]
    async fn a_page_change_under_a_surface_keeps_the_fragment() {
        use runtime_shared::Breakpoint;
        use runtime_vocabulary::prims::Presentation;
        const CHAT: Route<()> = Route::<()>::new("chat", "");
        const FILES: Route<()> = Route::<()>::new("files", "/files");
        const PANEL: Route<()> = Route::<()>::new("panel", "/panel");
        let (mount, sim) = setup_sim("/");
        let outer: Rc<RefCell<Option<NavHandle>>> = Rc::default();
        let tabs: Rc<RefCell<Option<NavHandle>>> = Rc::default();
        let (fill, fill_tabs) = (outer.clone(), tabs.clone());
        start(move || {
            let page = |label: &'static str| move |_: ()| runtime_vocabulary::text().content(label).build();
            let fill_tabs = fill_tabs.clone();
            let fill = fill.clone();
            stack_navigator(&ROOT)
                .screen(ROOT, move |_| {
                    let fill_tabs = fill_tabs.clone();
                    runtime_vocabulary::builders::swap_navigator(&CHAT)
                        .screen(CHAT, page("chat-screen"))
                        .screen(FILES, page("files-screen"))
                        .layout(|| navigator_outlet().build())
                        .on_handle(move |h| *fill_tabs.borrow_mut() = Some(h))
                        .build()
                })
                .screen(PANEL, page("panel-screen"))
                .present(PANEL, Presentation::adaptive(region()).wide_from(Breakpoint::Xs))
                .layout(|| {
                    let stack = runtime_world::inject::<runtime_vocabulary::prims::StackNav>().expect("in layout");
                    let presented = (stack.presented)();
                    runtime_vocabulary::view().child(navigator_outlet().build()).child(presented).build()
                })
                .on_handle(move |h| *fill.borrow_mut() = Some(h))
                .build()
        });
        sleep_ms(50).await;
        let outer = outer.borrow().clone().expect("mounted");
        outer.push(&PANEL, ());
        crate::newcore::flush_sync();
        assert_eq!(sim.borrow().current(), "/#panel", "{:?}", sim.borrow().log);
        tabs.borrow().clone().expect("mounted").select(&FILES, ());
        crate::newcore::flush_sync();
        assert_eq!(sim.borrow().current(), "/files#panel", "{:?}", sim.borrow().log);
        assert_eq!(sim.borrow().entries.len(), 3, "{:?}", sim.borrow().log);

        outer.pop();
        crate::newcore::flush_sync();
        deliver_self_back(&sim);
        assert_eq!(sim.borrow().current(), "/files", "{:?}", sim.borrow().log);
        assert!(text_of(&mount).contains("files-screen"), "{}", text_of(&mount));
        assert!(!text_of(&mount).contains("panel-screen"), "{}", text_of(&mount));
        stop();
    }

    /// A category opened by its own path has no entry for the list, so a
    /// pop to it rewrites the address it leaves.
    #[wasm_bindgen_test]
    async fn a_pop_from_a_cold_category_names_what_it_shows() {
        // Installed before the launch path is seeded, or its own seed wins.
        crate::url_provider::install_url_provider();
        let (_mount, sim) = setup_sim("/settings/security");
        runtime_shared::primitives::navigator::set_initial_path(Some("/settings/security".to_string()));
        let app = SettingsApp::restart(runtime_vocabulary::prims::DefaultDetail::new(GENERAL, ())).await;
        runtime_shared::primitives::navigator::set_initial_path(None);
        assert_eq!(sim.borrow().entries, ["/projects", "/projects#settings/security"], "{:?}", sim.borrow().log);
        app.inner.borrow().as_ref().expect("settings is open").pop();
        crate::newcore::flush_sync();
        let showing = ["categories-screen", "general-screen", "security-screen"].map(shows);
        assert_eq!(showing, [true, true, false], "{:?}", sim.borrow().log);
        assert_eq!(sim.borrow().current(), "/projects#settings/general", "{:?}", sim.borrow().log);
        stop();
    }

    /// BR-42 (UC-18): an anchor inside an adaptive screen is joined to it.
    #[wasm_bindgen_test]
    async fn an_anchor_inside_an_adaptive_screen_keeps_the_screen_in_the_address() {
        let (_mount, sim) = setup_sim("/projects");
        let app = SettingsApp::boot(runtime_vocabulary::prims::DefaultDetail::new(GENERAL, ())).await;
        app.open().await;
        assert!(runtime_vocabulary::handlers::navigate("#photo"));
        crate::newcore::flush_sync();
        assert_eq!(sim.borrow().current(), "/projects#settings/general;photo", "{:?}", sim.borrow().log);
        stop();
    }

    /// BR-38: an adaptive screen's own path opens it, and the address is
    /// rewritten over the page with the entries BR-23 gives.
    #[wasm_bindgen_test]
    async fn an_own_path_is_rewritten_into_the_fragment() {
        // Installed before the launch path is seeded, or its own seed wins.
        crate::url_provider::install_url_provider();
        let (_mount, sim) = setup_sim("/settings");
        runtime_shared::primitives::navigator::set_initial_path(Some("/settings".to_string()));
        let _app = SettingsApp::restart(runtime_vocabulary::prims::DefaultDetail::new(GENERAL, ())).await;
        runtime_shared::primitives::navigator::set_initial_path(None);
        assert!(beside_the_categories("general-screen"), "{}", text_of(&body()));
        assert_eq!(
            sim.borrow().entries,
            ["/projects", "/projects#settings/general"],
            "{:?}",
            sim.borrow().log
        );
        browser_back(&sim);
        assert!(!shows("categories-screen"), "{}", text_of(&body()));
        stop();
    }

    /// A list that isn't its stack's root, `/projects` over `/`, with a
    /// detail that took its place in the history. The browser walks over one
    /// entry for the two screens; only the detail was popped, and the list
    /// stayed up at the address of the screen under it.
    #[wasm_bindgen_test]
    async fn regression_browser_back_over_a_detail_in_the_lists_place_leaves_the_list_too() {
        use runtime_shared::Breakpoint;
        use runtime_vocabulary::prims::{DefaultDetail, Presentation};
        const FIRST: Route<()> = Route::<()>::new("first", "/projects/first");
        let (mount, sim) = setup_sim("/");
        let handle: Rc<RefCell<Option<NavHandle>>> = Rc::default();
        let fill = handle.clone();
        start(move || {
            let page = |label: &'static str| move |_: ()| runtime_vocabulary::text().content(label).build();
            let beside = |p| Presentation::adaptive(p).wide_from(Breakpoint::Xs);
            let region = region();
            let fill = fill.clone();
            stack_navigator(&ROOT)
                .screen(ROOT, page("root-screen"))
                .screen(PROJECTS, page("projects-screen"))
                .screen(FIRST, page("first-screen"))
                .screen(PROJECT, page("project-screen"))
                .present(FIRST, beside(region.clone()))
                .present(PROJECT, beside(region))
                .default_detail(DefaultDetail::new(FIRST, ()).back_leaves(true).fold_own_link(true))
                .on_handle(move |h| *fill.borrow_mut() = Some(h))
                .build()
        });
        let nav = handle.borrow().clone().expect("NavHandle filled at mount");
        sleep_ms(50).await;
        nav.push(&PROJECTS, ());
        crate::newcore::flush_sync();
        assert!(text_of(&mount).contains("first-screen"), "{}", text_of(&mount));
        nav.show(&PROJECT, ());
        crate::newcore::flush_sync();
        assert_eq!(sim.borrow().entries, ["/", "/projects#projects/42"], "{:?}", sim.borrow().log);
        browser_back(&sim);
        assert_eq!(sim.borrow().current(), "/");
        let text = text_of(&mount);
        assert!(text.contains("root-screen") && !text.contains("projects-screen"), "{text}");

        // Folding from that place: a pop would have gone to `/`.
        nav.push(&PROJECTS, ());
        crate::newcore::flush_sync();
        nav.show(&PROJECT, ());
        crate::newcore::flush_sync();
        nav.show(&FIRST, ());
        crate::newcore::flush_sync();
        assert!(!self_back_pending(), "{:?}", sim.borrow().log);
        assert_eq!(sim.borrow().entries, ["/", "/projects"], "{:?}", sim.borrow().log);
        assert!(text_of(&mount).contains("first-screen"), "{}", text_of(&mount));
        stop();
    }

    const TAB_FILES: Route<()> = Route::<()>::new("files", "/files");
    const FILE_LIST: Route<()> = Route::<()>::new("file-list", "");
    const FILE: Route<()> = Route::<()>::new("file", "/7");
    const FILE_LOG: Route<()> = Route::<()>::new("file-log", "/7/log");
    const FILE_HELP: Route<()> = Route::<()>::new("file-help", "/help");

    /// Tabs at the root: chat, and files, a stack whose file and its log are
    /// adaptive screens and whose help is a plain one. The files tab mounts
    /// when it is first shown.
    struct TabsApp {
        sim: Rc<RefCell<SimHistory>>,
        files: Rc<RefCell<Option<NavHandle>>>,
        _mount: web_glue::dom::Element,
    }

    impl TabsApp {
        /// `reloaded`: the entry was written by an earlier document of the app.
        async fn launch(address: &str, reloaded: bool) -> Self {
            use runtime_shared::Breakpoint;
            use runtime_vocabulary::prims::Presentation;
            crate::url_provider::install_url_provider();
            let (mount, sim) = setup_sim(address);
            if reloaded {
                sim.borrow_mut().tags[0] = Some(EntryTag { key: mint_key(), prev: None });
            }
            let page = address.split('#').next().unwrap_or_default();
            runtime_shared::primitives::navigator::set_initial_path(Some(page.to_string()));
            let files: Rc<RefCell<Option<NavHandle>>> = Rc::default();
            let fill = files.clone();
            start(move || {
                let page = |label: &'static str| move |_: ()| runtime_vocabulary::text().content(label).build();
                let fill = fill.clone();
                runtime_vocabulary::builders::swap_navigator(&ROOT)
                    .screen(ROOT, page("chat-screen"))
                    .screen(TAB_FILES, move |_| {
                        let fill = fill.clone();
                        let beside = region();
                        let over = |p| Presentation::adaptive(p).wide_from(Breakpoint::Xs);
                        stack_navigator(&FILE_LIST)
                            .screen(FILE_LIST, page("list-screen"))
                            .screen(FILE, page("file-screen"))
                            .screen(FILE_LOG, page("log-screen"))
                            .screen(FILE_HELP, page("help-screen"))
                            .present(FILE, over(beside.clone()))
                            .present(FILE_LOG, over(beside))
                            .on_handle(move |h| *fill.borrow_mut() = Some(h))
                            .build()
                    })
                    .mount_policy(runtime_vocabulary::prims::MountPolicy::LazyDisposing)
                    .layout(|| navigator_outlet().build())
                    .build()
            });
            // On web a surface opens from the first frame on.
            sleep_ms(50).await;
            runtime_shared::primitives::navigator::set_initial_path(None);
            TabsApp { sim, files, _mount: mount }
        }

        fn entries(&self) -> Vec<String> {
            self.sim.borrow().entries.clone()
        }

        /// Pop the files stack and let the browser follow.
        fn pop(&self) -> String {
            self.files.borrow().as_ref().expect("the files tab is mounted").pop();
            crate::newcore::flush_sync();
            settle(&self.sim);
            let now = self.sim.borrow().current();
            now
        }
    }

    /// Deliver every traversal still in flight.
    fn settle(sim: &Rc<RefCell<SimHistory>>) {
        while !sim.borrow().pending.is_empty() {
            deliver_next(sim);
        }
    }

    /// Open `link` in the running app.
    async fn follow(link: &str) {
        assert!(runtime_vocabulary::handlers::navigate(link), "{link} is routed");
        crate::newcore::flush_sync();
        sleep_ms(50).await;
    }

    /// The user edits the address, or follows a plain `<a href="#x">`: the
    /// browser adds an entry with no tag and says so.
    async fn edit_address(sim: &Rc<RefCell<SimHistory>>, to: &str) {
        {
            let mut h = sim.borrow_mut();
            let keep = h.index + 1;
            h.entries.truncate(keep);
            h.tags.truncate(keep);
            h.entries.push(to.to_string());
            h.tags.push(None);
            h.index = keep;
        }
        handle_popstate(to);
        crate::newcore::flush_sync();
        sleep_ms(50).await;
    }

    /// The first visit to an address opened Settings, which wrote only its
    /// own part over the page: `#settings`, with Security on show, and a
    /// reload lost it (UC-16).
    #[wasm_bindgen_test]
    async fn regression_a_first_visit_keeps_the_category_in_the_address() {
        crate::url_provider::install_url_provider();
        let (_mount, sim) = setup_sim("/projects?sort=name#settings/security");
        runtime_shared::primitives::navigator::set_initial_path(Some("/projects?sort=name".into()));
        let app = SettingsApp::restart(runtime_vocabulary::prims::DefaultDetail::new(GENERAL, ())).await;
        runtime_shared::primitives::navigator::set_initial_path(None);
        assert!(beside_the_categories("security-screen"));
        assert_eq!(sim.borrow().entries, ["/projects?sort=name", "/projects?sort=name#settings/security"]);
        drop(app);
        stop();
    }

    /// Only the opener of the first adaptive screen moved its own path into
    /// the fragment: one two screens deep kept `/files/7/log`, and a pop left
    /// `/files/7/log#files/7`.
    #[wasm_bindgen_test]
    async fn regression_an_own_path_two_adaptive_screens_deep_is_rewritten() {
        for (address, top) in
            [("/files/7/log", "/files#files/7/log"), ("/files#files/7/log;top", "/files#files/7/log;top")]
        {
            let app = TabsApp::launch(address, false).await;
            assert!(shows("list-screen") && shows("log-screen"), "{address}");
            assert_eq!(app.entries(), ["/files", "/files#files/7", top], "{address}");
            assert_eq!(app.pop(), "/files#files/7", "{address}");
            assert!(shows("file-screen"), "{address}");
            assert_eq!(app.pop(), "/files", "{address}");
            stop();
        }
    }

    /// The tab a link mounts read the fragment off the live address, so its
    /// screen had no entry, and closing it wrote over the entry before. After
    /// a reload every link counted as part of the reload, to the same effect.
    #[wasm_bindgen_test]
    async fn regression_a_link_into_a_tab_not_yet_mounted_adds_an_entry() {
        for reloaded in [false, true] {
            for link in ["/files#files/7", "/files/7"] {
                let app = TabsApp::launch("/", reloaded).await;
                follow(link).await;
                assert!(shows("list-screen") && shows("file-screen"), "{link}");
                assert_eq!(app.entries(), ["/", "/files", "/files#files/7"], "{link}, reloaded: {reloaded}");
                assert_eq!(app.pop(), "/files", "{link}");
                assert_eq!(app.sim.borrow().index, 1, "{link}: back on the page's entry");
                stop();
            }
        }
    }

    /// The parent's command wrote its own part of a link, and the navigator
    /// it mounted showed the rest without saying so: Security under
    /// `#settings`, or a tab's page under the tab's own address.
    #[wasm_bindgen_test]
    async fn regression_a_link_names_the_screen_a_mounting_navigator_shows() {
        for link in ["/projects#settings/security", "/settings/security"] {
            let (_mount, sim) = setup_sim("/projects");
            let app = SettingsApp::boot(runtime_vocabulary::prims::DefaultDetail::new(GENERAL, ())).await;
            follow(link).await;
            assert!(beside_the_categories("security-screen"), "{link}");
            assert_eq!(sim.borrow().entries, ["/projects", "/projects#settings/security"], "{link}");
            drop(app);
            stop();
        }
        let app = TabsApp::launch("/", false).await;
        follow("/files/help").await;
        assert!(shows("help-screen"));
        assert_eq!(app.entries(), ["/", "/files/help"]);
        assert_eq!(app.pop(), "/files");
        assert!(shows("list-screen"));
        stop();
    }

    /// A second plain anchor link took the address the browser had written
    /// for the adaptive screen's, and dropped the screen from it.
    #[wasm_bindgen_test]
    async fn regression_a_second_plain_anchor_keeps_the_adaptive_screen() {
        let (_mount, sim) = setup_sim("/projects");
        let app = SettingsApp::boot(runtime_vocabulary::prims::DefaultDetail::new(GENERAL, ())).await;
        edit_address(&sim, "/projects#settings/security").await;
        assert!(beside_the_categories("security-screen"));
        for anchor in ["photo", "name"] {
            edit_address(&sim, &format!("/projects#{anchor}")).await;
            assert_eq!(sim.borrow().current(), format!("/projects#settings/security;{anchor}"));
            assert!(beside_the_categories("security-screen"), "{anchor}");
        }
        drop(app);
        stop();
    }

    /// An untagged entry with an anchor on another page counted as an anchor
    /// on this one, so the page never changed.
    #[wasm_bindgen_test]
    async fn regression_an_anchor_on_another_page_goes_to_the_page() {
        let app = TabsApp::launch("/", false).await;
        edit_address(&app.sim, "/files#intro").await;
        assert!(shows("list-screen") && !shows("chat-screen"));
        assert_eq!(app.sim.borrow().current(), "/files#intro");
        stop();
    }

    /// On a window made narrow, going back from a picked category shows the
    /// list, and the address went on naming the default detail.
    #[wasm_bindgen_test]
    async fn regression_back_to_the_list_on_a_narrow_window_names_the_list() {
        for by_browser in [true, false] {
            let (_mount, sim) = setup_sim("/projects");
            let app = SettingsApp::boot(runtime_vocabulary::prims::DefaultDetail::new(GENERAL, ())).await;
            app.open().await;
            app.choose(&SECURITY);
            app.resize(500.0);
            if by_browser {
                browser_back(&sim);
            } else {
                app.inner.borrow().as_ref().expect("mounted").pop();
                crate::newcore::flush_sync();
                settle(&sim);
            }
            sleep_ms(50).await;
            assert!(shows("categories-screen") && !shows("general-screen"), "by_browser: {by_browser}");
            assert_eq!(sim.borrow().current(), "/projects#settings", "by_browser: {by_browser}");
            stop();
        }
    }

    // =================================================================
    // Invariant suite, driven through the `SimHistory` fake. Each test
    // names the invariant it pins.
    // =================================================================

    const SETTINGS: Route<()> = Route::<()>::new("settings", "/settings");
    const DOCS: Route<()> = Route::<()>::new("docs", "/docs");
    const DEEP: Route<()> = Route::<()>::new("deep", "/deep");
    const NESTED_INDEX: Route<()> = Route::<()>::new("nindex", "");
    const NESTED_DETAIL: Route<()> = Route::<()>::new("ndetail", "/detail");

    /// Two-screen swap app (`/` + `/settings`) with a chrome bar, so the
    /// layout is a real author tree around the outlet.
    fn boot_swap_app() -> NavHandle {
        let handle: Rc<RefCell<Option<NavHandle>>> = Rc::new(RefCell::new(None));
        let fill = handle.clone();
        start(move || {
            runtime_vocabulary::builders::swap_navigator(&ROOT)
                .screen(ROOT, |_| {
                    runtime_vocabulary::text().content("HOME CONTENT").build()
                })
                .screen(SETTINGS, |_| {
                    runtime_vocabulary::text().content("SETTINGS CONTENT").build()
                })
                .layout(|| {
                    runtime_vocabulary::view()
                        .child(navigator_outlet())
                        .child(runtime_vocabulary::text().content("BAR"))
                        .build()
                })
                .on_handle({
                    // The build closure is `Fn` (a hot patch re-runs the
                    // app root), so an inner `move` must take a fresh
                    // clone rather than the captured one.
                    let fill = fill.clone();
                    move |h| *fill.borrow_mut() = Some(h)
                })
                .build()
        });
        let h = handle.borrow_mut().take();
        h.expect("NavHandle filled at mount")
    }

    /// `Select` mirrors into pushState; browser Back reconciles into a
    /// `Select` of the previous route and writes NO history of its own
    /// (the staged-dispatch suppress bit — `before_command` returns
    /// `true` while RECONCILING, so nothing is pushed for the echo).
    #[wasm_bindgen_test]
    fn swap_select_pushes_url_and_browser_back_selects_previous() {
        let (mount, sim) = setup_sim("/");
        let nav = boot_swap_app();

        nav.select(&SETTINGS, ());
        crate::newcore::flush_sync();
        assert!(text_of(&mount).contains("SETTINGS CONTENT"));
        assert!(
            sim.borrow().log.contains(&"push:/settings".to_string()),
            "Select pushed the URL, log: {:?}",
            sim.borrow().log
        );
        assert_eq!(sim.borrow().current(), "/settings");

        let log_len_before = sim.borrow().log.len();
        browser_back(&sim);
        let t = text_of(&mount);
        assert!(t.contains("HOME CONTENT"), "back re-selects home: {t}");
        assert!(!t.contains("SETTINGS CONTENT"), "settings swapped out: {t}");
        assert_eq!(
            sim.borrow().log.len(),
            log_len_before,
            "reconciling a popstate must not write history again, log: {:?}",
            sim.borrow().log
        );
        stop();
    }

    // -----------------------------------------------------------------
    // Screen state ⇄ query params (the URL half of the `ScreenState`
    // contract; the framework half lives in
    // `runtime-vocabulary/tests/navigator_screen_state.rs`).
    // -----------------------------------------------------------------

    /// A navigation carrying state writes the query to the address bar.
    ///
    /// `regression`: `push_state` used to receive the command's `url`,
    /// which is path-only — so the state a navigation carried never
    /// reached the URL, and reloading or sharing the link lost it. Worse,
    /// the write actively ERASED any query the user had arrived with.
    #[wasm_bindgen_test]
    fn regression_navigation_state_is_written_to_the_url() {
        let (mount, sim) = setup_sim("/");
        let nav = boot_swap_app();

        nav.select_with_state(&SETTINGS, (), QueryParams::new().with("tab", "audio"));
        crate::newcore::flush_sync();

        assert!(text_of(&mount).contains("SETTINGS CONTENT"));
        assert_eq!(
            sim.borrow().current(),
            "/settings?tab=audio",
            "the screen's state must reach the address bar, log: {:?}",
            sim.borrow().log
        );
        stop();
    }

    /// An empty state writes NO `?` — two equivalent URLs must compare
    /// equal in history, and a bare trailing `?` would break that.
    #[wasm_bindgen_test]
    fn stateless_navigation_writes_a_bare_path() {
        let (_mount, sim) = setup_sim("/");
        let nav = boot_swap_app();
        nav.select(&SETTINGS, ());
        crate::newcore::flush_sync();
        assert_eq!(sim.borrow().current(), "/settings");
        stop();
    }

    /// Changing ONLY the query is a real navigation: it earns a history
    /// entry, and Back returns to the previous state.
    ///
    /// `regression`: the swap's "already-active URL" dedupe compared paths
    /// alone, so a filter change was mistaken for a no-op — the address bar
    /// silently disagreed with the screen.
    #[wasm_bindgen_test]
    fn regression_query_only_change_is_a_navigation_not_a_noop() {
        let (_mount, sim) = setup_sim("/");
        let nav = boot_swap_app();

        nav.select_with_state(&SETTINGS, (), QueryParams::new().with("tab", "audio"));
        crate::newcore::flush_sync();
        nav.select_with_state(&SETTINGS, (), QueryParams::new().with("tab", "video"));
        crate::newcore::flush_sync();
        assert_eq!(
            sim.borrow().current(),
            "/settings?tab=video",
            "the second state change moved the URL, log: {:?}",
            sim.borrow().log
        );

        browser_back(&sim);
        assert_eq!(
            sim.borrow().current(),
            "/settings?tab=audio",
            "Back undoes a state change, log: {:?}",
            sim.borrow().log
        );

        // Re-selecting the SAME path with the SAME state is still a no-op.
        let before = sim.borrow().log.len();
        nav.select_with_state(&SETTINGS, (), QueryParams::new().with("tab", "audio"));
        crate::newcore::flush_sync();
        assert_eq!(
            sim.borrow().log.len(),
            before,
            "identical state must not push a duplicate entry, log: {:?}",
            sim.borrow().log
        );
        stop();
    }

    /// `pathname()` is what a cold boot resolves its initial screen from,
    /// so it must report the query the user arrived with.
    ///
    /// `regression`: it read `location.pathname()`, which excludes the
    /// search string — a deep link's state was invisible to the app.
    #[wasm_bindgen_test]
    fn regression_pathname_reports_the_query() {
        let (_mount, _sim) = setup_sim("/items/5?tab=notes&page=3");
        assert_eq!(pathname(), "/items/5?tab=notes&page=3");
        let current = pathname();
        let (path, query) = split_query(&current);
        assert_eq!(path, "/items/5", "routing sees the path only");
        assert_eq!(query.get("tab"), Some("notes"));
        assert_eq!(query.get_as::<u32>("page"), Some(3));
    }

    /// Browser Forward after Back re-selects the forward route.
    #[wasm_bindgen_test]
    fn swap_browser_forward_reselects() {
        let (mount, sim) = setup_sim("/");
        let nav = boot_swap_app();

        nav.select(&SETTINGS, ());
        crate::newcore::flush_sync();
        browser_back(&sim);
        assert!(text_of(&mount).contains("HOME CONTENT"));

        browser_forward(&sim);
        let t = text_of(&mount);
        assert!(t.contains("SETTINGS CONTENT"), "forward re-selects settings: {t}");
        stop();
    }

    /// `Push` mirrors into pushState; browser Back pops the stack.
    #[wasm_bindgen_test]
    fn stack_push_pushes_url_and_browser_back_pops() {
        let (mount, sim) = setup_sim("/");
        let nav = boot_stack_app(&mount);

        nav.push(&DETAIL, ());
        crate::newcore::flush_sync();
        assert!(text_of(&mount).contains("detail-screen"));
        assert!(
            sim.borrow().log.contains(&"push:/detail".to_string()),
            "Push pushed the URL, log: {:?}",
            sim.borrow().log
        );

        browser_back(&sim);
        let t = text_of(&mount);
        assert!(t.contains("root-screen"), "back popped to root: {t}");
        assert!(!t.contains("detail-screen"), "detail released: {t}");
        stop();
    }

    /// Regression: a programmatic `pop()` moves the browser back exactly
    /// once and the echoed popstate must NOT pop again (pending-self-pop
    /// swallow — double-popping past the root was the failure mode); and
    /// a ROOT pop is a handler no-op that must never `history.back()`
    /// out of the app. The second half is only testable against a fake
    /// history: a real `back()` here would unload the test page.
    #[wasm_bindgen_test]
    fn regression_programmatic_pop_swallows_echo_and_root_pop_never_leaves_the_app() {
        let (mount, sim) = setup_sim("/");
        let nav = boot_stack_app(&mount);

        nav.push(&DETAIL, ());
        crate::newcore::flush_sync();

        nav.pop();
        crate::newcore::flush_sync();
        assert!(text_of(&mount).contains("root-screen"), "pop committed");
        assert_eq!(sim.borrow().backs(), 1, "one history.back(), log: {:?}", sim.borrow().log);

        // The browser delivers the popstate for OUR back — must be inert.
        deliver_self_back(&sim);
        assert!(
            text_of(&mount).contains("root-screen"),
            "echo did not pop again: {}",
            text_of(&mount)
        );

        // A root pop is a handler no-op and must not move the browser.
        let backs_before = sim.borrow().backs();
        nav.pop();
        crate::newcore::flush_sync();
        assert_eq!(
            sim.borrow().backs(),
            backs_before,
            "root pop must not history.back() out of the app, log: {:?}",
            sim.borrow().log
        );
        stop();
    }

    /// Regression (pop then push before the back traverses): the push's
    /// `pushState` must wait for the in-flight `history.back()` to land,
    /// or the traversal moves the browser off the pushed entry. Pre-fix
    /// the fake ends on `/` under the detail screen.
    #[wasm_bindgen_test]
    fn regression_push_issued_while_self_back_in_flight_lands_after_it() {
        let (mount, sim) = setup_sim("/");
        let nav = boot_stack_app(&mount);
        nav.push(&DETAIL, ());
        crate::newcore::flush_sync();

        nav.pop();
        nav.push(&DETAIL, ());
        crate::newcore::flush_sync();
        assert!(text_of(&mount).contains("detail-screen"), "push committed");
        assert_eq!(
            sim.borrow().pushes(),
            1,
            "the second pushState waits for the back to traverse, log: {:?}",
            sim.borrow().log
        );

        deliver_self_back(&sim);
        assert_eq!(sim.borrow().current(), "/detail", "log: {:?}", sim.borrow().log);
        assert!(text_of(&mount).contains("detail-screen"), "echo was inert");

        browser_back(&sim);
        assert_eq!(sim.borrow().current(), "/");
        assert!(text_of(&mount).contains("root-screen"), "back popped to root: {}", text_of(&mount));
        stop();
    }

    /// Same race for `replace`: a `replaceState` issued while a self back
    /// is in flight rewrote the entry being LEFT, so the address bar
    /// ended on the popped-to URL instead of the replacement.
    #[wasm_bindgen_test]
    fn regression_replace_issued_while_self_back_in_flight_lands_after_it() {
        let (mount, sim) = setup_sim("/");
        let nav = boot_stack_app(&mount);
        nav.push(&DETAIL, ());
        crate::newcore::flush_sync();

        nav.pop();
        nav.replace(&DETAIL, ());
        crate::newcore::flush_sync();
        assert!(text_of(&mount).contains("detail-screen"), "replace committed");

        deliver_self_back(&sim);
        assert_eq!(sim.borrow().current(), "/detail", "log: {:?}", sim.borrow().log);
        assert_eq!(sim.borrow().index, 0, "rewrote the popped-to entry in place, log: {:?}", sim.borrow().log);
        stop();
    }

    /// A `pop` issued behind a queued write must queue too: issuing its
    /// `back()` immediately would race the first back and undo an entry
    /// the queued push has not created yet. `pop, push, pop` plays out
    /// as three sequential browser moves and ends on the root.
    #[wasm_bindgen_test]
    fn regression_pop_queued_behind_a_pending_write_waits_its_turn() {
        let (mount, sim) = setup_sim("/");
        let nav = boot_stack_app(&mount);
        nav.push(&DETAIL, ());
        crate::newcore::flush_sync();

        nav.pop();
        nav.push(&DETAIL, ());
        nav.pop();
        crate::newcore::flush_sync();
        assert!(text_of(&mount).contains("root-screen"), "stack back at root");
        assert_eq!(sim.borrow().backs(), 1, "second back queued, log: {:?}", sim.borrow().log);

        deliver_self_back(&sim);
        assert_eq!(
            sim.borrow().log[sim.borrow().log.len() - 2..],
            ["push:/detail".to_string(), "back".to_string()],
            "the push reaches the browser before the second back"
        );
        deliver_self_back(&sim);
        assert_eq!(sim.borrow().current(), "/", "log: {:?}", sim.borrow().log);
        assert!(text_of(&mount).contains("root-screen"), "both echoes inert");
        stop();
    }

    // =================================================================
    // Popstate attribution by entry tag: a user traversal that reaches
    // the browser while our own `history.back()` is in flight. The fake
    // queues traversals the way Chrome resolves them (see `SimHistory`).
    // =================================================================

    /// Four-screen stack (`/`, `/detail`, `/deep`, `/settings`).
    fn boot_stack4() -> NavHandle {
        let handle: Rc<RefCell<Option<NavHandle>>> = Rc::new(RefCell::new(None));
        let fill = handle.clone();
        start(move || {
            stack_navigator(&ROOT)
                .screen(ROOT, |_| runtime_vocabulary::text().content("S-root").build())
                .screen(DETAIL, |_| runtime_vocabulary::text().content("S-detail").build())
                .screen(DEEP, |_| runtime_vocabulary::text().content("S-deep").build())
                .screen(SETTINGS, |_| runtime_vocabulary::text().content("S-settings").build())
                .layout(|| navigator_outlet().build())
                .on_handle({
                    // The build closure is `Fn` (a hot patch re-runs the
                    // app root), so an inner `move` must take a fresh
                    // clone rather than the captured one.
                    let fill = fill.clone();
                    move |h| *fill.borrow_mut() = Some(h)
                })
                .build()
        });
        let h = handle.borrow_mut().take();
        h.expect("NavHandle filled at mount")
    }

    /// Regression (user Forward swallowed as our pop's echo): the user
    /// pressed Forward and, before its popstate arrived, an app handler
    /// popped. Chrome resolves our back against the Forward's landing —
    /// the committed entry — and drops it, so the ONLY popstate is the
    /// user's. The counting swallow took it for our echo: the root stayed
    /// on screen under `/deep`, and with the back dropped nothing ever
    /// repaired it. Pre-fix: "S-root" at `/deep`.
    #[wasm_bindgen_test]
    fn regression_user_forward_ahead_of_a_self_back_is_applied_not_swallowed() {
        let (mount, sim) = setup_sim("/");
        let nav = boot_stack4();
        nav.push(&DETAIL, ());
        crate::newcore::flush_sync();
        nav.push(&DEEP, ());
        crate::newcore::flush_sync();
        browser_back(&sim);
        assert!(text_of(&mount).contains("S-detail"));

        user_go(&sim, 1);
        nav.pop();
        crate::newcore::flush_sync();
        assert!(text_of(&mount).contains("S-root"), "pop committed: {}", text_of(&mount));
        assert_eq!(sim.borrow().pending.len(), 1, "our back resolved to the committed entry and was dropped");

        assert_eq!(deliver_next(&sim), Mover::User);
        assert_eq!(sim.borrow().current(), "/deep");
        assert!(
            text_of(&mount).contains("S-deep"),
            "the user's Forward is a navigation, not our echo: {}",
            text_of(&mount)
        );
        assert!(!self_back_pending(), "the overtaken back's wait is cancelled");

        // Nothing is left waiting for an echo that will never come: the
        // next navigation writes history at once.
        let pushes = sim.borrow().pushes();
        nav.push(&SETTINGS, ());
        crate::newcore::flush_sync();
        assert_eq!(sim.borrow().pushes(), pushes + 1, "log: {:?}", sim.borrow().log);
        assert_eq!(sim.borrow().current(), "/settings");
        stop();
    }

    /// Regression (user Back jump swallowed): the user jumped two entries
    /// back (the button's long-press menu) just before an app pop. Both
    /// traversals land — the user's first, then ours, resolved from the
    /// user's landing. The user's popstate is not our target and must be
    /// reconciled; ours then arrives with nothing pending and is
    /// reconciled too. Pre-fix: the first popstate was swallowed and the
    /// screen sat on "S-deep" under `/detail`.
    #[wasm_bindgen_test]
    fn regression_user_back_jump_ahead_of_a_self_back_is_applied() {
        let (mount, sim) = setup_sim("/");
        let nav = boot_stack4();
        for r in [&DETAIL, &DEEP, &SETTINGS] {
            nav.push(r, ());
            crate::newcore::flush_sync();
        }
        assert_eq!(sim.borrow().current(), "/settings");

        user_go(&sim, -2);
        nav.pop();
        crate::newcore::flush_sync();
        assert!(text_of(&mount).contains("S-deep"), "pop committed");

        assert_eq!(deliver_next(&sim), Mover::User);
        assert_eq!(sim.borrow().current(), "/detail");
        assert!(
            text_of(&mount).contains("S-detail"),
            "the screen follows the user's landing: {}",
            text_of(&mount)
        );
        assert!(!self_back_pending());

        assert_eq!(deliver_next(&sim), Mover::App);
        assert_eq!(sim.borrow().current(), "/");
        assert!(
            text_of(&mount).contains("S-root"),
            "our late back is reconciled like any traversal: {}",
            text_of(&mount)
        );
        stop();
    }

    /// Two quick user Backs queued BEHIND our back: ours lands first and
    /// is swallowed (it is exactly our target), then both of the user's
    /// are applied. Coverage for the order the counting swallow already
    /// handled — the tag match must not regress it.
    #[wasm_bindgen_test]
    fn two_quick_user_backs_behind_a_self_back_are_both_applied() {
        let (mount, sim) = setup_sim("/");
        let nav = boot_stack4();
        for r in [&DETAIL, &DEEP, &SETTINGS] {
            nav.push(r, ());
            crate::newcore::flush_sync();
        }

        nav.pop();
        crate::newcore::flush_sync();
        user_go(&sim, -1);
        user_go(&sim, -1);

        deliver_self_back(&sim);
        assert_eq!(sim.borrow().current(), "/deep");
        assert!(text_of(&mount).contains("S-deep"), "echo inert: {}", text_of(&mount));
        assert_eq!(deliver_next(&sim), Mover::User);
        assert!(text_of(&mount).contains("S-detail"), "first Back: {}", text_of(&mount));
        assert_eq!(deliver_next(&sim), Mover::User);
        assert_eq!(sim.borrow().current(), "/");
        assert!(text_of(&mount).contains("S-root"), "second Back: {}", text_of(&mount));
        stop();
    }

    /// Regression (queue misfire): `pop(); push(x)` queued the push behind
    /// the back; a user Forward then landed first. Taken for the echo, it
    /// released the queue and `/settings` was pushed over the entry the
    /// user had just moved to. The queued write encodes a navigation
    /// relative to an entry the user has left, so it is dropped, and the
    /// screen follows the user. Pre-fix: `push:/settings` after the
    /// user's landing, "S-settings" on screen.
    #[wasm_bindgen_test]
    fn regression_writes_queued_behind_an_overtaken_self_back_are_dropped() {
        let (mount, sim) = setup_sim("/");
        let nav = boot_stack4();
        nav.push(&DETAIL, ());
        crate::newcore::flush_sync();
        nav.push(&DEEP, ());
        crate::newcore::flush_sync();
        browser_back(&sim);

        user_go(&sim, 1);
        nav.pop();
        nav.push(&SETTINGS, ());
        crate::newcore::flush_sync();
        assert!(text_of(&mount).contains("S-settings"), "pop + push committed");
        let log_len = sim.borrow().log.len();

        assert_eq!(deliver_next(&sim), Mover::User);
        assert!(
            !sim.borrow().log[log_len..].iter().any(|l| l == "push:/settings"),
            "the queued push must not land on the user's entry, log: {:?}",
            sim.borrow().log
        );
        assert_eq!(sim.borrow().current(), "/deep");
        assert!(text_of(&mount).contains("S-deep"), "{}", text_of(&mount));
        assert!(!self_back_pending());
        stop();
    }

    /// Regression (untagged landing taken for the echo): the user jumped
    /// back onto an entry from before the app booted — same document, no
    /// tag. It cannot be our target, so it is reconciled. Pre-fix: "root"
    /// on screen under `/detail`.
    #[wasm_bindgen_test]
    fn regression_user_landing_on_a_pre_app_entry_during_a_self_back_is_applied() {
        let mount = setup_mount();
        runtime_shared::primitives::navigator::set_initial_path(None);
        let sim = install_sim_history_over(&["/detail"], "/");
        let nav = boot_stack_app(&mount);
        nav.push(&DETAIL, ());
        crate::newcore::flush_sync();
        assert!(
            sim.borrow().tags[1].is_some() && sim.borrow().tags[0].is_none(),
            "the boot entry was adopted on the first push; the pre-app entry left alone: {:?}",
            sim.borrow().tags
        );

        user_go(&sim, -2);
        nav.pop();
        crate::newcore::flush_sync();
        assert!(text_of(&mount).contains("root-screen"));

        assert_eq!(deliver_next(&sim), Mover::User);
        assert_eq!(sim.borrow().current(), "/detail");
        assert!(
            text_of(&mount).contains("detail-screen"),
            "an untagged landing is never our echo: {}",
            text_of(&mount)
        );
        assert!(!self_back_pending());
        stop();
    }

    /// A pop from an entry that carries no tag (app code pushed it, and a
    /// browser Forward reconciled onto it) has no exact landing to match:
    /// the first popstate is taken as the echo, the attribution this
    /// module had before tags. Pins the documented fallback.
    #[wasm_bindgen_test]
    fn pop_from_an_untagged_entry_falls_back_to_first_popstate_as_echo() {
        let (mount, sim) = setup_sim("/");
        let nav = boot_stack_app(&mount);
        // App code outside the navigator: `history.pushState(null, "", "/detail")`.
        {
            let mut h = sim.borrow_mut();
            h.entries.push("/detail".to_string());
            h.tags.push(None);
            h.index = 1;
        }
        browser_back(&sim);
        browser_forward(&sim);
        assert!(text_of(&mount).contains("detail-screen"), "Forward reconciled onto the untagged entry");

        nav.pop();
        crate::newcore::flush_sync();
        assert!(self_back_pending());
        deliver_self_back(&sim);
        assert!(!self_back_pending(), "first popstate taken as the echo");
        assert!(text_of(&mount).contains("root-screen"));
        stop();
    }

    /// Regression (reload): a reloaded document restarts its id counter,
    /// so an entry it pushes can carry the same numeric id as a restored
    /// entry an earlier document wrote. The session half of the key keeps
    /// them apart: here the user's Forward lands on `(new, 2)` while our
    /// back targets `(old, 2)`, and it must be applied, not swallowed.
    /// Also pins that the reload's boot claim keeps the restored entry's
    /// key (the replace re-tags it with the key its successor links to).
    #[wasm_bindgen_test]
    fn regression_reload_restarted_ids_do_not_collide_with_restored_entries() {
        const OLD: u64 = 111;
        const NEW: u64 = 222;
        let (mount, sim) = setup_sim("/");
        begin_session_for_tests(OLD);
        let nav = boot_stack_app(&mount);
        nav.push(&DETAIL, ());
        crate::newcore::flush_sync();
        let restored = sim.borrow().tags[1].expect("pushed entry tagged");
        assert_eq!(restored.key, EntryKey { session: OLD, id: 2 });
        stop();

        // Reload at `/detail`: new document, counter back at 1.
        begin_session_for_tests(NEW);
        let mount = setup_mount();
        arm_sim_history(&sim);
        runtime_shared::primitives::navigator::set_initial_path(Some("/detail".to_string()));
        let handle: Rc<RefCell<Option<NavHandle>>> = Rc::new(RefCell::new(None));
        let fill = handle.clone();
        start(move || {
            stack_navigator(&ROOT)
                .screen(ROOT, |_| runtime_vocabulary::text().content("S-root").build())
                .screen(DETAIL, |_| runtime_vocabulary::text().content("S-detail").build())
                .screen(DEEP, |_| runtime_vocabulary::text().content("S-deep").build())
                .layout(|| navigator_outlet().build())
                .on_handle({
                    // The build closure is `Fn` (a hot patch re-runs the
                    // app root), so an inner `move` must take a fresh
                    // clone rather than the captured one.
                    let fill = fill.clone();
                    move |h| *fill.borrow_mut() = Some(h)
                })
                .build()
        });
        runtime_shared::primitives::navigator::set_initial_path(None);
        let nav = { let h = handle.borrow_mut().take(); h.expect("handle") };
        assert!(text_of(&mount).contains("S-detail"), "{}", text_of(&mount));
        // The boot claim keeps the restored entry's key and adds none.
        assert_eq!(sim.borrow().current_tag(), Some(restored));
        assert_eq!(sim.borrow().entries.len(), 2);

        for _ in 0..2 {
            nav.push(&DEEP, ());
            crate::newcore::flush_sync();
        }
        assert_eq!(
            sim.borrow().current_tag().map(|t| t.key),
            Some(EntryKey { session: NEW, id: restored.key.id }),
            "same numeric id as the restored entry"
        );
        browser_back(&sim);
        assert!(text_of(&mount).contains("S-deep"));

        // Our back targets (OLD, 2); the user's Forward lands on (NEW, 2).
        user_go(&sim, 1);
        nav.pop();
        crate::newcore::flush_sync();
        assert_eq!(deliver_next(&sim), Mover::User);
        assert!(
            text_of(&mount).contains("S-deep"),
            "same id, other session: not our echo: {}",
            text_of(&mount)
        );
        assert!(!self_back_pending());
        stop();
    }

    /// Regression (nested): an inner stack's pop raced a user Back jump
    /// that left the section entirely. The user's landing (`/`) changes
    /// the OUTER swap's slice, so attribution is page-wide, not
    /// per-navigator: it must reach the parent. Pre-fix: swallowed,
    /// "DOCS INDEX" under `/`.
    #[wasm_bindgen_test]
    fn regression_user_traversal_overtaking_a_nested_self_back_reaches_the_parent() {
        let (mount, sim) = setup_sim("/");
        let outer: Rc<RefCell<Option<NavHandle>>> = Rc::new(RefCell::new(None));
        let inner: Rc<RefCell<Option<NavHandle>>> = Rc::new(RefCell::new(None));
        let (o, i) = (outer.clone(), inner.clone());
        start(move || {
            let i = i.clone();
            runtime_vocabulary::builders::swap_navigator(&ROOT)
                .screen(ROOT, |_| {
                    runtime_vocabulary::text().content("HOME CONTENT").build()
                })
                .screen(DOCS, move |_| {
                    let i = i.clone();
                    stack_navigator(&NESTED_INDEX)
                        .screen(NESTED_INDEX, |_| {
                            runtime_vocabulary::text().content("DOCS INDEX").build()
                        })
                        .screen(NESTED_DETAIL, |_| {
                            runtime_vocabulary::text().content("NESTED DETAIL").build()
                        })
                        .layout(|| navigator_outlet().build())
                        .on_handle({
                            // Fresh clone per build (the closure is `Fn`).
                            let i = i.clone();
                            move |h| *i.borrow_mut() = Some(h)
                        })
                        .build()
                })
                .layout(|| navigator_outlet().build())
                .on_handle({
                    // Fresh clone per build (the closure is `Fn`).
                    let o = o.clone();
                    move |h| *o.borrow_mut() = Some(h)
                })
                .build()
        });
        let onav = { let h = outer.borrow_mut().take(); h.expect("outer handle") };
        onav.select(&DOCS, ());
        crate::newcore::flush_sync();
        let inav = { let h = inner.borrow_mut().take(); h.expect("nested handle") };
        inav.push(&NESTED_DETAIL, ());
        crate::newcore::flush_sync();
        assert_eq!(sim.borrow().current(), "/docs/detail");

        user_go(&sim, -2);
        inav.pop();
        crate::newcore::flush_sync();
        assert!(text_of(&mount).contains("DOCS INDEX"), "inner pop committed");

        assert_eq!(deliver_next(&sim), Mover::User);
        assert_eq!(sim.borrow().current(), "/");
        let t = text_of(&mount);
        assert!(t.contains("HOME CONTENT"), "the parent followed the user out of the section: {t}");
        assert!(!self_back_pending());
        stop();
    }

    /// Regression (bfcache): the page was left for another document while
    /// our back was in flight, and the user came back to it through the
    /// back/forward cache — on `/detail`, the entry our back never left.
    /// Its popstate will never arrive here. Pre-fix the wait stayed
    /// armed: every later write queued forever and the root stayed on
    /// screen under `/detail`.
    #[wasm_bindgen_test]
    fn regression_bfcache_restore_cancels_a_self_back_that_never_landed() {
        let (mount, sim) = setup_sim("/");
        let nav = boot_stack_app(&mount);
        nav.push(&DETAIL, ());
        crate::newcore::flush_sync();
        nav.pop();
        crate::newcore::flush_sync();
        assert!(self_back_pending());

        // Cross-document navigation discarded the traversal; `pageshow`
        // (persisted) fires on the restored page.
        sim.borrow_mut().pending.clear();
        handle_page_restored();
        crate::newcore::flush_sync();
        assert!(!self_back_pending(), "the wait is cancelled");
        assert!(
            text_of(&mount).contains("detail-screen"),
            "the screen follows the restored entry: {}",
            text_of(&mount)
        );
        let pushes = sim.borrow().pushes();
        nav.pop();
        crate::newcore::flush_sync();
        assert_eq!(sim.borrow().backs(), 2, "history moves again, log: {:?}", sim.borrow().log);
        deliver_self_back(&sim);
        assert_eq!(sim.borrow().pushes(), pushes);
        assert_eq!(sim.borrow().current(), "/");
        stop();
    }

    /// A restore onto the entry the screens already show is a no-op.
    #[wasm_bindgen_test]
    fn bfcache_restore_with_nothing_pending_writes_and_dispatches_nothing() {
        let (mount, sim) = setup_sim("/");
        let nav = boot_stack_app(&mount);
        nav.push(&DETAIL, ());
        crate::newcore::flush_sync();
        let log_len = sim.borrow().log.len();
        handle_page_restored();
        crate::newcore::flush_sync();
        assert_eq!(sim.borrow().log.len(), log_len);
        assert!(text_of(&mount).contains("detail-screen"));
        stop();
    }

    /// The suppress bit's second half: a reconciled Pop must not ALSO
    /// run `after_commit`'s reveal bookkeeping — that would drop a
    /// second entry from the recorded history and the NEXT browser back
    /// would land on the wrong screen. Two forward pushes, two backs.
    #[wasm_bindgen_test]
    fn regression_reconciled_pop_bookkeeping_is_not_applied_twice() {
        let (mount, sim) = setup_sim("/");
        let handle: Rc<RefCell<Option<NavHandle>>> = Rc::new(RefCell::new(None));
        let fill = handle.clone();
        start(move || {
            stack_navigator(&ROOT)
                .screen(ROOT, |_| runtime_vocabulary::text().content("S-root").build())
                .screen(DETAIL, |_| runtime_vocabulary::text().content("S-detail").build())
                .screen(DEEP, |_| runtime_vocabulary::text().content("S-deep").build())
                .layout(|| navigator_outlet().build())
                .on_handle({
                    // The build closure is `Fn` (a hot patch re-runs the
                    // app root), so an inner `move` must take a fresh
                    // clone rather than the captured one.
                    let fill = fill.clone();
                    move |h| *fill.borrow_mut() = Some(h)
                })
                .build()
        });
        let nav = { let h = handle.borrow_mut().take(); h.expect("handle") };

        nav.push(&DETAIL, ());
        crate::newcore::flush_sync();
        nav.push(&DEEP, ());
        crate::newcore::flush_sync();
        assert!(text_of(&mount).contains("S-deep"));
        assert_eq!(sim.borrow().pushes(), 2);

        browser_back(&sim);
        assert_eq!(sim.borrow().current(), "/detail");
        assert!(
            text_of(&mount).contains("S-detail"),
            "first back landed on /detail: {}",
            text_of(&mount)
        );

        browser_back(&sim);
        assert_eq!(sim.borrow().current(), "/");
        assert!(
            text_of(&mount).contains("S-root"),
            "second back landed on the root — the first reconcile popped \
             exactly one recorded entry: {}",
            text_of(&mount)
        );
        stop();
    }

    /// Regression (owned-slice guard): a popstate whose URL change lives
    /// in a NESTED navigator's slice must not remount the parent's
    /// screen — remounting would tear the nested navigator down
    /// mid-transition. Also pins nested base-path composition
    /// (`/docs` + `/detail`).
    #[wasm_bindgen_test]
    fn regression_nested_stack_popstate_does_not_remount_parent_swap_screen() {
        let (mount, sim) = setup_sim("/");
        let outer: Rc<RefCell<Option<NavHandle>>> = Rc::new(RefCell::new(None));
        let inner: Rc<RefCell<Option<NavHandle>>> = Rc::new(RefCell::new(None));
        let docs_builds = Rc::new(Cell::new(0u32));

        let (o, i, dbuilds) = (outer.clone(), inner.clone(), docs_builds.clone());
        start(move || {
            let i = i.clone();
            let dbuilds = dbuilds.clone();
            runtime_vocabulary::builders::swap_navigator(&ROOT)
                .screen(ROOT, |_| {
                    runtime_vocabulary::text().content("HOME CONTENT").build()
                })
                .screen(DOCS, move |_| {
                    dbuilds.set(dbuilds.get() + 1);
                    let i = i.clone();
                    stack_navigator(&NESTED_INDEX)
                        .screen(NESTED_INDEX, |_| {
                            runtime_vocabulary::text().content("DOCS INDEX").build()
                        })
                        .screen(NESTED_DETAIL, |_| {
                            runtime_vocabulary::text().content("NESTED DETAIL").build()
                        })
                        .layout(|| navigator_outlet().build())
                        .on_handle({
                    // The build closure is `Fn` (a hot patch re-runs the
                    // app root), so an inner `move` must take a fresh
                    // clone rather than the captured one.
                    let i = i.clone();
                    move |h| *i.borrow_mut() = Some(h)
                })
                        .build()
                })
                .layout(|| navigator_outlet().build())
                .on_handle({
                    // The build closure is `Fn` (a hot patch re-runs the
                    // app root), so an inner `move` must take a fresh
                    // clone rather than the captured one.
                    let o = o.clone();
                    move |h| *o.borrow_mut() = Some(h)
                })
                .build()
        });
        let onav = { let h = outer.borrow_mut().take(); h.expect("outer handle") };

        onav.select(&DOCS, ());
        crate::newcore::flush_sync();
        assert!(text_of(&mount).contains("DOCS INDEX"));
        assert_eq!(docs_builds.get(), 1);
        let inav = { let h = inner.borrow_mut().take(); h.expect("nested handle at screen build") };

        inav.push(&NESTED_DETAIL, ());
        crate::newcore::flush_sync();
        assert!(text_of(&mount).contains("NESTED DETAIL"));
        assert_eq!(
            sim.borrow().current(),
            "/docs/detail",
            "nested push composed its base, log: {:?}",
            sim.borrow().log
        );

        // Browser back to /docs: the NESTED stack pops; the parent swap's
        // owned slice (/docs) is unchanged and must not remount.
        browser_back(&sim);
        let t = text_of(&mount);
        assert!(t.contains("DOCS INDEX"), "nested stack popped to index: {t}");
        assert!(!t.contains("NESTED DETAIL"), "nested detail released: {t}");
        assert_eq!(
            docs_builds.get(),
            1,
            "parent swap screen must NOT rebuild when only the nested slice changed"
        );
        stop();
    }

    /// Scroll is remembered on push and restored on browser back; forward
    /// navigations land at the top. The navigator does it, not this
    /// service: with no scroll view around it, the outlet is the surface.
    /// The outlet is styled as a real scroll box (bounded height +
    /// `overflow: hidden`, which is still programmatically scrollable)
    /// over tall screens, so this asserts against actual DOM `scrollTop`.
    #[wasm_bindgen_test]
    fn stack_scroll_snapshot_restores_on_browser_back() {
        use runtime_shared::{Length, StyleRules, Tokenized};

        // A screen holding 600px of content. The screen ROOT is pinned to
        // the outlet's height by the navigator's screen fill (as on
        // native, where the outlet is a flex column); its content
        // overflows it, and that overflow is what the outlet scrolls.
        // `flex_shrink: 0` keeps the content its full height inside the
        // pinned root.
        fn tall(label: &'static str) -> runtime_scene::Element {
            runtime_vocabulary::view()
                .child(
                    runtime_vocabulary::view()
                        .style(StyleRules {
                            height: Some(Tokenized::Literal(Length::Px(600.0))),
                            flex_shrink: Some(Tokenized::Literal(0.0)),
                            ..Default::default()
                        })
                        .child(runtime_vocabulary::text().content(label))
                        .build(),
                )
                .build()
        }

        let (mount, sim) = setup_sim("/");
        let handle: Rc<RefCell<Option<NavHandle>>> = Rc::new(RefCell::new(None));
        let fill = handle.clone();
        start(move || {
            stack_navigator(&ROOT)
                .screen(ROOT, |_| tall("SCROLL-ROOT"))
                .screen(DETAIL, |_| tall("SCROLL-DETAIL"))
                .layout(|| {
                    navigator_outlet()
                        .style(StyleRules {
                            height: Some(Tokenized::Literal(Length::Px(40.0))),
                            overflow: Some(runtime_shared::Overflow::Hidden),
                            ..Default::default()
                        })
                        .build()
                })
                .on_handle({
                    // The build closure is `Fn` (a hot patch re-runs the
                    // app root), so an inner `move` must take a fresh
                    // clone rather than the captured one.
                    let fill = fill.clone();
                    move |h| *fill.borrow_mut() = Some(h)
                })
                .build()
        });
        let nav = { let h = handle.borrow_mut().take(); h.expect("handle") };
        assert!(text_of(&mount).contains("SCROLL-ROOT"));

        // The outlet is the element whose scroll the sync records.
        let outlet = outlet_element(&mount);
        assert!(
            outlet.scroll_height() > outlet.client_height(),
            "outlet must actually overflow for scroll to be observable \
             (scroll_height {} vs client_height {})",
            outlet.scroll_height(),
            outlet.client_height()
        );

        // The user scrolled the root screen before navigating away.
        outlet.set_scroll_top(120);
        assert_eq!(outlet.scroll_top(), 120, "browser accepted the scroll");

        nav.push(&DETAIL, ());
        crate::newcore::flush_sync();
        assert_eq!(
            outlet_element(&mount).scroll_top(),
            0,
            "a fresh screen starts at the top"
        );

        browser_back(&sim);
        assert_eq!(
            outlet_element(&mount).scroll_top(),
            120,
            "back restores the scroll the user left the root at"
        );
        stop();
    }

    /// #2852, the website shape: one `scroll_view` around the outlet,
    /// shared by every page. Opening a page after scrolling another landed
    /// as far down the new page; Back did not return to the old offset.
    /// And the browser must not restore the document's scroll on top.
    #[wasm_bindgen_test]
    fn regression_swap_resets_and_restores_the_scroll_view_around_the_outlet() {
        use runtime_shared::{Length, StyleRules, Tokenized};

        fn tall(label: &'static str) -> runtime_scene::Element {
            runtime_vocabulary::view()
                .style(StyleRules {
                    height: Some(Tokenized::Literal(Length::Px(600.0))),
                    flex_shrink: Some(Tokenized::Literal(0.0)),
                    ..Default::default()
                })
                .child(runtime_vocabulary::text().content(label))
                .build()
        }

        let (mount, sim) = setup_sim("/");
        let handle: Rc<RefCell<Option<NavHandle>>> = Rc::new(RefCell::new(None));
        let fill = handle.clone();
        start(move || {
            runtime_vocabulary::builders::swap_navigator(&ROOT)
                .screen(ROOT, |_| tall("PAGE-ROOT"))
                .screen(DETAIL, |_| tall("PAGE-DETAIL"))
                .mount_policy(runtime_vocabulary::prims::MountPolicy::LazyDisposing)
                .layout(|| {
                    runtime_vocabulary::builders::scroll_view()
                        .style(StyleRules {
                            height: Some(Tokenized::Literal(Length::Px(40.0))),
                            ..Default::default()
                        })
                        .child(navigator_outlet())
                        .build()
                })
                .on_handle({
                    let fill = fill.clone();
                    move |h| *fill.borrow_mut() = Some(h)
                })
                .build()
        });
        let nav = { let h = handle.borrow_mut().take(); h.expect("handle") };
        assert_eq!(
            web_glue::dom::window().unwrap().history().unwrap().scroll_restoration().unwrap(),
            "manual",
            "the browser leaves scroll to the navigators"
        );
        let scroller = || mount.first_element_child().expect("nav root").first_element_child().expect("scroll view");
        assert!(scroller().scroll_height() > scroller().client_height(), "the page overflows its scroller");

        scroller().set_scroll_top(120);
        assert_eq!(scroller().scroll_top(), 120, "browser accepted the scroll");
        nav.select(&DETAIL, ());
        crate::newcore::flush_sync();
        assert!(text_of(&mount).contains("PAGE-DETAIL"));
        assert_eq!(scroller().scroll_top(), 0, "a new page starts at its top");

        browser_back(&sim);
        assert!(text_of(&mount).contains("PAGE-ROOT"));
        assert_eq!(scroller().scroll_top(), 120, "Back returns to where the page was left");
        stop();
    }

    thread_local! {
        /// The height of a [`website`] page's content, read when the page
        /// builds: a test shortens it to bring a page back shorter.
        static PAGE_HEIGHT: Cell<f32> = const { Cell::new(600.0) };
    }

    /// The website shape: a 40px `scroll_view` around the outlet of a
    /// swap navigator (no `back_history`) over pages [`PAGE_HEIGHT`] tall.
    /// Returns the navigator's handle and the scroller.
    fn website(mount: &web_glue::dom::Element) -> (NavHandle, impl Fn() -> web_glue::dom::Element + '_) {
        use runtime_shared::{Length, StyleRules, Tokenized};

        fn page(label: &'static str) -> runtime_scene::Element {
            runtime_vocabulary::view()
                .style(StyleRules {
                    height: Some(Tokenized::Literal(Length::Px(PAGE_HEIGHT.with(|h| h.get())))),
                    flex_shrink: Some(Tokenized::Literal(0.0)),
                    ..Default::default()
                })
                .child(runtime_vocabulary::text().content(label))
                .build()
        }

        let handle: Rc<RefCell<Option<NavHandle>>> = Rc::new(RefCell::new(None));
        let fill = handle.clone();
        start(move || {
            runtime_vocabulary::builders::swap_navigator(&ROOT)
                .screen(ROOT, |_| page("PAGE-ROOT"))
                .screen(DETAIL, |_| page("PAGE-DETAIL"))
                .mount_policy(runtime_vocabulary::prims::MountPolicy::LazyDisposing)
                .layout(|| {
                    runtime_vocabulary::builders::scroll_view()
                        .style(StyleRules {
                            height: Some(Tokenized::Literal(Length::Px(40.0))),
                            ..Default::default()
                        })
                        .child(navigator_outlet())
                        .build()
                })
                .on_handle({
                    let fill = fill.clone();
                    move |h| *fill.borrow_mut() = Some(h)
                })
                .build()
        });
        let nav = { let h = handle.borrow_mut().take(); h.expect("handle") };
        let scroller = move || mount.first_element_child().expect("nav root").first_element_child().expect("scroll view");
        (nav, scroller)
    }

    /// #3923: browser Back gave a page the offset its URL was LAST left
    /// at, so the first of two entries for one page came back where the
    /// second was left, and Forward did the same. Each entry now comes
    /// back where it was left, both ways.
    #[wasm_bindgen_test]
    fn regression_browser_back_and_forward_restore_each_entrys_offset() {
        let (mount, sim) = setup_sim("/");
        let (nav, scroller) = website(&mount);
        assert!(scroller().scroll_height() > scroller().client_height(), "the page overflows its scroller");

        scroller().set_scroll_top(120);
        nav.select(&DETAIL, ());
        crate::newcore::flush_sync();
        scroller().set_scroll_top(50);
        nav.select(&ROOT, ());
        crate::newcore::flush_sync();
        assert_eq!(scroller().scroll_top(), 0, "the page opened again is a new entry, at its top");
        scroller().set_scroll_top(200);

        browser_back(&sim);
        assert!(text_of(&mount).contains("PAGE-DETAIL"));
        assert_eq!(scroller().scroll_top(), 50);
        browser_back(&sim);
        assert!(text_of(&mount).contains("PAGE-ROOT"));
        assert_eq!(scroller().scroll_top(), 120, "the first root entry, not where the second was left");
        browser_forward(&sim);
        assert_eq!(scroller().scroll_top(), 50, "Forward lands where the detail page was left");
        browser_forward(&sim);
        assert!(text_of(&mount).contains("PAGE-ROOT"));
        assert_eq!(scroller().scroll_top(), 200, "and on the second root entry");
        stop();
    }

    /// A page that comes back shorter than when it was left: the restore
    /// stops at the end of its content (the DOM clamps `scrollTop`, as
    /// every backend's `set_node_scroll` does).
    #[wasm_bindgen_test]
    fn browser_back_onto_a_shorter_page_clamps_to_its_end() {
        let (mount, sim) = setup_sim("/");
        let (nav, scroller) = website(&mount);
        scroller().set_scroll_top(300);
        nav.select(&DETAIL, ());
        crate::newcore::flush_sync();

        PAGE_HEIGHT.with(|h| h.set(100.0));
        browser_back(&sim);
        PAGE_HEIGHT.with(|h| h.set(600.0));
        assert!(text_of(&mount).contains("PAGE-ROOT"));
        let end = scroller().scroll_height() - scroller().client_height();
        assert!(end > 0 && end < 300, "the rebuilt page is shorter than the offset it was left at: {end}");
        assert_eq!(scroller().scroll_top(), end, "the restore stops at the end of the content");
        stop();
    }

    /// The direction of a walk, read off the entry tags.
    #[wasm_bindgen_test]
    fn walk_between_reads_the_direction_off_the_tags() {
        let key = |session, id| EntryKey { session, id };
        let tag = |k: EntryKey, prev: Option<EntryKey>| Some(EntryTag { key: k, prev });
        let (a, b, c) = (key(7, 1), key(7, 2), key(7, 3));
        assert_eq!(walk_between(tag(b, Some(a)), tag(a, None)), HistoryWalk::Back, "one back");
        assert_eq!(walk_between(tag(a, None), tag(b, Some(a))), HistoryWalk::Forward, "one forward");
        assert_eq!(walk_between(tag(c, Some(b)), tag(a, None)), HistoryWalk::Back, "a jump back, by the counter");
        assert_eq!(walk_between(tag(a, None), tag(c, Some(b))), HistoryWalk::Forward, "a jump forward");
        let reloaded = key(9, 1);
        assert_eq!(walk_between(tag(reloaded, Some(c)), tag(c, Some(b))), HistoryWalk::Back, "across a reload, by the link");
        assert_eq!(walk_between(tag(reloaded, None), tag(a, None)), HistoryWalk::Unknown, "no link, other session");
        assert_eq!(walk_between(None, tag(a, None)), HistoryWalk::Unknown, "an untagged entry");
    }

    /// #2933: a kept swap screen holding its OWN `scroll_view` (inside the
    /// screen, not around the outlet). The navigator detaches the kept
    /// screen when another is selected, and a browser drops the scroll
    /// position of every element that leaves the document, so the screen
    /// came back at the top on web while native kept it. Both ways back
    /// (browser Back and selecting the screen again) must land where the
    /// user left it.
    #[wasm_bindgen_test]
    fn regression_kept_swap_screen_keeps_its_own_scroll_view_offset() {
        use runtime_shared::{Length, StyleRules, Tokenized};

        fn scrolling(label: &'static str) -> runtime_scene::Element {
            runtime_vocabulary::builders::scroll_view()
                .style(StyleRules {
                    height: Some(Tokenized::Literal(Length::Px(40.0))),
                    ..Default::default()
                })
                .child(
                    runtime_vocabulary::view()
                        .style(StyleRules {
                            height: Some(Tokenized::Literal(Length::Px(600.0))),
                            flex_shrink: Some(Tokenized::Literal(0.0)),
                            ..Default::default()
                        })
                        .child(runtime_vocabulary::text().content(label))
                        .build(),
                )
                .build()
        }

        let (mount, sim) = setup_sim("/");
        let handle: Rc<RefCell<Option<NavHandle>>> = Rc::new(RefCell::new(None));
        let fill = handle.clone();
        start(move || {
            runtime_vocabulary::builders::swap_navigator(&ROOT)
                .screen(ROOT, |_| scrolling("KEPT-ROOT"))
                .screen(DETAIL, |_| scrolling("KEPT-DETAIL"))
                .mount_policy(runtime_vocabulary::prims::MountPolicy::LazyPersistent)
                .layout(|| navigator_outlet().build())
                .on_handle({
                    let fill = fill.clone();
                    move |h| *fill.borrow_mut() = Some(h)
                })
                .build()
        });
        let nav = { let h = handle.borrow_mut().take(); h.expect("handle") };
        // The screen's own scroller: the only scroll view in the page.
        let scroller = || {
            mount
                .query_selector(&format!("[{}]", crate::scroll_keep::SCROLLER_ATTR))
                .unwrap()
                .expect("the shown screen's scroll view")
        };
        assert!(text_of(&mount).contains("KEPT-ROOT"));
        let root_scroller = scroller();
        assert!(root_scroller.scroll_height() > root_scroller.client_height(), "the screen's content overflows its scroller");
        root_scroller.set_scroll_top(120);
        assert_eq!(root_scroller.scroll_top(), 120, "browser accepted the scroll");

        nav.select(&DETAIL, ());
        crate::newcore::flush_sync();
        assert!(text_of(&mount).contains("KEPT-DETAIL"));
        assert!(!root_scroller.is_connected(), "the kept screen is out of the document while hidden");
        assert_eq!(scroller().scroll_top(), 0, "the other screen starts at its top");

        browser_back(&sim);
        assert!(text_of(&mount).contains("KEPT-ROOT"));
        assert!(root_scroller.is_connected(), "Back shows the SAME kept screen");
        assert_eq!(root_scroller.scroll_top(), 120, "Back lands where the kept screen's scroller was left");

        nav.select(&DETAIL, ());
        crate::newcore::flush_sync();
        nav.select(&ROOT, ());
        crate::newcore::flush_sync();
        assert!(root_scroller.is_connected());
        assert_eq!(root_scroller.scroll_top(), 120, "selecting the kept screen again lands where it was left");
        stop();
        assert_eq!(crate::scroll_keep::recorded_len(), 0, "a torn-down screen leaves no recorded scroller behind");
    }

    /// The outlet element: the mount's nav root's first element child
    /// (the layout here is a bare `navigator_outlet`).
    fn outlet_element(mount: &web_glue::dom::Element) -> web_glue::dom::Element {
        mount
            .first_element_child()
            .expect("nav root")
            .first_element_child()
            .expect("outlet")
    }

    /// Regression: a cold start at a URL whose tail belongs to a NESTED
    /// navigator (`/docs/detail`) must mount the nested screen AND leave
    /// the full URL intact. The root's history claim originally replaced
    /// the entry with its OWN owned slice, clobbering the nested
    /// remainder — a cold `/alerts` load was rewritten to `/`.
    #[wasm_bindgen_test]
    fn regression_cold_start_nested_deep_link_preserves_full_url() {
        let (mount, sim) = setup_sim("/docs/detail");
        runtime_shared::primitives::navigator::set_initial_path(Some("/docs/detail".to_string()));

        start(move || {
            runtime_vocabulary::builders::swap_navigator(&ROOT)
                .screen(ROOT, |_| {
                    runtime_vocabulary::text().content("HOME CONTENT").build()
                })
                .screen(DOCS, move |_| {
                    stack_navigator(&NESTED_INDEX)
                        .screen(NESTED_INDEX, |_| {
                            runtime_vocabulary::text().content("DOCS INDEX").build()
                        })
                        .screen(NESTED_DETAIL, |_| {
                            runtime_vocabulary::text().content("NESTED DETAIL").build()
                        })
                        .layout(|| navigator_outlet().build())
                        .build()
                })
                .layout(|| navigator_outlet().build())
                .build()
        });

        let t = text_of(&mount);
        assert!(t.contains("NESTED DETAIL"), "cold deep link mounted the nested screen: {t}");
        assert_eq!(
            sim.borrow().current(),
            "/docs/detail",
            "root history-claim must not clobber the nested URL slice, log: {:?}",
            sim.borrow().log
        );
        runtime_shared::primitives::navigator::set_initial_path(None);
        stop();
    }

    /// Regression (docs-app catalog bug): selecting a DIFFERENT URL of
    /// the SAME parameterized route must swap the screen (the cache and
    /// no-op guard are URL-keyed, not name-keyed), and re-selecting the
    /// ACTIVE url must NOT push a duplicate history entry.
    #[wasm_bindgen_test]
    fn regression_swap_parameterized_route_selects_by_url_not_name() {
        use runtime_shared::primitives::navigator::RouteParams;
        use std::collections::HashMap as Map;

        #[derive(Clone)]
        struct EntryParams {
            name: String,
        }
        impl RouteParams for EntryParams {
            fn to_path(&self, pattern: &str) -> String {
                pattern.replace(":name", &self.name)
            }
            fn from_segments(segs: &Map<String, String>) -> Option<Self> {
                segs.get("name").map(|n| EntryParams { name: n.clone() })
            }
        }
        const ENTRY: Route<EntryParams> = Route::<EntryParams>::new("entry", "/entry/:name");

        let (mount, sim) = setup_sim("/");
        let handle: Rc<RefCell<Option<NavHandle>>> = Rc::new(RefCell::new(None));
        let fill = handle.clone();
        start(move || {
            runtime_vocabulary::builders::swap_navigator(&ROOT)
                .screen(ROOT, |_| runtime_vocabulary::text().content("OVERVIEW").build())
                .screen(ENTRY, |p: EntryParams| {
                    runtime_vocabulary::text()
                        .content(format!("ENTRY {}", p.name))
                        .build()
                })
                .layout(|| navigator_outlet().build())
                .on_handle({
                    // The build closure is `Fn` (a hot patch re-runs the
                    // app root), so an inner `move` must take a fresh
                    // clone rather than the captured one.
                    let fill = fill.clone();
                    move |h| *fill.borrow_mut() = Some(h)
                })
                .build()
        });
        let nav = { let h = handle.borrow_mut().take(); h.expect("handle") };

        nav.select(&ENTRY, EntryParams { name: "button".into() });
        crate::newcore::flush_sync();
        assert!(text_of(&mount).contains("ENTRY button"));
        assert_eq!(sim.borrow().current(), "/entry/button");

        nav.select(&ENTRY, EntryParams { name: "card".into() });
        crate::newcore::flush_sync();
        let t = text_of(&mount);
        assert!(t.contains("ENTRY card"), "same-route select swapped: {t}");
        assert!(!t.contains("ENTRY button"), "stale entry swapped out: {t}");
        assert_eq!(sim.borrow().current(), "/entry/card");

        let pushes_before = sim.borrow().pushes();
        nav.select(&ENTRY, EntryParams { name: "card".into() });
        crate::newcore::flush_sync();
        assert_eq!(
            sim.borrow().pushes(),
            pushes_before,
            "re-selecting the active URL must not push history, log: {:?}",
            sim.borrow().log
        );

        browser_back(&sim);
        assert!(
            text_of(&mount).contains("ENTRY button"),
            "back re-selects the previous entry: {}",
            text_of(&mount)
        );
        stop();
    }

    /// Cold start at a deep-link URL mounts that screen and the root
    /// seed CLAIMS the history entry via replaceState (stray hash/state
    /// cleared) without rewriting the path.
    #[wasm_bindgen_test]
    fn cold_start_deep_link_mounts_url_screen_and_claims_the_entry() {
        let (mount, sim) = setup_sim("/settings");
        runtime_shared::primitives::navigator::set_initial_path(Some("/settings".to_string()));

        let _nav = boot_swap_app();

        let t = text_of(&mount);
        assert!(t.contains("SETTINGS CONTENT"), "deep link mounted the URL's screen: {t}");
        assert!(!t.contains("HOME CONTENT"), "home not mounted: {t}");
        assert!(
            sim.borrow().log.iter().any(|l| l == "replace:/settings"),
            "root seed claimed the history entry, log: {:?}",
            sim.borrow().log
        );
        runtime_shared::primitives::navigator::set_initial_path(None);
        stop();
    }

    // =================================================================
    // Rebuild-under-a-live-URL: a navigator that mounts AFTER boot.
    // =================================================================

    const TAB: Route<()> = Route::<()>::new("tab", "/tab");

    /// Regression (CrewForge "Back brings me to the project list"): a
    /// `LazyDisposing` section that is disposed and then rebuilt by a
    /// browser Back must reopen the screen the ADDRESS BAR names, not the
    /// nested navigator's configured initial.
    ///
    /// The launch slot answers this at boot and the root clears it once
    /// its subtree is up, so before the fix the rebuilt nested stack had
    /// no way to ask what the URL said at the moment IT mounted: the root
    /// re-selected `/docs` and the `/detail` tail was dropped on the
    /// floor, leaving `/docs/detail` in the address bar with the docs
    /// INDEX on screen. Cold-loading the same URL rendered the detail —
    /// one URL, two screens, decided by how you arrived.
    #[wasm_bindgen_test]
    fn regression_lazy_disposing_rebuild_opens_the_live_url_not_the_initial() {
        let (mount, sim) = setup_sim("/");
        let outer: Rc<RefCell<Option<NavHandle>>> = Rc::new(RefCell::new(None));
        let inner: Rc<RefCell<Option<NavHandle>>> = Rc::new(RefCell::new(None));

        let (o, i) = (outer.clone(), inner.clone());
        start(move || {
            let i = i.clone();
            runtime_vocabulary::builders::swap_navigator(&ROOT)
                .mount_policy(runtime_vocabulary::prims::MountPolicy::LazyDisposing)
                .screen(ROOT, |_| {
                    runtime_vocabulary::text().content("HOME CONTENT").build()
                })
                .screen(SETTINGS, |_| {
                    runtime_vocabulary::text().content("SETTINGS CONTENT").build()
                })
                .screen(DOCS, move |_| {
                    let i = i.clone();
                    stack_navigator(&NESTED_INDEX)
                        .screen(NESTED_INDEX, |_| {
                            runtime_vocabulary::text().content("DOCS INDEX").build()
                        })
                        .screen(NESTED_DETAIL, |_| {
                            runtime_vocabulary::text().content("NESTED DETAIL").build()
                        })
                        .layout(|| navigator_outlet().build())
                        .on_handle({
                    // The build closure is `Fn` (a hot patch re-runs the
                    // app root), so an inner `move` must take a fresh
                    // clone rather than the captured one.
                    let i = i.clone();
                    move |h| *i.borrow_mut() = Some(h)
                })
                        .build()
                })
                .layout(|| navigator_outlet().build())
                .on_handle({
                    // The build closure is `Fn` (a hot patch re-runs the
                    // app root), so an inner `move` must take a fresh
                    // clone rather than the captured one.
                    let o = o.clone();
                    move |h| *o.borrow_mut() = Some(h)
                })
                .build()
        });
        let onav = { let h = outer.borrow_mut().take(); h.expect("outer handle") };

        onav.select(&DOCS, ());
        crate::newcore::flush_sync();
        let inav = { let h = inner.borrow_mut().take(); h.expect("nested handle") };
        inav.push(&NESTED_DETAIL, ());
        crate::newcore::flush_sync();
        assert!(text_of(&mount).contains("NESTED DETAIL"));
        assert_eq!(sim.borrow().current(), "/docs/detail");

        // Leave the section. LazyDisposing drops the docs screen, which
        // tears the nested stack down and deregisters it from URL sync —
        // so nothing claims `/detail` any more.
        onav.select(&SETTINGS, ());
        crate::newcore::flush_sync();
        let t = text_of(&mount);
        assert!(t.contains("SETTINGS CONTENT"), "left the section: {t}");
        assert!(!t.contains("NESTED DETAIL"), "docs subtree disposed: {t}");

        // Back into the disposed section.
        browser_back(&sim);
        assert_eq!(
            sim.borrow().current(),
            "/docs/detail",
            "back returned to the deep URL, log: {:?}",
            sim.borrow().log
        );
        let t = text_of(&mount);
        assert!(
            t.contains("NESTED DETAIL"),
            "the rebuilt nested navigator opened the URL's screen, not its \
             configured initial: {t}"
        );
        assert!(!t.contains("DOCS INDEX"), "index not left on screen: {t}");
        stop();
    }

    /// A rebuilt nested navigator resolves the live url's QUERY too, not
    /// just its path — the `ScreenState` half of the contract, which a
    /// cold link already gets. Without it a restored section came back
    /// with its state silently reset.
    #[wasm_bindgen_test]
    fn lazy_disposing_rebuild_restores_the_screen_state_query() {
        let (mount, sim) = setup_sim("/");
        let outer: Rc<RefCell<Option<NavHandle>>> = Rc::new(RefCell::new(None));
        let inner: Rc<RefCell<Option<NavHandle>>> = Rc::new(RefCell::new(None));

        let (o, i) = (outer.clone(), inner.clone());
        start(move || {
            let i = i.clone();
            runtime_vocabulary::builders::swap_navigator(&ROOT)
                .mount_policy(runtime_vocabulary::prims::MountPolicy::LazyDisposing)
                .screen(ROOT, |_| {
                    runtime_vocabulary::text().content("HOME CONTENT").build()
                })
                .screen(SETTINGS, |_| {
                    runtime_vocabulary::text().content("SETTINGS CONTENT").build()
                })
                .screen(DOCS, move |_| {
                    let i = i.clone();
                    stack_navigator(&NESTED_INDEX)
                        .screen(NESTED_INDEX, |_| {
                            runtime_vocabulary::text().content("DOCS INDEX").build()
                        })
                        .screen(NESTED_DETAIL, |_| {
                            let q = runtime_shared::primitives::navigator::screen_query();
                            let tab = q.get("tab").unwrap_or("none").to_string();
                            runtime_vocabulary::text()
                                .content(format!("NESTED DETAIL tab={tab}"))
                                .build()
                        })
                        .layout(|| navigator_outlet().build())
                        .on_handle({
                    // The build closure is `Fn` (a hot patch re-runs the
                    // app root), so an inner `move` must take a fresh
                    // clone rather than the captured one.
                    let i = i.clone();
                    move |h| *i.borrow_mut() = Some(h)
                })
                        .build()
                })
                .layout(|| navigator_outlet().build())
                .on_handle({
                    // The build closure is `Fn` (a hot patch re-runs the
                    // app root), so an inner `move` must take a fresh
                    // clone rather than the captured one.
                    let o = o.clone();
                    move |h| *o.borrow_mut() = Some(h)
                })
                .build()
        });
        let onav = { let h = outer.borrow_mut().take(); h.expect("outer handle") };

        onav.select(&DOCS, ());
        crate::newcore::flush_sync();
        let inav = { let h = inner.borrow_mut().take(); h.expect("nested handle") };
        inav.push_with_state(&NESTED_DETAIL, (), QueryParams::new().with("tab", "notes"));
        crate::newcore::flush_sync();
        assert!(text_of(&mount).contains("NESTED DETAIL tab=notes"));
        assert_eq!(sim.borrow().current(), "/docs/detail?tab=notes");

        onav.select(&SETTINGS, ());
        crate::newcore::flush_sync();
        browser_back(&sim);

        let t = text_of(&mount);
        assert!(
            t.contains("NESTED DETAIL tab=notes"),
            "restored screen came back with its url state: {t}"
        );
        stop();
    }

    /// A navigator rebuilt mid-session must NOT re-run the cold-start
    /// history seed. The seed exists because a page load has exactly one
    /// history entry, so an app-synthesized back-stack has no browser
    /// counterpart; mid-session the browser already holds those entries,
    /// and replacing + re-pushing would split the user's current entry in
    /// two (one extra Back press to leave the screen they are on).
    #[wasm_bindgen_test]
    fn rebuilt_root_navigator_does_not_re_seed_browser_history() {
        let (mount, sim) = setup_sim("/");
        let handle: Rc<RefCell<Option<NavHandle>>> = Rc::new(RefCell::new(None));
        let fill = handle.clone();
        start(move || {
            stack_navigator(&ROOT)
                .screen(ROOT, |_| {
                    runtime_vocabulary::text().content("root-screen").build()
                })
                .screen(DETAIL, |_| {
                    runtime_vocabulary::text().content("detail-screen").build()
                })
                .layout(|| navigator_outlet().build())
                .on_handle({
                    // The build closure is `Fn` (a hot patch re-runs the
                    // app root), so an inner `move` must take a fresh
                    // clone rather than the captured one.
                    let fill = fill.clone();
                    move |h| *fill.borrow_mut() = Some(h)
                })
                .build()
        });
        let nav = { let h = handle.borrow_mut().take(); h.expect("handle") };
        nav.push(&DETAIL, ());
        crate::newcore::flush_sync();
        assert_eq!(sim.borrow().current(), "/detail");
        assert!(text_of(&mount).contains("detail-screen"));

        // Tear the whole app down and boot it again over the SAME live
        // URL — the auth-signal / shell-remount shape. The rebuilt root
        // resolves `/detail` (that is the fix), and because it did NOT
        // come from the launch slot it must claim the entry with a plain
        // replace, never replace-then-push.
        stop();
        let mount = setup_mount();
        arm_sim_history(&sim); // `stop()` cleared the port
        let pushes_before = sim.borrow().pushes();
        start(move || {
            stack_navigator(&ROOT)
                .screen(ROOT, |_| {
                    runtime_vocabulary::text().content("root-screen").build()
                })
                .screen(DETAIL, |_| {
                    runtime_vocabulary::text().content("detail-screen").build()
                })
                .layout(|| navigator_outlet().build())
                .build()
        });
        let t = text_of(&mount);
        assert!(
            t.contains("detail-screen"),
            "the remounted root resolved the live url: {t}"
        );
        assert_eq!(
            sim.borrow().pushes(),
            pushes_before,
            "a mid-session rebuild must not synthesize browser history, log: {:?}",
            sim.borrow().log
        );
        assert_eq!(sim.borrow().current(), "/detail", "url untouched by the claim");
        stop();
    }

    /// A programmatic `pop` moves the browser with `history.back()`,
    /// which the real browser applies ASYNCHRONOUSLY — `location` still
    /// names the screen being popped away from while the driver commits
    /// the pop. A navigator mounting inside the revealed screen must not
    /// be handed that path from the future it is leaving.
    #[wasm_bindgen_test]
    fn programmatic_pop_does_not_hand_the_revealed_screen_a_stale_url() {
        let (mount, _sim) = setup_sim("/");
        let handle: Rc<RefCell<Option<NavHandle>>> = Rc::new(RefCell::new(None));
        let fill = handle.clone();
        start(move || {
            stack_navigator(&ROOT)
                .screen(ROOT, |_| {
                    // A navigator nested in the INDEX screen, whose base
                    // is `/` — so the stale `/detail` would resolve
                    // against it if `current_url` answered during a pop.
                    runtime_vocabulary::builders::swap_navigator(&ROOT)
                        .screen(ROOT, |_| {
                            runtime_vocabulary::text().content("INNER HOME").build()
                        })
                        .screen(DETAIL, |_| {
                            runtime_vocabulary::text().content("INNER DETAIL").build()
                        })
                        .layout(|| navigator_outlet().build())
                        .build()
                })
                .screen(DETAIL, |_| {
                    runtime_vocabulary::text().content("outer-detail").build()
                })
                .layout(|| navigator_outlet().build())
                .on_handle({
                    // The build closure is `Fn` (a hot patch re-runs the
                    // app root), so an inner `move` must take a fresh
                    // clone rather than the captured one.
                    let fill = fill.clone();
                    move |h| *fill.borrow_mut() = Some(h)
                })
                .build()
        });
        let nav = { let h = handle.borrow_mut().take(); h.expect("handle") };
        assert!(text_of(&mount).contains("INNER HOME"));

        nav.push(&DETAIL, ());
        crate::newcore::flush_sync();
        assert!(text_of(&mount).contains("outer-detail"));

        // `pop` calls history_back() at DISPATCH time and commits on the
        // flush; the fake, like the browser, has not delivered the
        // popstate yet.
        nav.pop();
        crate::newcore::flush_sync();
        let t = text_of(&mount);
        assert!(
            t.contains("INNER HOME"),
            "the revealed screen's navigator opened its own initial, not the \
             url being popped away from: {t}"
        );
        assert!(!t.contains("INNER DETAIL"), "no stale-url resolution: {t}");
        stop();
    }

    /// A nested navigator whose configured initial is a NON-index route
    /// keeps that initial when the address bar stops at its bare base —
    /// and still follows a platform pop to that base afterwards.
    ///
    /// Both halves matter to the live-URL source. The first is its
    /// boundary: `/docs` names nothing below the swap's base, so the URL
    /// has no opinion and `initial` stands. Drop the gate and the swap
    /// silently flips to its `""` route the moment the parent pushes
    /// `/docs`, because an empty relative path matches `""` — a change
    /// to every nested navigator with a non-index initial, which is not
    /// what deep-URL restoration is for. The second half pins the
    /// reconciler side of the §5 report: the swap owns `/docs/tab` (its
    /// initial composed onto its base) while the address bar only ever
    /// said `/docs`, so a pop to `/docs` IS a change to its slice and it
    /// re-selects the index — an initial-route slice reconciles exactly
    /// like a pressed-route one.
    #[wasm_bindgen_test]
    fn nested_swap_on_a_non_index_initial_route_keeps_its_initial_at_the_bare_base() {
        let (mount, sim) = setup_sim("/");
        let handle: Rc<RefCell<Option<NavHandle>>> = Rc::new(RefCell::new(None));
        let fill = handle.clone();
        start(move || {
            stack_navigator(&ROOT)
                .screen(ROOT, |_| {
                    runtime_vocabulary::text().content("LIST").build()
                })
                .screen(DOCS, |_| {
                    // Nested swap, base `/docs`, INITIAL is the non-index
                    // `/tab` route.
                    runtime_vocabulary::builders::swap_navigator(&TAB)
                        .screen(NESTED_INDEX, |_| {
                            runtime_vocabulary::text().content("ITEM INDEX").build()
                        })
                        .screen(TAB, |_| {
                            runtime_vocabulary::text().content("ITEM TAB").build()
                        })
                        .layout(|| navigator_outlet().build())
                        .build()
                })
                .layout(|| navigator_outlet().build())
                .on_handle({
                    // The build closure is `Fn` (a hot patch re-runs the
                    // app root), so an inner `move` must take a fresh
                    // clone rather than the captured one.
                    let fill = fill.clone();
                    move |h| *fill.borrow_mut() = Some(h)
                })
                .build()
        });
        let nav = { let h = handle.borrow_mut().take(); h.expect("handle") };

        nav.push(&DOCS, ());
        crate::newcore::flush_sync();
        assert!(text_of(&mount).contains("ITEM TAB"), "mounted on its initial route");
        assert_eq!(
            sim.borrow().current(),
            "/docs",
            "a nested navigator's initial mount writes no history of its own"
        );

        // The platform URL moves to the parent slice. The swap's slice
        // (`/docs/tab`) changed, so it reconciles to the index.
        handle_popstate("/docs");
        crate::newcore::flush_sync();
        let t = text_of(&mount);
        assert!(t.contains("ITEM INDEX"), "swap followed the pop to its index: {t}");
        assert!(!t.contains("ITEM TAB"), "initial-route screen released: {t}");
        stop();
    }

    // -----------------------------------------------------------------
    // In-page anchors (#3864): the address bar keeps `path#name`.
    // -----------------------------------------------------------------

    /// Regression: the cold-start claim replaced the boot entry with the
    /// bare path ("clears a stray hash"), so a shared `/#team` link lost
    /// its fragment as the app booted. It names the anchor the page opens
    /// at now, and stays.
    #[wasm_bindgen_test]
    fn regression_anchor_cold_load_keeps_the_fragment() {
        // The page is one thread: no armed anchor from a neighbour.
        runtime_vocabulary::handlers::reset_nav_anchors_for_tests();
        let (_mount, sim) = setup_sim("/#team");
        let _nav = boot_swap_app();
        assert_eq!(sim.borrow().current(), "/#team", "log: {:?}", sim.borrow().log);
        stop();
    }

    /// A navigation to another screen's anchor pushes `path#name`.
    #[wasm_bindgen_test]
    fn anchor_navigate_pushes_the_path_with_its_fragment() {
        // The page is one thread: no armed anchor from a neighbour.
        runtime_vocabulary::handlers::reset_nav_anchors_for_tests();
        let (mount, sim) = setup_sim("/");
        let _nav = boot_swap_app();
        assert!(runtime_vocabulary::handlers::navigate("/settings#team"));
        crate::newcore::flush_sync();
        assert!(text_of(&mount).contains("SETTINGS CONTENT"));
        assert!(sim.borrow().log.contains(&"push:/settings#team".to_string()), "log: {:?}", sim.borrow().log);
        assert_eq!(sim.borrow().current(), "/settings#team");
        stop();
    }

    /// The screen already showing: no history entry (the navigators'
    /// programmatic pops count on their own record), the fragment goes on
    /// the current one.
    #[wasm_bindgen_test]
    fn anchor_on_the_showing_screen_replaces_in_place() {
        // The page is one thread: no armed anchor from a neighbour.
        runtime_vocabulary::handlers::reset_nav_anchors_for_tests();
        let (_mount, sim) = setup_sim("/");
        let _nav = boot_swap_app();
        let pushes = sim.borrow().pushes();
        assert!(runtime_vocabulary::handlers::navigate("/#team"));
        crate::newcore::flush_sync();
        assert_eq!(sim.borrow().pushes(), pushes, "log: {:?}", sim.borrow().log);
        assert_eq!(sim.borrow().current(), "/#team");
        stop();
    }
}
