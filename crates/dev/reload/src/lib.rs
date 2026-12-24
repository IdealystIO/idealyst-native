//! Watch + rebuild loop for `idealyst dev` reload mode.
//!
//! On a source change under the project's `src/` (or its `Cargo.toml`):
//!
//! 1. Delegate to [`build_web::build`], which builds the app crate for
//!    `wasm32-unknown-unknown`, packages the bundle (web glue, and
//!    `wasm-bindgen` only for hybrid apps), and stages the resulting
//!    `pkg/`.
//! 2. Bump a shared generation counter on success and notify waiters.
//!
//! That counter is the contract with `dev-http`: every connected
//! browser holds an SSE connection to the static server and reloads
//! itself when the value advances. Failed builds leave the counter
//! alone — the page keeps running the last good wasm until the user
//! fixes the error.
//!
//! runtime-server mode reuses this path with `user_features =
//! vec!["dev-hot-reload"]`, enabled on the user crate, so the resulting
//! wasm connects to the host's WebSocket instead of rendering the local
//! `app()` tree.

/// The overlay's build-time half, re-exported.
///
/// It lives in `dev-overlay` because the runtime-server host needs the
/// same decision and has no business pulling this crate's bundler in to
/// get it. Re-exported here so the watcher's callers keep one import.
pub use dev_overlay::archive as overlay;
pub use dev_overlay::decide as overlay_decide;
/// The server's in-place patch decision (the CLI's `server_hot`).
pub use dev_overlay::native;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use anyhow::{Context, Result};
use build_ios::FrameworkSource;
use dev_events::watch::{new_watcher as new_debouncer, RecursiveMode};

/// notify-debouncer-mini's own window: writes this close together (an
/// editor's write-then-rename, `sed -i`) arrive as ONE batch. The work for
/// a save starts the moment its batch arrives — see [`run_save`].
const DEBOUNCE_MS: u64 = 50;

/// How long a burst of saves may keep superseding the work in flight.
///
/// The tree does not change one batch at a time: format-on-save writes a
/// file twice, a multi-file refactor or a second agent writes several, a
/// `git checkout` rewrites dozens — a *sequence* of batches spread over
/// hundreds of milliseconds to seconds. A build per batch never drains
/// (a build is slower than the burst), and a quiet window before every
/// build costs about half of a small app's save-to-screen time (~475 ms
/// of ~630 ms).
///
/// So the work starts at once, and a batch that arrives while it runs
/// supersedes it ([`run_save`]): the work is abandoned (a hot patch's
/// replays are killed) and restarted on everything changed since, so a
/// burst still ends in one applied result from the final contents.
///
/// Only within this long of the burst's FIRST batch, though. Without a
/// ceiling, an agent editing steadily for a minute would restart the
/// work for a minute and never apply anything — the same "never see my
/// change" symptom by the opposite mechanism. Past it, the work in
/// flight is applied, and what arrived meanwhile is the next save.
const MAX_COALESCE_MS: u64 = 3_000;

/// Shared "the build just changed" signal between the watcher and any
/// consumers (the SSE endpoint in `dev-http`, the server-bin respawn
/// loop in the CLI). `gen` is the canonical "which build is live"
/// counter; the condvar lets blocking consumers wake immediately on
/// rebuild instead of polling.
///
/// Construct once per dev session; clone the `Arc` to share. The
/// How many decided patches the signal keeps for listeners that
/// reconnect. A page that fell further behind than this has missed
/// enough that reloading is the honest answer.
///
/// Sized for the build-state events that share the channel (see
/// [`PageSink`]): cargo progress is throttled to ten a second, so a
/// listener would have to stall for most of a minute to lose a patch.
const MAX_BUFFERED_PATCHES: usize = 512;

/// type is intentionally lock-light on the read side (atomic load),
/// with the mutex/condvar pair carrying only the wake notification.
#[derive(Default)]
pub struct ReloadSignal {
    gen: AtomicU64,
    notify: (Mutex<()>, Condvar),
    /// Overlay patches decided since the process started, newest last,
    /// each with the sequence number a listener resumes from.
    ///
    /// A separate counter from `gen` because the two mean opposite
    /// things to a page: a generation bump says "the bundle moved,
    /// reload", a patch says "the bundle is fine, apply this". Folding
    /// them into one number would make every patch a reload, which is
    /// the cost the patch exists to avoid.
    ///
    /// Bounded: a long session must not grow a list nobody will read,
    /// and a listener that fell far enough behind to miss entries is a
    /// listener that should reload anyway.
    patches: Mutex<Vec<PushedPatch>>,
    patch_seq: AtomicU64,
    /// The overlay and hot patches the bundle on disk does NOT contain:
    /// every one pushed since the current base was staged, with each hot
    /// patch replacing the one before it (see [`Self::connect_snapshot`]).
    /// Guarded by the `patches` lock's ordering: written only under it.
    ///
    /// Separate from `patches` because that buffer is bounded and shared
    /// with the build-state events, which a single replay's progress
    /// fills by the hundred — the one patch a reloading page needs would
    /// be drained out of it within a few saves.
    since_base: Mutex<Vec<PushedPatch>>,
    /// Names this dev session to its pages (see [`Self::session`]).
    session: SessionId,
    /// Where a page's acks are reported ([`Self::page_ack`]). Unset, an
    /// ack is parsed and dropped: the page's behaviour does not depend on
    /// anyone listening.
    acks: Mutex<Option<dev_events::Reporter>>,
    /// The watcher's inbox, once a watch loop is running on this signal:
    /// how [`Self::request_rebuild`] reaches it.
    rebuild: Mutex<Option<mpsc::Sender<WatchMsg>>>,
    /// The page's view of the session, for a page that connects mid-way
    /// (see [`Self::dev_state_snapshot`]). Updated under the `patches`
    /// lock, together with the sequence, so a snapshot and the patches
    /// after it never overlap or leave a gap.
    dev_state: Mutex<dev_events::snapshot::SessionState>,
    /// The session's full event stream, served at `dev_http`'s
    /// `/__idealyst/events` by whichever server holds this signal.
    events: Mutex<Option<Arc<dev_events::broadcast::Broadcast>>>,
    /// Serializes generation bumps ([`Self::bump_after`]) and the release
    /// of the last reload hold. Separate from `notify`: the callback emits
    /// events, and a page sink's push takes `notify` itself.
    bumping: Mutex<()>,
    /// Outstanding reload holds ([`Self::hold_reloads`]), and the
    /// generation a bump made while one was outstanding — published when
    /// the last hold is released.
    held: Mutex<Held>,
    /// Overlay saves the page may still refuse, and what carries them if
    /// it does. See [`escalate`].
    escalation: Mutex<escalate::Escalation>,
}

#[derive(Default)]
struct Held {
    count: usize,
    pending: Option<u64>,
}

/// Keeps a [`ReloadSignal`]'s generation where it is until dropped: a
/// rebuild that finishes meanwhile is reported, but pages are told to
/// reload only when the last hold goes. See [`ReloadSignal::hold_reloads`].
#[must_use = "the hold is released when this is dropped"]
pub struct ReloadHold {
    signal: Arc<ReloadSignal>,
}

impl Drop for ReloadHold {
    fn drop(&mut self) {
        self.signal.release_hold();
    }
}

/// What reaches the watch loop: a batch of file events, or a request to
/// rebuild regardless of what changed.
enum WatchMsg {
    Fs(
        std::result::Result<
            Vec<notify_debouncer_mini::DebouncedEvent>,
            notify_debouncer_mini::notify::Error,
        >,
    ),
    /// A rebuild request: build now. Numbered when it came through the
    /// session's request counter ([`dev_events::DevEvent::RebuildRequested`]),
    /// and then reported taken by the work that applies it.
    Rebuild(Option<u64>),
    /// Files that changed while no session ran, handed to a resumed
    /// session's loop as a save (see `resume`).
    Paths(Vec<PathBuf>),
    /// Rebuild request `n`, applied by the saves it released from a
    /// `--no-watch` queue (see [`release`]): the batch answers the request
    /// and is decided like any save.
    Request(u64),
    /// Check `n` of the bundle ([`ReloadSignal::request_check`]): run between
    /// saves, and never a save itself. See [`Deferred`].
    Check(u64),
    /// Work a [`WatchControl`] queued to run between saves.
    Job(QueuedJob),
}

/// Work for a watcher's own thread, between saves
/// ([`WatchControl::run_between_saves`]). An `Arc` because the batch that
/// drains it may be handed to several attempts at a save.
pub type QueuedJob = Arc<dyn Fn() + Send + Sync>;

/// The checks and jobs a watch loop took out of its inbox, to run once the
/// save in flight is over.
///
/// They come through the inbox for the queue's ordering guarantee: nothing
/// else in the loop runs at the same time, so a check's cargo cannot race a
/// rebuild for the target dir or rewrite the rlibs under a patch's replay.
/// [`run_save`] drains the inbox into a save's batches, so they are collected
/// from there as well as from the message that woke the loop. An attempt's
/// batches are the union of the burst's, which is why noting one twice is
/// harmless.
#[derive(Default)]
struct Deferred {
    checks: BTreeSet<u64>,
    jobs: Vec<QueuedJob>,
}

impl Deferred {
    fn note(&mut self, batch: &[WatchMsg]) {
        for msg in batch {
            match msg {
                WatchMsg::Check(n) => {
                    self.checks.insert(*n);
                }
                WatchMsg::Job(job) if !self.jobs.iter().any(|j| Arc::ptr_eq(j, job)) => {
                    self.jobs.push(job.clone());
                }
                _ => {}
            }
        }
    }
}

/// Whether `batch` holds nothing a save's decision looks at: no attempt is
/// made for it, as it would otherwise start with nothing to do.
fn only_deferred(batch: &[WatchMsg]) -> bool {
    batch.iter().all(|m| matches!(m, WatchMsg::Check(_) | WatchMsg::Job(_)))
}

/// The numbered rebuild requests in `batch`, each once, in order.
fn request_ids(batch: &[WatchMsg]) -> Vec<u64> {
    let mut ids: Vec<u64> = batch
        .iter()
        .filter_map(|m| match m {
            WatchMsg::Rebuild(Some(n)) | WatchMsg::Request(n) => Some(*n),
            _ => None,
        })
        .collect();
    ids.sort_unstable();
    ids.dedup();
    ids
}

/// Report that `target` took rebuild requests `ids` into the work it is
/// starting. Sent before that work's first event, and again by each
/// restart of superseded work.
fn report_taken(reporter: &dev_events::Reporter, target: &str, ids: &[u64]) {
    for &request in ids {
        reporter.emit(dev_events::DevEvent::RebuildTaken { target: target.into(), request });
    }
}

/// What a page should do with a pushed patch.
///
/// The distinction is the page's, not this crate's: an overlay patch is
/// new DATA for a `ui!` site and the page applies it to what is already
/// mounted; a hot patch is new CODE and the page has to load a module and
/// rebuild the tree against it. They share one ordered channel because a
/// save can produce both and the order they were decided in is the order
/// they must arrive in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PatchKind {
    Overlay,
    Hot,
    /// Not a patch: a build-state event for the page's status overlay
    /// ([`PageSink`]). It rides the same ordered channel so the page sees
    /// "patched" after the patch itself, never before.
    DevState,
}

impl PatchKind {
    /// The SSE event name the page listens on, so it can route a payload
    /// without parsing it first.
    pub fn sse_event(self) -> &'static str {
        match self {
            PatchKind::Overlay => "patch",
            PatchKind::Hot => "hot-patch",
            PatchKind::DevState => "dev-state",
        }
    }
}

/// What [`ReloadSignal::connect_snapshot`] hands a page that connects.
#[derive(Debug, Clone, Default)]
pub struct ConnectSnapshot {
    /// The session's build state, as `dev-state` event payloads.
    pub state: Vec<String>,
    /// The patches the bundle on disk is missing, oldest first.
    pub replay: Vec<PushedPatch>,
    /// The patch sequence the snapshot brings a listener up to.
    pub seq: u64,
}

/// One pushed patch, with the sequence number a listener catches up by.
#[derive(Debug, Clone)]
pub struct PushedPatch {
    pub seq: u64,
    pub kind: PatchKind,
    pub json: String,
}

mod escalate;
mod resume;

/// A name for one dev session, unique across sessions of a project: the
/// generation counter restarts at 1 every session, so it cannot tell a
/// page that its stream now belongs to a session that built a different
/// bundle.
#[derive(Debug)]
struct SessionId(String);

impl Default for SessionId {
    fn default() -> Self {
        static COUNT: AtomicU64 = AtomicU64::new(0);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        Self(format!(
            "{:x}-{:x}-{:x}",
            nanos,
            std::process::id(),
            COUNT.fetch_add(1, Ordering::Relaxed)
        ))
    }
}

impl ReloadSignal {
    /// This session's name, as the reload stream stamps it on what it
    /// sends (`id: <session>:<seq>`). A page whose stream reconnects to a
    /// DIFFERENT session — the dev session was restarted — reloads: the
    /// bundle it runs may not be the one the new session built, and the
    /// new session's patches pair with that one's table. Contains no `:`.
    pub fn session(&self) -> &str {
        &self.session.0
    }

    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Report pages' acks ([`Self::page_ack`]) through `reporter`.
    pub fn report_acks_to(&self, reporter: dev_events::Reporter) {
        *self.acks.lock().unwrap() = Some(reporter);
    }

    /// A page reported what it did with something this signal pushed —
    /// the body of a POST to `dev_http::ACK_URL`, a JSON
    /// [`dev_events::PageAck`]. Returns whether the body parsed; one that
    /// did not is dropped (a page built by another version of the
    /// framework may say things this one does not know).
    pub fn page_ack(&self, body: &str) -> bool {
        let Ok(ack) = serde_json::from_str::<dev_events::PageAck>(body) else {
            return false;
        };
        // An overlay edit the page could not show is never left waiting
        // for a render: the save goes to the tier that can show it.
        if let dev_events::PageAck::Overlay { refused: Some(refused), .. } = &ack {
            self.escalate_refused(*refused);
        }
        let dropped = matches!(&ack, dev_events::PageAck::Failed { what, .. } if what == "hot_patch")
            && self.drop_replayed_hot_patch();
        if let Some(r) = self.acks.lock().unwrap().as_ref() {
            r.emit(dev_events::DevEvent::PageAck { target: "web".into(), ack });
            if dropped {
                r.log(
                    "dev-reload",
                    "the page could not run the hot patch: no page is replayed it again, and the \
                     session rebuilds so the source reaches the page",
                );
            }
        }
        if dropped {
            self.request_rebuild();
        }
        true
    }

    /// A page failed to load or run the hot patch the session replays to
    /// every page that loads the base. Every reload would be replayed the
    /// same patch and fail the same way — before its first mount, that is
    /// a blank page for as long as the session runs, and for the next
    /// session too, which resumes the replay. So the patch leaves the
    /// replay, and the caller rebuilds: a new base carries the source the
    /// patch did. Returns whether there was a hot patch to drop, so one
    /// failure asks for one rebuild however many pages report it.
    fn drop_replayed_hot_patch(&self) -> bool {
        let _patches = self.patches.lock().unwrap();
        let mut since = self.since_base.lock().unwrap();
        let before = since.len();
        since.retain(|p| p.kind != PatchKind::Hot);
        since.len() != before
    }

    /// Ask the watch loop running on this signal to rebuild now, as if a
    /// save had needed it. Returns `false` when no watch loop is running
    /// (a `--no-build` session, or before the initial build finished).
    pub fn request_rebuild(&self) -> bool {
        self.send_rebuild(None)
    }

    /// [`Self::request_rebuild`], for session request `request`
    /// ([`dev_events::DevEvent::RebuildRequested`]): the work that applies
    /// it reports [`dev_events::DevEvent::RebuildTaken`].
    pub fn request_rebuild_numbered(&self, request: u64) -> bool {
        self.send_rebuild(Some(request))
    }

    fn send_rebuild(&self, request: Option<u64>) -> bool {
        match self.rebuild.lock().unwrap().as_ref() {
            Some(tx) => tx.send(WatchMsg::Rebuild(request)).is_ok(),
            None => false,
        }
    }

    /// Queue check `request` of the bundle: the session's cargo build of what
    /// is on disk, in the session's target dir, and nothing after it (see
    /// [`run_web_check`]). Its result is reported as
    /// [`dev_events::DevEvent::CheckFinished`]. `false` when no watch loop is
    /// running on this signal.
    pub fn request_check(&self, request: u64) -> bool {
        match self.rebuild.lock().unwrap().as_ref() {
            Some(tx) => tx.send(WatchMsg::Check(request)).is_ok(),
            None => false,
        }
    }

    /// Current generation. `0` until the first successful build, then
    /// monotonically increasing.
    pub fn current(&self) -> u64 {
        self.gen.load(Ordering::Acquire)
    }

    /// Set the generation to a specific value and wake waiters. Used
    /// by the initial-build path which sets `1` rather than
    /// fetch-add-from-zero (callers shouldn't see a transient `0` in
    /// the middle of `start_with`).
    fn set(&self, value: u64) {
        self.gen.store(value, Ordering::Release);
        let _g = self.notify.0.lock().unwrap();
        self.notify.1.notify_all();
    }

    /// Increment and wake waiters. Returns the new generation.
    /// `pub` so external producers (manual-reload triggers, tests)
    /// can drive the signal; the watcher loop is just the most
    /// common caller, not the only one.
    pub fn bump(&self) -> u64 {
        self.bump_after(|_| {})
    }

    /// [`Self::bump`], calling `before(new_gen)` first — before any
    /// listener can see the new generation. The watcher reports the
    /// rebuild through it, so a page's `reloading` ack (which it sends
    /// the moment it sees the generation move) can never precede the
    /// report of the build that moved it. Bumpers are serialized, so the
    /// generation `before` is told is the one that is published.
    ///
    /// While a reload hold is outstanding ([`Self::hold_reloads`]) the new
    /// generation is reported to `before` but not published: it is
    /// published when the last hold is released, and bumps made meanwhile
    /// fold into that one.
    pub fn bump_after(&self, before: impl FnOnce(u64)) -> u64 {
        // A rebuild compiled every save, including any the overlay could
        // not show.
        self.escalation_settled();
        let _serial = self.bumping.lock().unwrap();
        let new = {
            let held = self.held.lock().unwrap();
            held.pending.unwrap_or_else(|| self.gen.load(Ordering::Acquire)) + 1
        };
        // Not under `held`: `before` emits events, and a sink may be slow.
        // A hold taken meanwhile is still honoured below; a release waits
        // on `bumping`, which this holds.
        before(new);
        let mut held = self.held.lock().unwrap();
        if held.count > 0 {
            held.pending = Some(new);
            return new;
        }
        drop(held);
        self.publish(new);
        new
    }

    fn publish(&self, gen: u64) {
        self.gen.store(gen, Ordering::Release);
        let _g = self.notify.0.lock().unwrap();
        self.notify.1.notify_all();
    }

    /// Hold pages' reloads until the returned guard is dropped.
    ///
    /// The full-stack dev loop's reason to exist: its page is served by
    /// the project's own server. When one save rebuilds both the bundle
    /// and the server (an edit to a crate both depend on), the bundle is
    /// usually done first, and a page told to reload right then reloads
    /// onto the OLD server — which the loop kills moments later to start
    /// the new one, so the page either loads against a server that no
    /// longer matches it or hits a closed port mid-restart. The server's
    /// build takes a hold when it starts and the loop drops it once the
    /// restarted server accepts connections: the page reloads once, after
    /// both halves are ready. A rebuild that finished meanwhile is still
    /// reported (its row says so); only the reload waits.
    pub fn hold_reloads(self: &Arc<Self>) -> ReloadHold {
        self.held.lock().unwrap().count += 1;
        ReloadHold { signal: self.clone() }
    }

    /// Whether a reload hold is outstanding.
    pub fn reloads_held(&self) -> bool {
        self.held.lock().unwrap().count > 0
    }

    fn release_hold(&self) {
        let _serial = self.bumping.lock().unwrap();
        let mut held = self.held.lock().unwrap();
        held.count = held.count.saturating_sub(1);
        if held.count > 0 {
            return;
        }
        if let Some(gen) = held.pending.take() {
            drop(held);
            self.publish(gen);
        }
    }

    /// The patch sequence a listener has caught up to.
    pub fn patch_seq(&self) -> u64 {
        self.patch_seq.load(Ordering::Acquire)
    }

    /// Record a decided overlay patch and wake listeners.
    ///
    /// `json` is whatever the delivery side agreed on; this type does
    /// not parse it. Keeping the payload opaque is what lets the
    /// protocol between the watcher and the page change without this
    /// crate's public surface moving.
    pub fn push_patch(&self, json: String) -> u64 {
        self.escalation_pushed();
        self.push(PatchKind::Overlay, json)
    }

    /// Record a decided HOT patch — new code rather than new data — and
    /// wake listeners.
    ///
    /// A separate kind rather than a separate channel, because the two
    /// are ordered against each other: a save that changed both a
    /// literal and a body must reach the page in the order the dev loop
    /// decided them, and two channels cannot promise that. They travel
    /// as differently-named SSE events so the page routes each to the
    /// right applier without parsing the payload first.
    pub fn push_hot_patch(&self, json: String) -> u64 {
        self.escalation_settled();
        self.push(PatchKind::Hot, json)
    }

    /// Record a build-state event for the page ([`PageSink`]) and wake
    /// listeners.
    pub fn push_dev_state(&self, envelope: &dev_events::Envelope) -> u64 {
        let Ok(json) = serde_json::to_string(envelope) else { return self.patch_seq() };
        self.push_with(PatchKind::DevState, json, Some(envelope))
    }

    /// The page's view of the session as build-state events (JSON), and
    /// the patch sequence they bring a listener up to. Taken under one
    /// lock with [`Self::push`], so a listener that starts from this
    /// sequence sees every later event exactly once.
    pub fn dev_state_snapshot(&self) -> (Vec<String>, u64) {
        let _patches = self.patches.lock().unwrap();
        let events = self
            .dev_state
            .lock()
            .unwrap()
            .snapshot()
            .iter()
            .filter_map(|e| serde_json::to_string(e).ok())
            .collect();
        (events, self.patch_seq.load(Ordering::Acquire))
    }

    /// What a page connecting now needs, taken under one lock: the
    /// build-state events, the patches its bundle is missing, and the
    /// sequence the live stream resumes from.
    ///
    /// The bundle a page loads is the BASE: the last one cargo built.
    /// Overlay and hot patches never rebuild it, so a page that loads
    /// after one — a browser refresh, a second tab, the page of the next
    /// dev session — would run code the source no longer describes while
    /// the session reports the edit as applied. `replay` is what makes it
    /// current: every overlay patch since the base was staged, in order,
    /// and the NEWEST hot patch only. A hot patch re-emits every crate
    /// patched since the last rebuild (`WasmPatchBuilder::build_crates`),
    /// so the newest one carries all the code of the ones before it —
    /// and the builder deletes their modules from disk, so they could not
    /// be fetched anyway.
    pub fn connect_snapshot(&self) -> ConnectSnapshot {
        let _patches = self.patches.lock().unwrap();
        let state = self
            .dev_state
            .lock()
            .unwrap()
            .snapshot()
            .iter()
            .filter_map(|e| serde_json::to_string(e).ok())
            .collect();
        ConnectSnapshot {
            state,
            replay: self.since_base.lock().unwrap().clone(),
            seq: self.patch_seq.load(Ordering::Acquire),
        }
    }

    /// [`Self::connect_snapshot`]'s replay alone: what the resume state
    /// records.
    pub(crate) fn replay_since_base(&self) -> Vec<PushedPatch> {
        let _patches = self.patches.lock().unwrap();
        self.since_base.lock().unwrap().clone()
    }

    /// Re-push the patches a resumed base needs (`resume`), in order, so a
    /// page loading it is replayed them like any page loading a patched
    /// base. Under this session's sequence numbers and id.
    pub(crate) fn restore_replay(&self, patches: impl IntoIterator<Item = (PatchKind, String)>) {
        for (kind, json) in patches {
            self.push(kind, json);
        }
    }

    /// A new base is on disk: the patches pushed so far are in it (or were
    /// built against the one it replaced), and a page loading it must not
    /// be handed them again. Called by the watcher whenever a build
    /// changed the served module, before the generation moves.
    pub fn base_replaced(&self) {
        let _patches = self.patches.lock().unwrap();
        self.since_base.lock().unwrap().clear();
    }

    /// Serve `events` — the session's whole event stream — from the
    /// servers holding this signal (`dev_http`'s `/__idealyst/events`).
    pub fn serve_events(&self, events: Arc<dev_events::broadcast::Broadcast>) {
        *self.events.lock().unwrap() = Some(events);
    }

    /// The event stream set by [`Self::serve_events`], if any.
    pub fn events(&self) -> Option<Arc<dev_events::broadcast::Broadcast>> {
        self.events.lock().unwrap().clone()
    }

    fn push(&self, kind: PatchKind, json: String) -> u64 {
        self.push_with(kind, json, None)
    }

    fn push_with(
        &self,
        kind: PatchKind,
        json: String,
        state: Option<&dev_events::Envelope>,
    ) -> u64 {
        let seq = {
            let mut patches = self.patches.lock().unwrap();
            // Numbered under the lock, so the order of the sequence is the
            // order of the buffer — and a snapshot taken under the same
            // lock sees a sequence that matches its state.
            let seq = self.patch_seq.load(Ordering::Acquire) + 1;
            let pushed = PushedPatch { seq, kind, json };
            match kind {
                PatchKind::DevState => {}
                PatchKind::Overlay => self.since_base.lock().unwrap().push(pushed.clone()),
                // The newest hot patch carries every earlier one's code
                // (see `connect_snapshot`), so it takes their place.
                PatchKind::Hot => {
                    let mut since = self.since_base.lock().unwrap();
                    since.retain(|p| p.kind != PatchKind::Hot);
                    since.push(pushed.clone());
                }
            }
            patches.push(pushed);
            let len = patches.len();
            if len > MAX_BUFFERED_PATCHES {
                patches.drain(..len - MAX_BUFFERED_PATCHES);
            }
            if let Some(envelope) = state {
                self.dev_state.lock().unwrap().apply(envelope);
            }
            self.patch_seq.store(seq, Ordering::Release);
            seq
        };
        let _g = self.notify.0.lock().unwrap();
        self.notify.1.notify_all();
        seq
    }

    /// Patches newer than `seen`, oldest first.
    ///
    /// A listener whose `seen` predates the buffer gets what is left,
    /// not an error: the page it belongs to is about to be told to
    /// reload anyway, and refusing to send the recent ones would make a
    /// reconnect worse than useless.
    pub fn patches_since(&self, seen: u64) -> Vec<PushedPatch> {
        self.patches
            .lock()
            .unwrap()
            .iter()
            .filter(|p| p.seq > seen)
            .cloned()
            .collect()
    }

    /// Block until `current() > seen`, or until `timeout` elapses.
    /// Returns the current generation (which equals `seen` on timeout
    /// with no intervening bump). The mutex protects the condvar
    /// only — the actual state is the atomic counter.
    pub fn wait_past(&self, seen: u64, timeout: Duration) -> u64 {
        self.wait_past_either(seen, u64::MAX, timeout).0
    }

    /// Block until either the generation passes `seen_gen` or the patch
    /// sequence passes `seen_patch`. Returns both current values.
    ///
    /// One wait for two events, because the SSE writer has one thread
    /// per listener and waiting on them separately would need two.
    pub fn wait_past_either(
        &self,
        seen_gen: u64,
        seen_patch: u64,
        timeout: Duration,
    ) -> (u64, u64) {
        let mut g = self.notify.0.lock().unwrap();
        loop {
            let (cur, patch) = (
                self.gen.load(Ordering::Acquire),
                self.patch_seq.load(Ordering::Acquire),
            );
            if cur > seen_gen || patch > seen_patch {
                return (cur, patch);
            }
            let (gn, res) = self.notify.1.wait_timeout(g, timeout).unwrap();
            g = gn;
            if res.timed_out() {
                return (
                    self.gen.load(Ordering::Acquire),
                    self.patch_seq.load(Ordering::Acquire),
                );
            }
        }
    }
}

/// Delivers the session's build state to connected pages, as `dev-state`
/// events on the reload channel: the feed for the in-page status overlay
/// `dev_http` injects.
///
/// A [`dev_events::Sink`] like any other. It forwards the page projection
/// ([`dev_events::page::wants`]) of what the reporter emits, with cargo
/// progress throttled to [`PAGE_PROGRESS_INTERVAL`] — a cold build
/// compiles hundreds of crates, and a page needs a moving bar, not every
/// step of it.
pub struct PageSink {
    signal: Arc<ReloadSignal>,
    last_progress: Mutex<Option<std::time::Instant>>,
}

/// The fastest a page's progress bar is updated.
pub const PAGE_PROGRESS_INTERVAL: Duration = Duration::from_millis(100);

impl PageSink {
    pub fn new(signal: Arc<ReloadSignal>) -> Self {
        Self { signal, last_progress: Mutex::new(None) }
    }
}

impl dev_events::Sink for PageSink {
    fn emit(&self, envelope: &dev_events::Envelope) {
        if !dev_events::page::wants(&envelope.event) {
            return;
        }
        if let dev_events::DevEvent::CargoProgress { compiled, total, .. } = &envelope.event {
            let done = total.is_some_and(|t| *compiled >= t);
            let mut last = self.last_progress.lock().unwrap();
            let now = std::time::Instant::now();
            if !done && last.is_some_and(|t| now.duration_since(t) < PAGE_PROGRESS_INTERVAL) {
                return;
            }
            *last = Some(now);
        }
        self.signal.push_dev_state(envelope);
    }
}

/// What a watcher callback produced. Returned by the `on_change`
/// closures [`start_watch`] drives.
///
/// The distinction exists because a successful rebuild is NOT the same
/// event as a changed artifact. The full-stack server watcher rebuilds
/// on every save in the app crate's closure — including UI-only edits,
/// which for the in-crate shape live in the same package as the server
/// bin — but cargo relinks the binary only when something it actually
/// depends on moved. Bumping the generation regardless is what made a
/// pure UI edit kill and rebind the server port for no reason.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rebuilt {
    /// The artifact actually changed — bump the generation so browsers
    /// reload / the CLI restarts the server.
    Changed,
    /// The callback succeeded but produced an identical artifact. Do
    /// NOT bump: nothing downstream needs to react.
    Unchanged,
}

/// Options for each rebuild. `source` is required because the
/// generated wrapper Cargo.toml needs to know whether to pull
/// framework crates by workspace path or by git rev (the CLI's
/// `framework_source::resolve` produces this for both web and
/// native paths).
#[derive(Clone, Debug)]
pub struct BuildOptions {
    /// Framework-source resolution result. Passed through to
    /// [`build_web::BuildOptions`] verbatim.
    pub source: FrameworkSource,
    /// Cargo features to enable on the user crate. runtime-server mode passes
    /// `["dev-hot-reload"]` so the user crate compiles its
    /// hot-reload integration. Empty == default features.
    pub features: Vec<String>,
    /// When `Some(dir)`, stage the **full** static bundle (index.html +
    /// `pkg/` + fonts/icons) into `dir` each rebuild instead of only
    /// copying `pkg/` into the project root. The full-stack dev path
    /// uses this so a standalone server (which serves a complete
    /// `dist/web` over `ServeDir`) gets a refreshed bundle on every save.
    /// `None` keeps the default pkg-into-project behavior that the
    /// `dev-http` static server and in-crate full-stack server rely on.
    pub bundle_out_dir: Option<PathBuf>,
    /// Robot relay URL to advertise from the STAGED `index.html`
    /// ([`build_web::BuildOptions::robot_relay_url`]). Only the
    /// full-stack path sets it: its server hands out the staged file
    /// directly, so a rebuild that restages `index.html` would drop a
    /// serve-time injection. `None` everywhere else.
    pub robot_relay_url: Option<String>,
    /// A `<script>` to splice into the staged `index.html` head —
    /// the full-stack shape's livereload + overlay `EventSource`. See
    /// [`build_web::BuildOptions::head_script`].
    pub head_script: Option<String>,
    /// [`build_web::BuildOptions::runtime_server_url`]. `Some` only in
    /// wire mode on a full-stack project, where the bundle is built
    /// once and the browser is a thin client.
    pub runtime_server_url: Option<String>,
    /// [`build_web::BuildOptions::hot_patch`] — build a base module a
    /// subsecond patch can link against. Dev-only; set by the `--local`
    /// web loop when the hot-patch tier is armed.
    pub hot_patch: bool,
    /// Take ADDITIVE hot patches (`idealyst dev --experimental-build` or
    /// `--experimental-web-additive`):
    /// a save whose shape moved only by new items is patched, verified
    /// after its replay (`build_web::hotpatch_additive`), instead of
    /// rebuilt (`dev_overlay::Workspace::additive`). Off by default;
    /// without it every shape change rebuilds. Meaningful only with
    /// [`Self::hot_patch`].
    pub experimental_build: bool,
    /// Do not act on saves as they happen (`idealyst dev --no-watch`):
    /// the watcher queues them, and a rebuild request — the panel's `r`,
    /// or an agent through the session's control endpoint — applies the
    /// queue as ONE save, through the same decision a save takes (overlay
    /// patch, hot patch or rebuild). A request with nothing queued forces
    /// a rebuild, as it does without the flag. Edits a resumed session
    /// finds made while no session ran are not queued: they predate the
    /// session and are decided at startup (`hand_off_offline_edits`).
    pub no_watch: bool,
    /// Premint static styles on every rebuild (`idealyst dev … --premint`).
    /// Each build runs the native style dump and refreshes
    /// `pkg/premint.css` alongside the wasm, and the wasm compiles with
    /// `--cfg idealyst_premint` — so the dev loop exercises the exact
    /// premint attach paths (minted-class guard, engine fallback + its
    /// once-per-class console warning) the deployed bundle will run.
    /// Turning any premint flag on forces `hydrate` OFF for the build:
    /// premint cannot combine with SSR adoption (`build-web` refuses the
    /// pair), so a premint dev session gives up the `dev --ssr` hand-off.
    pub premint: bool,
    /// Additionally compile the style engine out (`--premint-only`).
    /// Implies [`Self::premint`]. This is the strict verification mode:
    /// any style the crawl missed panics in the browser instead of
    /// silently falling back — run your app's interactions under this
    /// before shipping a po bundle.
    pub premint_only: bool,
    /// Log every engine fall-through (`--premint-report`). Implies
    /// [`Self::premint`].
    pub premint_report: bool,
    /// Whether each rebuild runs `wasm-split` (`--no-split` clears it).
    /// Passed through to [`build_web::BuildOptions::wasm_split`]
    /// verbatim: `true` is the default, and clearing it trades a larger
    /// served wasm for a shorter packaging pass.
    pub wasm_split: bool,
    /// Debug-info level for each rebuild's wasm (`--debuginfo`). Passed
    /// through to [`build_web::BuildOptions::debuginfo`]; the default
    /// trims DWARF that every post-cargo pass — and the browser, on every
    /// reload — would otherwise re-process.
    pub debuginfo: build_web::DebugInfo,
    /// Optimization posture for each rebuild (`--dev-opt`). Passed
    /// through to [`build_web::BuildOptions::dev_opt`]; the default
    /// favours the case the dev loop actually spends its time in — a
    /// framework-crate edit invalidating every workspace member
    /// downstream — over the leaf-only edit.
    pub dev_opt: build_web::DevOpt,
    /// Where the watcher and each build report. See [`dev_events`].
    pub reporter: dev_events::Reporter,
}

/// Run a single rebuild. Useful for callers that want one build
/// with specific features but don't need the watch loop.
pub fn build_once(dir: &Path, opts: &BuildOptions) -> Result<()> {
    // Reported like any build, so the web row of a runtime-server session
    // shows its one build rather than sitting at "starting".
    let reporter = &opts.reporter;
    reporter.emit(dev_events::DevEvent::BuildStarted {
        target: TARGET.into(),
        cause: dev_events::BuildCause::OneShot,
    });
    let started = std::time::Instant::now();
    // A one-shot build has no browser to spare a reload; whether the
    // passes ran is the dev loop's concern.
    let built = build_wasm(dir, opts).map(|_| ());
    reporter.emit(dev_events::DevEvent::BuildFinished {
        target: TARGET.into(),
        outcome: match &built {
            Ok(()) => dev_events::BuildOutcome::Ready { gen: 1 },
            Err(e) => dev_events::BuildOutcome::Failed { error: format!("{e:#}") },
        },
        ms: started.elapsed().as_millis() as u64,
    });
    built
}

/// Run an initial build, then spawn a background thread that
/// watches the project's `src/` and `Cargo.toml`, rebuilds on
/// change, and bumps the signal on success.
///
/// The returned `JoinHandle` owns the watch thread. Callers usually
/// hold it for the lifetime of the dev server; dropping it before
/// then ends watching. Build errors are reported, never returned — a
/// failing build doesn't tear the dev server down, the first build's
/// included: the watcher starts anyway, and the next save (or rebuild
/// request) builds again, until one succeeds (see
/// [`recover_first_build`]).
pub fn start(
    dir: &Path,
    signal: Arc<ReloadSignal>,
    source: FrameworkSource,
) -> Result<JoinHandle<()>> {
    start_with(
        dir,
        signal,
        BuildOptions {
            source,
            features: Vec::new(),
            bundle_out_dir: None,
            robot_relay_url: None,
            head_script: None,
            runtime_server_url: None,
            hot_patch: false,
            experimental_build: false,
            no_watch: false,
            premint: false,
            premint_only: false,
            premint_report: false,
            wasm_split: true,
            debuginfo: build_web::DebugInfo::default(),
            dev_opt: build_web::DevOpt::default(),
            reporter: dev_events::Reporter::default(),
        },
    )
}

/// Same as [`start`], with explicit build options. Used by callers
/// that need to pin cargo features (e.g. `dev-hot-reload` for runtime-server).
pub fn start_with(
    dir: &Path,
    signal: Arc<ReloadSignal>,
    opts: BuildOptions,
) -> Result<JoinHandle<()>> {
    let reporter = opts.reporter.clone();
    reporter.emit(dev_events::DevEvent::BuildStarted {
        target: TARGET.into(),
        cause: dev_events::BuildCause::Initial,
    });
    let started = std::time::Instant::now();
    let build_started = std::time::SystemTime::now();
    // Said before the first build, so a session whose every build is
    // nearly a full one hears why at the start.
    if let Some(cause) = build_ios::target_gc::rounded_mtime_cause(&web_target_dir(dir, &opts)) {
        reporter.warn("dev-reload", cause);
    }
    let state_path = resume::state_path(&web_target_dir(dir, &opts));
    // The last session's base and patches, when nothing it was built
    // from has moved: no cargo, no reload onto a recompile of the
    // patched sources (see `resume`).
    // `IDEALYST_DEV_NO_RESUME=1` builds anyway (the record is still kept),
    // for A/B timing or a base you no longer trust. Read the way
    // `IDEALYST_HOTPATCH_NO_SEED` is: empty or `0` means unset.
    let resume_on = seeding_enabled(std::env::var_os("IDEALYST_DEV_NO_RESUME"));
    let (first, tx, rx) = with_inbox(&signal, || {
        let resumed = if resumable(&opts) && resume_on {
            try_resume(dir, &opts, &signal, &state_path)
        } else {
            None
        };
        // The initial build's result is irrelevant: gen 1 is the browsers'
        // first bundle whether the passes ran or were skipped.
        match resumed {
            Some((artifact, state)) => Some((artifact, Start::Resumed(Box::new(state)))),
            None => {
                // About to be replaced: a session killed mid-build must not
                // leave a state describing the base this build overwrites.
                resume::clear(&state_path);
                match build_wasm(dir, &opts) {
                    Ok(a) => Some((a, Start::Built(build_started))),
                    Err(e) => {
                        reporter.emit(dev_events::DevEvent::BuildFinished {
                            target: TARGET.into(),
                            outcome: dev_events::BuildOutcome::Failed { error: format!("{e:#}") },
                            ms: started.elapsed().as_millis() as u64,
                        });
                        None
                    }
                }
            }
        }
    });
    if first.is_some() {
        first_bundle_ready(&signal, &reporter, started);
    }

    let dir_owned = dir.to_path_buf();
    thread::Builder::new()
        .name("idealyst-watch".into())
        .spawn(move || {
            let first = match first {
                Some(first) => first,
                None => match recover_first_build(&dir_owned, &signal, &opts, &tx, &rx) {
                    Some(first) => first,
                    None => return,
                },
            };
            watch_loop(dir_owned, signal, opts, first.0, first.1, tx, rx)
        })
        .context("spawn watch thread")
}

/// Open the watch loop's inbox, then run `first_build`. The inbox opens
/// first so a rebuild request sent while the first build runs queues for
/// the loop, which takes it as its first work, instead of being refused
/// as having no watcher to go to.
fn with_inbox<T>(
    signal: &ReloadSignal,
    first_build: impl FnOnce() -> T,
) -> (T, mpsc::Sender<WatchMsg>, mpsc::Receiver<WatchMsg>) {
    let (tx, rx) = mpsc::channel();
    *signal.rebuild.lock().unwrap() = Some(tx.clone());
    (first_build(), tx, rx)
}

/// The first bundle is built: browsers waiting at generation 0 load it.
fn first_bundle_ready(signal: &ReloadSignal, reporter: &dev_events::Reporter, started: std::time::Instant) {
    signal.set(1);
    reporter.emit(dev_events::DevEvent::BuildFinished {
        target: TARGET.into(),
        outcome: dev_events::BuildOutcome::Ready { gen: 1 },
        ms: started.elapsed().as_millis() as u64,
    });
}

/// After a failed first build: watch the same roots [`watch_loop`]
/// would, and build again on each save (under `--no-watch`, on each
/// rebuild request) until a build succeeds. Its bundle is then the
/// session's first, and the loop proper starts from it — a full build,
/// since the hot tiers need a base to patch. `None` when the inbox
/// closed first (the session is ending).
///
/// Without this the session ended on a first-build error, and with it
/// the full-stack server it was serving beside: a typo in the app at
/// launch meant fixing it and restarting `idealyst dev`, where any later
/// build error only waits for the next save.
fn recover_first_build(
    dir: &Path,
    signal: &ReloadSignal,
    opts: &BuildOptions,
    tx: &mpsc::Sender<WatchMsg>,
    rx: &mpsc::Receiver<WatchMsg>,
) -> Option<(build_web::BuildArtifact, Start)> {
    let reporter = opts.reporter.clone();
    reporter.log(
        "dev-reload",
        "the first build failed; still watching — the next save builds again",
    );
    let queued: Option<Queued> = opts.no_watch.then(Queued::default);
    let holds = queued.clone();
    let hold_reporter = reporter.clone();
    let tx = tx.clone();
    let debouncer = match new_debouncer(Duration::from_millis(DEBOUNCE_MS), move |r| match &holds {
        Some(q) => {
            q.hold(event_paths(&r), r.is_ok(), TARGET, &hold_reporter);
        }
        None => {
            let _ = tx.send(WatchMsg::Fs(r));
        }
    }) {
        Ok(d) => d,
        Err(e) => {
            reporter.error("dev-reload", format!("could not start file watcher: {e}"));
            return None;
        }
    };
    let watch_paths = watch_roots(&dir.join("Cargo.toml"));
    for path in &watch_paths {
        if let Err(e) = debouncer.watch(path, RecursiveMode::Recursive) {
            reporter.warn("dev-reload", format!("cannot watch {}: {e}", path.display()));
        }
    }
    reporter.emit(dev_events::DevEvent::Watching {
        target: TARGET.into(),
        roots: display_all(&watch_paths),
        rewatch: false,
    });
    // The retry loop takes saves at once: nothing to prepare.
    reporter.emit(dev_events::DevEvent::WatcherReady { target: TARGET.into() });

    let check = |request| {
        run_web_check(dir, opts, request);
    };
    retry_first_build(rx, queued.as_ref(), check, |requests| {
        report_taken(&reporter, TARGET, requests);
        reporter.emit(dev_events::DevEvent::BuildStarted {
            target: TARGET.into(),
            cause: dev_events::BuildCause::Initial,
        });
        let started = std::time::Instant::now();
        let build_started = std::time::SystemTime::now();
        match build_wasm(dir, opts) {
            Ok(artifact) => {
                first_bundle_ready(signal, &reporter, started);
                Some((artifact, Start::Built(build_started)))
            }
            Err(e) => {
                reporter.emit(dev_events::DevEvent::BuildFinished {
                    target: TARGET.into(),
                    outcome: dev_events::BuildOutcome::Failed { error: format!("{e:#}") },
                    ms: started.elapsed().as_millis() as u64,
                });
                None
            }
        }
    })
}

/// [`recover_first_build`]'s loop: `build` on every message that names
/// work — a save, or a rebuild request (which, under `--no-watch`,
/// releases the queued saves) — until it returns a result. A save that
/// arrives as several batches builds once: whatever else is already in
/// the inbox is folded into the attempt. `build` is given the numbered
/// rebuild requests the attempt applies.
fn retry_first_build<A>(
    rx: &mpsc::Receiver<WatchMsg>,
    queued: Option<&Queued>,
    mut check: impl FnMut(u64),
    mut build: impl FnMut(&[u64]) -> Option<A>,
) -> Option<A> {
    while let Ok(msg) = rx.recv() {
        let mut batch = release(msg, queued);
        let work = batch.iter().any(|m| match m {
            WatchMsg::Rebuild(_) | WatchMsg::Request(_) => true,
            WatchMsg::Fs(r) => names_work(&event_paths(r), r.is_ok()),
            WatchMsg::Paths(paths) => !paths.is_empty(),
            WatchMsg::Check(_) | WatchMsg::Job(_) => false,
        });
        if work {
            while let Ok(more) = rx.try_recv() {
                batch.extend(release(more, queued));
            }
        }
        // First: the check answers about the bundle's sources, whatever the
        // build below does with them, and whoever asked is waiting.
        let mut deferred = Deferred::default();
        deferred.note(&batch);
        for request in deferred.checks {
            check(request);
        }
        if !work {
            continue;
        }
        if let Some(built) = build(&request_ids(&batch)) {
            return Some(built);
        }
    }
    None
}

/// How the session's first base came to be.
enum Start {
    /// Built by this session; its build started at this time.
    Built(std::time::SystemTime),
    /// The previous session's, resumed with its patches (see `resume`).
    Resumed(Box<resume::State>),
}

/// Whether a session with `opts` records and resumes its base: the hot
/// tier must be armed (a resume replays its patches), and no premint —
/// its stylesheet is regenerated by every build, from every sheet.
fn resumable(opts: &BuildOptions) -> bool {
    opts.hot_patch && !opts.premint && !opts.premint_only && !opts.premint_report
}

/// Resume the previous session's base if its state says nothing it was
/// built from has moved: restage that bundle (no cargo), put its newest
/// patch module back, and push its patches for pages to be replayed.
/// `None` — with a line saying why, when there was a state — means build.
fn try_resume(
    dir: &Path,
    opts: &BuildOptions,
    signal: &ReloadSignal,
    state_path: &Path,
) -> Option<(build_web::BuildArtifact, resume::State)> {
    let state = resume::load(state_path)?;
    let reporter = &opts.reporter;
    let refuse = |why: String| {
        reporter.log("dev-reload", format!("building: the last session's base cannot be resumed ({why})"));
        None
    };
    // Confined exactly as the session that wrote the state confined its
    // own, or the input sets differ and every resume is refused.
    let reach: Option<build_web::LocalPackages> = state.reach.as_ref().map(Into::into);
    let ws = unscanned_workspace(dir, reach.as_ref());
    let roots = session_roots(dir, reach.as_ref());
    let inputs = resume::inputs(dir, &roots, &workspace_dirs(&ws));
    let now = resume::Current {
        program: dev_overlay::archive::scanner_identity(),
        environment: resume::environment(dir),
        inputs: &inputs,
    };
    if let Some(why) = resume::refusal(&state, &now) {
        return refuse(why);
    }
    // The base's own record of the variables its crates read at compile
    // time (`option_env!`): another value now makes it another program,
    // and resuming it would serve, and hot-patch, the old one.
    let captures = build_web::captures_dir(&web_target_dir(dir, opts));
    if let Some(name) = build_web::hotpatch_build::moved_env_dep(&captures, |k| std::env::var(k).ok()) {
        return refuse(format!("`{name}`, which the app reads at compile time, changed since the base was built"));
    }
    let mut artifact = match build_web::restage(dir, to_build_web_options(opts)) {
        Ok(a) => a,
        Err(e) => return refuse(format!("{e:#}")),
    };
    // No cargo ran, so the restaged artifact cannot say what the base
    // compiled; the state that describes the base can.
    artifact.local_packages = reach;
    if artifact.served_wasm != state.served {
        return refuse("the bundle is packaged somewhere else now".into());
    }
    // Restaging cleared the served bundle, the patch modules with it.
    if let Some(name) = &state.patch_file {
        let serve_root = opts.bundle_out_dir.clone().unwrap_or_else(|| dir.to_path_buf());
        let to = build_web::patches_dir(&serve_root);
        let from = resume::kept_patches_dir(&web_target_dir(dir, opts)).join(name);
        let put = std::fs::create_dir_all(&to).and_then(|_| std::fs::copy(&from, to.join(name)));
        if let Err(e) = put {
            return refuse(format!("its patch module {} is gone ({e})", from.display()));
        }
    }
    signal.restore_replay(state.replay.iter().map(|r| {
        (if r.hot { PatchKind::Hot } else { PatchKind::Overlay }, r.json.clone())
    }));
    let hot = state.replay.iter().filter(|r| r.hot).count();
    reporter.log(
        "dev-reload",
        format!(
            "resumed the last session's base: nothing it was built from has moved, so cargo \
             did not run; {} patch(es) on it replayed to the page{}",
            state.replay.len(),
            if hot > 0 { format!(" ({} crate(s) hot-patched)", state.patched.len()) } else { String::new() },
        ),
    );
    Some((artifact, state))
}

/// Remove every kept patch module but `keep`.
fn prune_kept(kept: &Path, keep: Option<&str>) {
    let Ok(entries) = std::fs::read_dir(kept) else { return };
    for entry in entries.flatten() {
        if entry.file_name().to_str() != keep {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// What the resume state records now: `None` when this base cannot be
/// resumed (its inputs moved during its build, or the hot tier is not
/// working) — the state is then cleared rather than left describing
/// something older. Keeps the newest hot patch's module beside the
/// state, hard-linked (or copied), since restaging clears the bundle.
fn resume_snapshot(
    ws: &dev_overlay::Workspace,
    base: &HotPatchBase,
    signal: &ReloadSignal,
    inputs: Option<&Vec<(PathBuf, resume::FileStamp)>>,
    environment: &str,
    kept: &Path,
) -> Option<resume::State> {
    let inputs = inputs?;
    if !base.armed || base.retired.is_some() {
        return None;
    }
    let program = dev_overlay::archive::scanner_identity()?;
    let replay = signal.replay_since_base();
    let patch_file = match replay.iter().rev().find(|p| p.kind == PatchKind::Hot) {
        None => None,
        Some(hot) => {
            let url = serde_json::from_str::<serde_json::Value>(&hot.json)
                .ok()?
                .get("url")?
                .as_str()?
                .to_string();
            let name = url.rsplit('/').next()?.to_string();
            let from = build_web::patches_dir(&base.serve_root).join(&name);
            let to = kept.join(&name);
            if !to.is_file() {
                std::fs::create_dir_all(kept).ok()?;
                std::fs::hard_link(&from, &to).or_else(|_| std::fs::copy(&from, &to).map(drop)).ok()?;
            }
            Some(name)
        }
    };
    Some(resume::State {
        version: resume::STATE_VERSION,
        program,
        environment: environment.to_string(),
        served: base.artifact.served_wasm.clone(),
        served_stamp: resume::FileStamp::of(&base.artifact.served_wasm)?,
        inputs: inputs.clone(),
        archives: ws.crates.iter().map(|(p, c)| (p.clone(), c.archive.clone())).collect(),
        patched: ws.patched.clone(),
        added: ws
            .added
            .iter()
            .map(|(p, names)| (p.clone(), names.iter().map(|n| n.name.clone()).collect()))
            .collect(),
        replay: replay
            .into_iter()
            .map(|p| resume::Replayed { hot: p.kind == PatchKind::Hot, json: p.json })
            .collect(),
        patch_file,
        serial: base.serial(),
        objects: match &base.builder {
            Some(builder) => builder.reusable_objects(),
            None => base.resumed_objects.clone(),
        },
        reach: base.artifact.local_packages.as_ref().map(Into::into),
    })
}

/// Hand the edits a resumed session found — workspace `.rs` files that
/// moved while no session ran ([`resume::moved_sources`]) — to the loop
/// as a save, straight into its inbox.
///
/// Never into the `--no-watch` queue (`queued`), which holds saves made
/// DURING the session. These predate it: a cold start compiles them into
/// its base, and a full-stack server half — always built cold — runs them.
/// Held until a rebuild request, the resumed page ran the code from before
/// them while the server ran them, and the log read as a clean resume.
fn hand_off_offline_edits(
    moved: Vec<PathBuf>,
    queued: Option<&Queued>,
    tx: &mpsc::Sender<WatchMsg>,
    saves: &SaveLog,
    reporter: &dev_events::Reporter,
) {
    if moved.is_empty() {
        return;
    }
    let not_queued = if queued.is_some() {
        " (not queued by --no-watch: they predate this session)"
    } else {
        ""
    };
    reporter.log(
        "dev-reload",
        format!(
            "{} source file(s) changed since the last session: deciding them as a save{not_queued}",
            moved.len()
        ),
    );
    notify_save(tx, saves, true, WatchMsg::Paths(moved));
}

/// Every workspace crate's directory.
fn workspace_dirs(ws: &dev_overlay::Workspace) -> Vec<PathBuf> {
    ws.crates.values().map(|c| c.dir.clone()).collect()
}

/// Writes the resume state off the loop's thread, newest wins, in order
/// with `clear`s: a write still queued when a clear arrives is dropped.
struct Persister {
    tx: mpsc::Sender<Option<resume::State>>,
}

impl Persister {
    fn start(path: PathBuf, kept: PathBuf, reporter: dev_events::Reporter) -> Self {
        let (tx, rx) = mpsc::channel::<Option<resume::State>>();
        let _ = thread::Builder::new().name("idealyst-resume-state".into()).spawn(move || {
            while let Ok(mut msg) = rx.recv() {
                // Only the newest of what queued meanwhile matters.
                while let Ok(next) = rx.try_recv() {
                    msg = next;
                }
                match msg {
                    None => resume::clear(&path),
                    Some(state) => match resume::save(&path, &state) {
                        // Only now that no state names the older modules.
                        Ok(()) => prune_kept(&kept, state.patch_file.as_deref()),
                        Err(e) => {
                            reporter.warn("dev-reload", format!("cannot record the session for a resume: {e:#}"));
                            resume::clear(&path);
                        }
                    },
                }
            }
        });
        Self { tx }
    }

    fn write(&self, state: Option<resume::State>) {
        let _ = self.tx.send(state);
    }
}

/// The row the web watcher's events are filed under.
const TARGET: &str = "web";

/// Every LOCAL source root in `manifest_path`'s cargo dependency
/// closure: `src/` plus `Cargo.toml` for the crate itself and for each
/// path / workspace-member crate it actually pulls in.
///
/// This deliberately follows the RESOLVED GRAPH rather than the project
/// directory. Watching only `[<dir>/src, <dir>/Cargo.toml]` is correct
/// only for a single-crate app: once shared UI lives in a sibling crate,
/// edits there change the built wasm but trigger no rebuild — silently,
/// with the browser serving a stale bundle while every save appears to
/// succeed.
///
/// Registry and git dependencies are skipped: cargo reports them with a
/// non-null `source`, and they cannot change under a running dev
/// session. Only `source: null` packages — path deps and workspace
/// members — are watched. A `[patch]` pointing the framework at a local
/// checkout makes it local by that rule, so framework hacking rebuilds
/// the app too; the printed watch list is what makes that visible.
///
/// Best-effort: if cargo can't be run, or its output doesn't parse,
/// fall back to the single-crate set. A dev session that watches
/// too little beats one that refuses to start.
/// Every file under `roots` (a root may be a directory or a file)
/// modified at or after `since`, sorted. Hidden entries and `target/` are
/// skipped, as the watcher's own scratch-file filter would.
///
/// For a caller that builds BEFORE it starts watching: a save made in
/// between raises no event, so it is found by this instead.
pub fn modified_since(roots: &[PathBuf], since: std::time::SystemTime) -> Vec<PathBuf> {
    let mut out = Vec::new();
    dev_events::disk_stamps::for_each_watched_file(roots, |path, meta| {
        if meta.modified().is_ok_and(|m| m >= since) {
            out.push(path);
        }
    });
    out.sort();
    out
}

pub fn watch_roots(manifest_path: &Path) -> Vec<PathBuf> {
    let dir = manifest_path.parent().unwrap_or(Path::new("."));
    let dirs = match package_dirs(manifest_path) {
        Ok(d) if !d.is_empty() => d,
        Ok(_) => {
            // No reporter reaches this pub helper; the process-wide one
            // is the session's under `idealyst dev`.
            dev_events::global().warn(
                "dev-reload",
                format!(
                    "cargo metadata listed no local packages for {}; \
                     watching the project crate only",
                    manifest_path.display(),
                ),
            );
            vec![dir.to_path_buf()]
        }
        Err(e) => {
            dev_events::global().warn(
                "dev-reload",
                format!(
                    "could not resolve the dependency closure ({e:#}); \
                     watching the project crate only — edits to sibling crates will \
                     NOT rebuild",
                ),
            );
            vec![dir.to_path_buf()]
        }
    };

    roots_of(dirs)
}

/// The web watcher's roots: those of every local package the served
/// base's build compiled when that is known, else [`watch_roots`].
///
/// Not `watch_roots` alone: its `cargo metadata` graph unifies features
/// across every workspace member and keeps every platform's
/// dependencies, so a workspace whose server binary is a member puts the
/// server-only crates in the app's closure. Each save there then woke the
/// web loop for a hot patch or a rebuild whose output could not change.
/// The build's own record is exact, and a manifest edit that adds a
/// dependency still rebuilds (the manifest is watched), which refreshes
/// it.
fn session_roots(dir: &Path, reach: Option<&build_web::LocalPackages>) -> Vec<PathBuf> {
    match reach {
        Some(reach) => {
            let tip = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
            roots_of(reach.all.iter().cloned().chain(std::iter::once(tip)))
        }
        None => watch_roots(&dir.join("Cargo.toml")),
    }
}

/// Each package directory's `src/` and `Cargo.toml`, sorted.
fn roots_of(dirs: impl IntoIterator<Item = PathBuf>) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    for d in dirs {
        // A crate with no `src/` (build-script-only, or mid-scaffold)
        // is not an error — watch what exists and move on.
        let src = d.join("src");
        if src.is_dir() {
            roots.push(src);
        }
        let toml = d.join("Cargo.toml");
        if toml.is_file() {
            roots.push(toml);
        }
    }
    roots.sort();
    roots.dedup();
    roots
}

/// Run `cargo metadata` for `manifest_path` and hand its document to
/// [`local_package_dirs`].
fn package_dirs(manifest_path: &Path) -> Result<Vec<PathBuf>> {
    Ok(local_package_dirs(&cargo_metadata(manifest_path)?))
}

/// `cargo metadata --format-version 1` for `manifest_path`.
fn cargo_metadata(manifest_path: &Path) -> Result<serde_json::Value> {
    let out = Command::new("cargo")
        .args(["metadata", "--format-version", "1"])
        .arg("--manifest-path")
        .arg(manifest_path)
        .output()
        .context("run `cargo metadata`")?;
    anyhow::ensure!(
        out.status.success(),
        "cargo metadata failed: {}",
        String::from_utf8_lossy(&out.stderr).trim(),
    );
    serde_json::from_slice(&out.stdout).context("parse `cargo metadata` output")
}

/// The crates a save can be decided against: the app crate plus every
/// library crate of its cargo workspace it depends on
/// ([`dev_overlay::Workspace`]), each with a fresh descriptor set.
///
/// Falls back to the app crate alone when `cargo metadata` cannot be
/// read — exactly the single-crate behavior, where a save in any other
/// crate rebuilds.
fn load_workspace(
    dir: &Path,
    memo: &dev_overlay::ScanMemo,
    reach: Option<&build_web::LocalPackages>,
) -> dev_overlay::Workspace {
    let mut ws = unscanned_workspace(dir, reach);
    let all: Vec<String> = ws.crates.keys().cloned().collect();
    let read = ws.read_sources(all.iter().map(String::as_str));
    let scanned = dev_overlay::Workspace::scan_read_reusing(dir, &ws.tip, read, &|| false, memo)
        .expect("a scan that is never cancelled finishes");
    ws.install(scanned);
    ws
}

/// [`load_workspace`] without the scan: the crates and their graph only.
///
/// `reach` is what the served base's build compiled, when known; the
/// workspace is confined to it ([`dev_overlay::Workspace::confine`]), so
/// a crate `cargo metadata` lists but the wasm build never compiled — a
/// server-only crate of a workspace whose server is a member — is neither
/// scanned nor patched.
fn unscanned_workspace(dir: &Path, reach: Option<&build_web::LocalPackages>) -> dev_overlay::Workspace {
    let mut ws = workspace_from_metadata(dir);
    if let Some(reach) = reach {
        ws.confine(&reach.all, &reach.wasm);
    }
    ws
}

/// The workspace `cargo metadata` describes, unconfined.
fn workspace_from_metadata(dir: &Path) -> dev_overlay::Workspace {
    let package = dir_package_name(dir);
    match cargo_metadata(&dir.join("Cargo.toml")) {
        Ok(meta) => dev_overlay::Workspace::from_metadata(&meta, dir),
        Err(e) => {
            dev_events::global().warn(
                "dev-reload",
                format!(
                    "could not read the workspace ({e:#}); only saves in {package} \
                     can be patched"
                ),
            );
            None
        }
    }
    .unwrap_or_else(|| dev_overlay::Workspace::single(&package, dir, &package.replace('-', "_")))
}

/// The pure core of [`watch_roots`]: given a `cargo metadata` document,
/// return the manifest directory of every local package reachable from
/// the root package. Split out so the graph walk is unit-testable
/// against a synthetic document, without invoking cargo or touching
/// the filesystem.
fn local_package_dirs(meta: &serde_json::Value) -> Vec<PathBuf> {
    // id -> manifest dir, local packages only.
    let mut local: BTreeMap<&str, PathBuf> = BTreeMap::new();
    for pkg in meta["packages"].as_array().into_iter().flatten() {
        // Absent or null `source` == path dependency or workspace
        // member. Everything else came from a registry or a git rev.
        if !pkg.get("source").map_or(true, |s| s.is_null()) {
            continue;
        }
        let Some(id) = pkg["id"].as_str() else { continue };
        let Some(dir) = pkg["manifest_path"]
            .as_str()
            .and_then(|m| Path::new(m).parent())
        else {
            continue;
        };
        local.insert(id, dir.to_path_buf());
    }

    // Restrict to the root package's closure. Without this, a two-app
    // workspace would rebuild app A on every save in app B — they are
    // both workspace members, but neither depends on the other.
    let keep: BTreeSet<&str> = match meta.pointer("/resolve/root").and_then(|r| r.as_str()) {
        Some(root) => {
            let mut edges: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
            for node in meta
                .pointer("/resolve/nodes")
                .and_then(|n| n.as_array())
                .into_iter()
                .flatten()
            {
                let Some(id) = node["id"].as_str() else { continue };
                // Workspace metadata includes each member's test dependencies.
                // Below the selected package these cannot affect its build.
                // Keep build edges, aliases with any non-dev use, and edges
                // for which Cargo did not report a kind.
                let mut dev_only = BTreeMap::new();
                if id != root {
                    for dep in node["deps"].as_array().into_iter().flatten() {
                        let Some(pkg) = dep["pkg"].as_str() else { continue };
                        let only = dep["dep_kinds"].as_array().is_some_and(|kinds| {
                            !kinds.is_empty() && kinds.iter().all(|k| k["kind"] == "dev")
                        });
                        *dev_only.entry(pkg).or_insert(true) &= only;
                    }
                }
                edges.insert(
                    id,
                    node["dependencies"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|d| d.as_str())
                        .filter(|pkg| dev_only.get(*pkg) != Some(&true))
                        .collect(),
                );
            }
            let mut seen = BTreeSet::new();
            let mut stack = vec![root];
            while let Some(id) = stack.pop() {
                if !seen.insert(id) {
                    continue;
                }
                for dep in edges.get(id).into_iter().flatten() {
                    stack.push(dep);
                }
            }
            seen
        }
        // A virtual workspace manifest has no single root package, so
        // there is no closure to walk — watch every local package.
        None => local.keys().copied().collect(),
    };

    local
        .into_iter()
        .filter(|(id, _)| keep.contains(id))
        .map(|(_, dir)| dir)
        .collect()
}

/// The hot-patch tier's state across one dev session.
///
/// A [`build_web::hotpatch_build::WasmPatchBuilder`] is valid for
/// exactly one base build: it holds an index of the served module's
/// function table, and every rebuild renumbers that table. So the
/// builder is dropped on each rebuild and made again right after it
/// ([`HotPatchBase::warm`]), while the page reloads. Indexing is the
/// expensive part (2.4 s on CrewForge), and paying it lazily put it on
/// the first save's save-to-screen time instead.
struct HotPatchBase {
    /// Where the page fetches from: the staged bundle for a full-stack
    /// project, the project directory for a static one.
    serve_root: PathBuf,
    crate_name: String,
    armed: bool,
    artifact: build_web::BuildArtifact,
    builder: Option<build_web::hotpatch_build::WasmPatchBuilder>,
    /// The builder being made on another thread (see [`Self::warm`]).
    indexing: Option<std::thread::JoinHandle<std::result::Result<build_web::hotpatch_build::WasmPatchBuilder, String>>>,
    /// Set after a failure that will recur — a base built without the
    /// capture wrapper, say. One message, then the tier stays quiet and
    /// every body edit rebuilds.
    retired: Option<String>,
    reporter: dev_events::Reporter,
    /// The last patch number written against any base of this session or
    /// the one it resumed: each builder counts on from it, so a URL a
    /// page fetched once (`pkg/hotpatch/patch-N.wasm`) never names other
    /// code later.
    serial: u64,
    /// Replayed objects a resumed session's first builder starts with
    /// (`resume::State::objects`). Valid for the resumed base only: a
    /// rebuild drops them.
    resumed_objects: Vec<(String, String, Vec<PathBuf>)>,
}

impl HotPatchBase {
    fn new(dir: &Path, opts: &BuildOptions, artifact: build_web::BuildArtifact) -> Self {
        Self {
            // A full-stack project's own server hands out the staged
            // bundle, so a patch written into the project directory
            // would 404. A static project is served from the project
            // directory itself.
            serve_root: opts.bundle_out_dir.clone().unwrap_or_else(|| dir.to_path_buf()),
            crate_name: dir_package_name(dir),
            armed: opts.hot_patch,
            artifact,
            builder: None,
            indexing: None,
            retired: None,
            reporter: opts.reporter.clone(),
            serial: 0,
            resumed_objects: Vec::new(),
        }
    }

    /// The last patch number written, by the current builder or before it.
    fn serial(&self) -> u64 {
        self.builder.as_ref().map_or(self.serial, |b| b.serial().max(self.serial))
    }

    /// A rebuild is starting: pause this base's background seeds
    /// ([`build_web::hotpatch_build::WasmPatchBuilder::pause_seeds`]). An
    /// indexing job that already finished is collected first, since its
    /// seeds are running; one still indexing starts them only once it is
    /// done, and is waited for in [`Self::rebuilt`].
    fn pause_seeds(&mut self) {
        if self.indexing.as_ref().is_some_and(|j| j.is_finished()) {
            if let Some(Ok(Ok(builder))) = self.indexing.take().map(|j| j.join()) {
                self.builder = Some(builder);
                self.resumed_objects.clear();
            }
        }
        if let Some(builder) = &self.builder {
            builder.pause_seeds();
        }
    }

    /// A check is about to rewrite the rlibs this base's replays read: let
    /// the background seeds finish against the rlibs the base was built with.
    ///
    /// A seed's digests become a crate's baseline, "what the running program
    /// holds". The source probe proves a seed's OWN sources are the base's,
    /// but not its dependencies': seeded after a check of an unapplied edit
    /// in a dependency, a crate would digest that edit's inlined code into
    /// its baseline, and a later patch would diff against something the page
    /// never ran. Waiting costs the check whatever seeding has left; pausing
    /// them instead would only move the same problem to after it.
    fn settle_for_check(&mut self) {
        if !self.armed || self.retired.is_some() {
            return;
        }
        // No base to index yet, or one that cannot be: then no seeds either,
        // and the patch that needs it reports why.
        if self.ensure_builder().is_err() {
            return;
        }
        if let Some(builder) = &self.builder {
            builder.wait_for_seeds();
        }
    }

    /// The rebuild failed: the page still runs this base, so its seeds go
    /// on.
    fn resume_seeds(&self) {
        if let Some(builder) = &self.builder {
            builder.resume_seeds();
        }
    }

    fn rebuilt(&mut self, artifact: build_web::BuildArtifact) {
        self.serial = self.serial();
        self.resumed_objects.clear();
        self.artifact = artifact;
        // The table the old builder indexed no longer describes the
        // module the page is running. One still being made is waited for
        // and dropped like it: its seeds must stop before the new base's
        // replay the same crates.
        if let Some(indexing) = self.indexing.take() {
            let _ = indexing.join();
        }
        self.builder = None;
    }

    /// Index the base for patching, if that has not happened since the
    /// last base build.
    ///
    /// Started right after each base build (see [`Self::warm`]) and
    /// joined here, from [`Self::patch`]: indexing reads and parses the
    /// whole served module (2.4 s on CrewForge's 223 MB base), and doing it
    /// at the first save put that on the first patch's save-to-screen time.
    fn ensure_builder(&mut self) -> std::result::Result<(), String> {
        if let Some(indexing) = self.indexing.take() {
            match indexing.join() {
                Ok(Ok(builder)) => {
                    self.builder = Some(builder);
                    self.resumed_objects.clear();
                }
                // Retried below, which says why.
                Ok(Err(_)) => {}
                Err(_) => self.reporter.error("hotpatch", "indexing the base panicked"),
            }
        }
        if self.builder.is_none() {
            let Some(index) = self.index_job() else {
                let why = "this base was built without the rustc capture wrapper, so there is \
                           no invocation to replay"
                    .to_string();
                self.retired = Some(why.clone());
                return Err(why);
            };
            // Not retired on failure: a base that could not be indexed once
            // may index fine after the next rebuild, and retiring here would
            // disarm the tier for the whole session over one bad build.
            self.builder = Some(index()?);
            self.resumed_objects.clear();
        }
        Ok(())
    }

    /// Indexing this base, as a job that owns everything it needs (it
    /// runs on another thread from [`Self::warm`]). `None` when the base
    /// has no captures, so nothing can be replayed against it.
    fn index_job(
        &self,
    ) -> Option<impl FnOnce() -> std::result::Result<build_web::hotpatch_build::WasmPatchBuilder, String> + Send + 'static>
    {
        let captures = self.artifact.captures_dir.clone()?;
        let served = self.artifact.served_wasm.clone();
        let aliases = self.artifact.symbol_aliases.clone();
        let data = self.artifact.data_symbols.clone();
        let crate_name = self.crate_name.clone();
        let patches = build_web::patches_dir(&self.serve_root);
        let reporter = self.reporter.clone();
        let serial = self.serial;
        // Cloned, not taken: until the job is joined, a resume record of
        // this base still has to name them (`resume_snapshot`).
        let resumed = self.resumed_objects.clone();
        Some(move || {
            let builder = build_web::hotpatch_build::WasmPatchBuilder::new(
                &served,
                aliases.as_deref(),
                data.as_deref(),
                captures,
                crate_name,
                patches,
            )
            .map_err(|e| format!("{e:#}"))?;
            reporter.log(
                "hotpatch",
                format!(
                    "base indexed: {} functions reachable through the table \
                     ({} of them a second name for one of the others)",
                    builder.base_table_size(),
                    builder.alias_count(),
                ),
            );
            Ok(builder.reporting_to(reporter).numbered_after(serial).reusing_objects(resumed))
        })
    }

    /// Index a freshly built base on a thread of its own, while the page
    /// reloads, and then start `seeds` — every patchable crate
    /// ([`workspace_seeds`]) — replaying in the background, so the first
    /// save's replays find their caches warm and a crate a patch only
    /// carries is not replayed at all (`WasmPatchBuilder::seed_all`).
    ///
    /// Not on the watch thread: indexing took ~1.0 s there after every
    /// rebuild (CrewForge), and the next save could not start until it
    /// finished — an overlay patch, which never needs the index, included.
    /// The first hot patch joins it ([`Self::ensure_builder`]). Failures
    /// are not reported here: that patch retries and says why.
    fn warm(
        &mut self,
        seeds: Vec<build_web::hotpatch_build::PatchCrate>,
        probe: Option<build_web::hotpatch_build::SourceProbe>,
    ) {
        if !self.armed || self.retired.is_some() || self.builder.is_some() || self.indexing.is_some() {
            return;
        }
        let Some(index) = self.index_job() else { return };
        let reporter = self.reporter.clone();
        // `IDEALYST_HOTPATCH_NO_SEED=1` skips it, for A/B timing of the
        // first save.
        let seeding = seeding_enabled(std::env::var_os("IDEALYST_HOTPATCH_NO_SEED"));
        self.indexing = Some(std::thread::spawn(move || {
            let started = std::time::Instant::now();
            let mut builder = index()?;
            if let Some(probe) = probe {
                builder = builder.with_source_probe(probe);
            }
            reporter.log(
                "hotpatch",
                format!("base indexed ahead of the first save in {} ms", started.elapsed().as_millis()),
            );
            if seeding {
                builder.seed_all(seeds);
            }
            Ok(builder)
        }));
    }

    /// Build a patch re-emitting `crates`, or say why it cannot.
    /// Abandoned — replays killed — as soon as `cancel` says a newer save
    /// overtook it. Each step goes to `on_step` as it ends; `base-index`
    /// is the wait for this base's index, when the first save comes before
    /// [`Self::warm`]'s indexing has finished.
    fn patch(
        &mut self,
        crates: &[build_web::hotpatch_build::PatchCrate],
        cancel: &(dyn Fn() -> bool + Sync),
        on_step: OnStep<'_>,
    ) -> std::result::Result<build_web::hotpatch_build::BuiltPatch, PatchFailure> {
        if !self.armed {
            return Err(PatchFailure::Failed(
                "the hot-patch tier is off for this session (`idealyst dev --web --local` \
                 arms it)"
                    .to_string(),
            ));
        }
        if let Some(why) = &self.retired {
            return Err(PatchFailure::Failed(why.clone()));
        }
        let started = std::time::Instant::now();
        self.ensure_builder()?;
        let waited = started.elapsed();
        if waited >= Duration::from_millis(1) {
            on_step("base-index", waited);
        }
        self.builder
            .as_ref()
            .expect("just built")
            .build_crates_reporting(crates, cancel, on_step)
            .map_err(|e| {
                if e.is::<build_web::hotpatch_build::Cancelled>() {
                    PatchFailure::Superseded
                } else {
                    PatchFailure::Failed(format!("{e:#}"))
                }
            })
    }

    /// The SSE payload for a built patch: where the page fetches the
    /// module from, and the table to apply.
    fn event_json(&self, patch: &build_web::hotpatch_build::BuiltPatch) -> Result<String> {
        let file = patch
            .path
            .file_name()
            .and_then(|f| f.to_str())
            .context("the patch has no file name")?;
        Ok(serde_json::to_string(&serde_json::json!({
            "url": build_web::patch_url_path(file),
            "table": patch.jump_table.to_subsecond(),
        }))?)
    }
}

/// Watch every local source root in `dir`'s dependency closure (see
/// [`watch_roots`]) — its own `src/` + `Cargo.toml`, plus those of
/// each path / workspace-member crate it pulls in. Each debounced
/// event batch triggers one `wasm-pack` build; the build is
/// synchronous on this thread so events arriving while a build is in
/// flight queue up naturally on the channel and we collapse them by
/// draining before the next build.
fn watch_loop(
    dir: PathBuf,
    signal: Arc<ReloadSignal>,
    opts: BuildOptions,
    initial: build_web::BuildArtifact,
    start: Start,
    tx: mpsc::Sender<WatchMsg>,
    rx: mpsc::Receiver<WatchMsg>,
) {
    let reporter = opts.reporter.clone();
    // The hot-patch tier's builder, valid for the life of ONE base
    // build: it holds an index of the served module's function table,
    // which every rebuild invalidates. Rebuilt lazily on the first body
    // edit after each rebuild, so a session that never makes one never
    // pays to parse the module.
    // What the served base's build compiled (see `session_roots`):
    // confines the watch set and the workspace. Advanced by each
    // successful rebuild.
    let mut reach = initial.local_packages.clone();
    let mut base = HotPatchBase::new(&dir, &opts, initial);
    // File events and rebuild requests share one inbox, so a request
    // wakes the loop exactly as a save does. Only a save is counted: a
    // rebuild request queues behind the work in flight rather than
    // superseding it.
    let saves = Arc::new(SaveLog::default());
    let counted = saves.clone();
    // For the edits a resumed session finds made while none ran.
    let offline_tx = tx.clone();
    let seen = Arc::new(Mutex::new(SeenContent::default()));
    // `--no-watch`: saves wait here, never in the inbox — so one that lands
    // while a requested rebuild runs is held for the NEXT request rather
    // than folded into this one (see `release`).
    let queued: Option<Queued> = opts.no_watch.then(|| Queued::seeing(seen.clone()));
    let holds = queued.clone();
    let hold_reporter = reporter.clone();
    let debouncer = match new_debouncer(Duration::from_millis(DEBOUNCE_MS), move |r| {
        // Held to the end of the batch: see `Queued::take`.
        let mut seen = seen.lock().unwrap_or_else(|p| p.into_inner());
        match seen.classify(&r) {
            // Nothing moved since the watcher last looked: neither work
            // nor a supersession. See `SeenContent`.
            Batch::Unchanged => {}
            _ if holds.is_some() => {
                let q = holds.as_ref().expect("checked");
                q.hold(event_paths(&r), r.is_ok(), TARGET, &hold_reporter);
            }
            Batch::Save => notify_save(&tx, &counted, true, WatchMsg::Fs(r)),
            Batch::Other => notify_save(&tx, &counted, false, WatchMsg::Fs(r)),
        }
    }) {
        Ok(d) => d,
        Err(e) => {
            reporter.error("dev-reload", format!("could not start file watcher: {e}"));
            return;
        }
    };

    let mut watch_paths = session_roots(&dir, reach.as_ref());
    // What `watch_paths` was resolved against; see `ManifestStamp`.
    let mut manifests = ManifestStamp::of(&dir, &watch_paths);
    // Before the watch: see `Queued::follow`.
    if let Some(q) = &queued {
        q.follow(&watch_paths);
    }
    for path in &watch_paths {
        if let Err(e) = debouncer
            .watch(path, RecursiveMode::Recursive)
        {
            reporter.warn("dev-reload", format!("cannot watch {}: {e}", path.display()));
        }
    }

    reporter.emit(dev_events::DevEvent::Watching {
        target: TARGET.into(),
        roots: display_all(&watch_paths),
        rewatch: false,
    });

    // The descriptor sets describing the build now running, one per
    // crate of the app's workspace. Written HERE, before the first save,
    // rather than only after a rebuild: the initial build already
    // happened by the time this loop starts, and without an archive from
    // it the very first save of every session would have nothing to diff
    // against and would rebuild.
    //
    // Kept across saves and advanced after each decided patch, so the
    // NEXT save diffs against what is actually running rather than
    // against the source the last compiler saw.
    // Every scan this loop makes, so the rescan after a rebuild redoes
    // only the crates whose sources moved (see `RebuildScan`).
    let memo = Arc::new(dev_overlay::ScanMemo::default());
    // The resume record (see `resume`): what the next session needs to
    // pick up where this one stops, rewritten after the base and after
    // every save.
    let target_dir = web_target_dir(&dir, &opts);
    let state_path = resume::state_path(&target_dir);
    let kept = resume::kept_patches_dir(&target_dir);
    let persist = resumable(&opts).then(|| {
        (Persister::start(state_path.clone(), kept.clone(), reporter.clone()), resume::environment(&dir))
    });
    // What the base was built from, when it can be resumed at all.
    let mut base_inputs: Option<Vec<(PathBuf, resume::FileStamp)>>;
    // Files saved after the first build began (see `Start::Built` below):
    // the archives do not describe what the bundle runs, so the save that
    // names one rebuilds rather than being decided against them.
    let mut stale_after_build: std::collections::BTreeSet<PathBuf> = std::collections::BTreeSet::new();
    let mut ws = match start {
        Start::Built(build_started) => {
            let ws = load_workspace(&dir, &memo, reach.as_ref());
            // Saved after the build began: the scan above read the new
            // bytes, so the archives describe sources the served bundle was
            // not built from, and a save of them would be decided against
            // the wrong baseline ("no change"). A save made before the
            // watches above were registered raised no event at all. Either
            // way these files are a save, and it must rebuild.
            let missed = modified_since(&watch_paths, build_started);
            if !missed.is_empty() {
                reporter.log(
                    "dev-reload",
                    format!("{} file(s) saved while the first build ran: rebuilding with them", missed.len()),
                );
                stale_after_build.extend(missed.iter().cloned());
                match &queued {
                    Some(q) => {
                        q.hold(missed, true, TARGET, &reporter);
                    }
                    None => notify_save(&offline_tx, &saves, true, WatchMsg::Paths(missed)),
                }
            }
            // Its archives were scanned AFTER the build, so its sources
            // are held to the same "older than the build" rule.
            base_inputs = persist.is_some().then(|| {
                resume::inputs_before(&dir, &watch_paths, &workspace_dirs(&ws), build_started, true)
            }).flatten();
            ws
        }
        Start::Resumed(state) => {
            let mut ws = unscanned_workspace(&dir, reach.as_ref());
            ws.install(state.archives.clone().into_iter().collect());
            ws.patched = state.patched.iter().filter(|p| ws.crates.contains_key(*p)).cloned().collect();
            // Names patches added to the resumed base: still missing from
            // its metadata, so a save that uses one must rebuild. Kept as
            // `pub` names — the use check matches every reach the same way.
            ws.added = state
                .added
                .iter()
                .filter(|(p, _)| ws.crates.contains_key(*p))
                .map(|(p, names)| {
                    let names = names
                        .iter()
                        .map(|name| dev_overlay::AddedName {
                            name: name.clone(),
                            reach: dev_overlay::Reach::Public,
                            prefix: false,
                        })
                        .collect();
                    (p.clone(), names)
                })
                .collect();
            base.serial = state.serial;
            base.resumed_objects = state.objects.clone();
            base_inputs = Some(state.inputs.clone());
            // Edits made while no session ran: decided as a save, against
            // the archives the last session left.
            let read: Vec<_> = ws
                .crates
                .iter()
                .map(|(p, c)| (p.clone(), c.dir.clone(), dev_overlay::archive::read_crate(&c.dir).ok()))
                .collect();
            let moved = resume::moved_sources(&state.archives, &read);
            hand_off_offline_edits(moved, queued.as_ref(), &offline_tx, &saves, &reporter);
            ws
        }
    };
    // Kept across every workspace a rebuild installs (`rebuild_with_snapshot`).
    ws.additive = opts.experimental_build;
    let record = |ws: &dev_overlay::Workspace, base: &HotPatchBase, inputs: Option<&Vec<(PathBuf, resume::FileStamp)>>| {
        if let Some((persister, environment)) = &persist {
            persister.write(resume_snapshot(ws, base, &signal, inputs, environment, &kept));
        }
    };
    base.warm(workspace_seeds(&ws), Some(source_probe(&ws)));
    record(&ws, &base, base_inputs.as_ref());
    if ws.crates.len() > 1 {
        let libs: Vec<&str> =
            ws.crates.keys().filter(|p| **p != ws.tip).map(String::as_str).collect();
        reporter.log(
            "dev-reload",
            format!("workspace crates patchable with {}: {}", ws.tip, libs.join(", ")),
        );
    }
    // Saves made while the workspace was scanned above waited in `rx`;
    // from here they are taken, the held ones first.
    reporter.emit(dev_events::DevEvent::WatcherReady { target: TARGET.into() });

    // Outlives the save: see `owed_rebuild`.
    let mut last_build_failed = false;
    while let Ok(first) = rx.recv() {
        let first = release(first, queued.as_ref());
        let mut deferred = Deferred::default();
        deferred.note(&first);
        if only_deferred(&first) {
            base.settle_for_check();
            for request in std::mem::take(&mut deferred.checks) {
                run_web_check(&dir, &opts, request);
            }
            continue;
        }
        // Set when a superseded rebuild left a new bundle on disk that no
        // page was reloaded onto. The save must then end in a reload: an
        // overlay or hot patch decided against that bundle would be
        // applied to a page still running the one before it.
        let mut reload_owed = false;
        run_save(&rx, &saves, first, Duration::from_millis(MAX_COALESCE_MS), |batch, token| {
            deferred.note(batch);
            // Every batch's paths, not only the first's: a multi-file save
            // arrives as several batches, and a file only a later batch
            // names must still be in the decision (else its crate's other
            // edits go out as an overlay patch alone, or not at all).
            // A restart after a superseded attempt gets the union too.
            let requests = request_ids(batch);
            let mut forced = batch.iter().any(|m| matches!(m, WatchMsg::Rebuild(_)));
            let mut changed_paths = Vec::new();
            let mut any_ok = false;
            let mut fs_batches = 0usize;
            for msg in batch {
                match msg {
                    WatchMsg::Fs(events) => {
                        fs_batches += 1;
                        any_ok |= events.is_ok();
                        changed_paths.extend(event_paths(events));
                    }
                    WatchMsg::Paths(paths) => {
                        fs_batches += 1;
                        any_ok = true;
                        changed_paths.extend(paths.iter().cloned());
                    }
                    WatchMsg::Rebuild(_) | WatchMsg::Request(_) | WatchMsg::Check(_) | WatchMsg::Job(_) => {}
                }
            }
            let folded = fs_batches.saturating_sub(1);
            // Files of crates the served base's build never compiled
            // cannot change it: dropped before anything is decided, so a
            // save of server code alone neither hot-patches nor rebuilds
            // the bundle (the server's own watcher handles it).
            let not_built = drop_not_built(&ws, &mut changed_paths);
            if !not_built.is_empty() {
                reporter.log(
                    "dev-reload",
                    format!("not in the web build, ignored: {}", not_built.join(", ")),
                );
            }
            let work = (not_built.is_empty() || !changed_paths.is_empty())
                && names_work(&changed_paths, any_ok);
            // A request whose released saves are no work still asks for a
            // build, as one with nothing queued does.
            forced |= !requests.is_empty() && !work;
            if !forced && !reload_owed && !work {
                return Attempt::Finished;
            }
            report_taken(&reporter, TARGET, &requests);

            // Read now, inside the attempt: a restart decides the files'
            // FINAL contents.
            let saved = read_saved(&ws, &changed_paths);
            let shown = saved_paths(&changed_paths);
            if !shown.is_empty() {
                let mut crates: Vec<String> = saved.iter().map(|f| f.package.clone()).collect();
                crates.dedup();
                reporter.emit(dev_events::DevEvent::ChangeDetected {
                    target: TARGET.into(),
                    paths: display_all(&shown),
                    crates,
                    folded,
                });
            }
            let started = std::time::Instant::now();
            let superseded = |work| {
                reporter.emit(dev_events::DevEvent::Superseded {
                    target: TARGET.into(),
                    work,
                    ms: started.elapsed().as_millis() as u64,
                });
                Attempt::Superseded
            };
            let is_superseded = || token.is_superseded();

            let stale_hit = changed_paths.iter().any(|p| stale_after_build.contains(p));
            let undescribed = undescribed_change(&ws, &changed_paths);
            let cause = if forced {
                dev_events::BuildCause::Forced
            } else if let Some(reason) =
                owed_rebuild(stale_hit, reload_owed, last_build_failed, undescribed.is_some())
            {
                reporter.emit(dev_events::DevEvent::Decided {
                    target: TARGET.into(),
                    decision: dev_events::Decision::Rebuild { reason: Some(reason.into()) },
                });
                dev_events::BuildCause::Save { folded }
            } else {
                // Can this save skip the compiler? Decided BEFORE anything
                // expensive starts, from the archives plus the new source.
                // See `overlay_decide` for why the answer is conservative.
                //
                // A premint session baked its class names from every
                // `stylesheet!` at start; a sheet edit there must rebuild
                // even when the shape says body-only.
                let premint = opts.premint || opts.premint_only;
                let mut build_patch = |crates: &[build_web::hotpatch_build::PatchCrate], on_step: OnStep<'_>| {
                    let patch = base.patch(crates, &is_superseded, on_step)?;
                    let json = base.event_json(&patch).map_err(|e| {
                        PatchFailure::Failed(format!("cannot encode the patch event ({e:#})"))
                    })?;
                    Ok(PatchEvent {
                        json,
                        redirected: patch.jump_table.map.len(),
                        crates: patch.crate_timings(),
                        skipped: patch.skipped.clone(),
                        bytes: patch.bytes(),
                    })
                };
                // No `drain` after a handled save: anything that arrived
                // while it was handled, past the supersession limit, is a
                // save of its own, and the next `run_save` decides it
                // against the archive installed here.
                match handle_save(
                    &mut ws,
                    &dir,
                    &memo,
                    &saved,
                    premint,
                    &signal,
                    &reporter,
                    &mut build_patch,
                    &is_superseded,
                ) {
                    Handled::Done => return Attempt::Finished,
                    Handled::Superseded(work) => return superseded(work),
                    Handled::Rebuild => {}
                }
                dev_events::BuildCause::Save { folded }
            };

            reporter.emit(dev_events::DevEvent::BuildStarted { target: TARGET.into(), cause });
            // A rebuild reads every source again just before it starts
            // (`RebuildScan::start`), so the archives it installs describe
            // them: nothing saved before now is stale any more.
            stale_after_build.clear();
            // Not killed when superseded: the build writes the served
            // bundle in place (`pkg/` output, the staged copy), and a
            // kill mid-packaging would leave a half-written bundle for the
            // next page load; a SIGKILLed cargo also orphans the rustc
            // processes under it. So it runs to the end and, if a newer
            // save arrived meanwhile, pages are simply not reloaded onto it.
            let premint_any = opts.premint || opts.premint_only || opts.premint_report;
            // The archive scan runs beside the build and is joined only
            // AFTER `then` has published the reload: the page must not
            // wait on it. See `rebuild_with_snapshot`.
            let scan = RebuildScan::start(&ws, &dir, &memo, reach.clone());
            // The base is about to be replaced: no resume of it from here
            // until this build's result is recorded.
            if let Some((persister, _)) = &persist {
                persister.write(None);
            }
            let build_started = std::time::SystemTime::now();
            let mut rebuilt_ok = false;
            base.pause_seeds();
            // `None`: superseded. `Some(failed)` otherwise.
            let outcome = rebuild_with_snapshot(&mut ws, scan, &reporter, || build_wasm(&dir, &opts), |built| {
                rebuilt_ok = built.is_ok();
                if is_superseded() {
                    // On disk now, whatever pages run: the base and `ws`
                    // (which `rebuild_with_snapshot` advances once this
                    // returns) describe it, and the restart must reload
                    // onto its own rebuild.
                    if let Ok(a) = built {
                        reload_owed |= a.wasm_changed || premint_any;
                        if a.wasm_changed {
                            signal.base_replaced();
                        }
                        base.rebuilt(a);
                    }
                    return None;
                }
                let finished = |outcome| {
                    reporter.emit(dev_events::DevEvent::BuildFinished {
                        target: TARGET.into(),
                        outcome,
                        ms: started.elapsed().as_millis() as u64,
                    })
                };
                Some(match built.map(|a| {
                    let changed = a.wasm_changed;
                    // Before the generation moves: a page reloading onto
                    // this base must not be handed the patches it holds.
                    if changed {
                        signal.base_replaced();
                    }
                    base.rebuilt(a);
                    changed
                }) {
                    // Reported before the generation moves: see `bump_after`.
                    // A reload owed by a superseded rebuild counts as a change:
                    // its bundle moved even if this build's did not.
                    Ok(changed) if changed || reload_owed => {
                        signal.bump_after(|gen| finished(dev_events::BuildOutcome::Reloaded { gen }));
                        false
                    }
                    // Cargo produced nothing new and the packaging passes were
                    // skipped, so the served bundle is the one the browser
                    // already has. A premint session is the exception: its
                    // `pkg/premint.css` is regenerated from a native dump on
                    // every rebuild and can move without the wasm moving.
                    Ok(_) if !premint_any => {
                        finished(dev_events::BuildOutcome::Unchanged);
                        false
                    }
                    Ok(_) => {
                        signal.bump_after(|gen| {
                            finished(dev_events::BuildOutcome::PremintRefreshed { gen })
                        });
                        false
                    }
                    Err(e) => {
                        finished(dev_events::BuildOutcome::Failed { error: e.to_string() });
                        // The newest good bundle is the superseded rebuild's,
                        // and `ws` already describes it: reload pages onto it.
                        if reload_owed {
                            signal.bump();
                        }
                        true
                    }
                })
            });
            last_build_failed = !rebuilt_ok;
            // A failed rebuild left this base in place: its seeds go on.
            // (A successful one replaced the builder, and its seeds with it.)
            if !rebuilt_ok {
                base.resume_seeds();
            } else if base.artifact.local_packages.is_some() {
                // The workspace was scanned under the previous build's
                // reach; confine it to this one's. A crate this build
                // compiled for the first time is watched as outside until
                // the next rebuild scans it (`Workspace::confine`).
                reach = base.artifact.local_packages.clone();
                if let Some(r) = &reach {
                    ws.confine(&r.all, &r.wasm);
                }
            }
            let Some(failed) = outcome else {
                return superseded(dev_events::SupersededWork::Rebuild);
            };
            if !failed || reload_owed {
                // After the reload is signalled: the page reloads while the
                // base is indexed, rather than the next save waiting on it.
                base.warm(workspace_seeds(&ws), Some(source_probe(&ws)));
            }
            reload_owed = false;

            // The save may have edited a `Cargo.toml` and ADDED a path
            // dependency — and a dependency nobody watches is precisely the
            // silent staleness this watcher exists to prevent, so it must
            // not be reintroduced by a mid-session edit. Only a manifest
            // can move the set, though, and the
            // `cargo metadata` this costs ran serially here before the next
            // save could start, after every rebuild (CrewForge). A forced
            // rebuild re-resolves too: it is how a person asks for a fresh
            // look. The workspace root's manifest and cargo config are not
            // watched (a save there arrives with the next source save), so
            // the question is "did any manifest move", by modification
            // time, not "did this save name one".
            //
            // With the build's own record of what it compiled, the roots
            // come from that and cost no `cargo metadata`.
            let stamp = ManifestStamp::of(&dir, &watch_paths);
            let manifest_moved = stamp != manifests;
            manifests = stamp;
            let fresh = if reach.is_some() {
                session_roots(&dir, reach.as_ref())
            } else if forced || manifest_moved {
                watch_roots(&dir.join("Cargo.toml"))
            } else {
                watch_paths.clone()
            };
            if fresh != watch_paths {
                for path in &watch_paths {
                    let _ = debouncer.unwatch(path);
                }
                if let Some(q) = &queued {
                    q.follow(&fresh);
                }
                for path in &fresh {
                    if let Err(e) = debouncer
                        .watch(path, RecursiveMode::Recursive)
                    {
                        reporter.warn("dev-reload", format!("cannot watch {}: {e}", path.display()));
                    }
                }
                watch_paths = fresh;
                reporter.emit(dev_events::DevEvent::Watching {
                    target: TARGET.into(),
                    roots: display_all(&watch_paths),
                    rewatch: true,
                });
            }

            // A new base: what it was built from, for a resume of it. Its
            // archives were read before the build, so only the inputs
            // outside the workspace's sources are held to the build's
            // start.
            if rebuilt_ok {
                base_inputs = persist.is_some().then(|| {
                    resume::inputs_before(&dir, &watch_paths, &workspace_dirs(&ws), build_started, false)
                }).flatten();
            }

            // No `drain` here either: cargo writes under `target/` and
            // the bundler under `pkg/`, neither watched, so whatever queued
            // during the build is a save — decided next, against the archive
            // `rebuild_with_snapshot` installed from the sources the build
            // started from.
            Attempt::Finished
        });
        // Whatever the save did — patched, rebuilt, failed, superseded —
        // the record now describes what is on disk and what a page loading
        // it is replayed.
        record(&ws, &base, base_inputs.as_ref());
        if !deferred.checks.is_empty() {
            base.settle_for_check();
            for request in std::mem::take(&mut deferred.checks) {
                run_web_check(&dir, &opts, request);
            }
        }
    }
}

/// The modification time of every file that can move the set of local
/// packages the watcher follows: each watched package's `Cargo.toml` (a
/// path dependency added), and in the app's directory and every ancestor
/// a `Cargo.toml` (the workspace root: a member listed), `Cargo.lock` and
/// `.cargo/config.toml` / `.cargo/config` (a `[patch]`). A few `stat`s,
/// where re-resolving is a `cargo metadata`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct ManifestStamp(Vec<(PathBuf, Option<std::time::SystemTime>)>);

impl ManifestStamp {
    fn of(dir: &Path, watch_paths: &[PathBuf]) -> Self {
        let mut files: Vec<PathBuf> =
            watch_paths.iter().filter(|p| p.file_name().is_some_and(|n| n == "Cargo.toml")).cloned().collect();
        for d in dir.ancestors() {
            for f in ["Cargo.toml", "Cargo.lock", ".cargo/config.toml", ".cargo/config"] {
                files.push(d.join(f));
            }
        }
        files.sort();
        files.dedup();
        Self(
            files
                .into_iter()
                .map(|f| {
                    let t = std::fs::metadata(&f).and_then(|m| m.modified()).ok();
                    (f, t)
                })
                .collect(),
        )
    }
}

/// Whether `IDEALYST_HOTPATCH_NO_SEED` (its value, if set) leaves the
/// background seed on. Only a non-empty value other than `0` turns it
/// off: a wrapper script that exports the variable EMPTY meant "not
/// set", and reading that as "off" silently cost the first save its warm
/// cache.
fn seeding_enabled(no_seed: Option<std::ffi::OsString>) -> bool {
    !no_seed.is_some_and(|v| !v.is_empty() && v != "0")
}

/// Every crate of the workspace, as the background replay seeds after a
/// base build, each keyed by its sources as scanned so a patch that
/// carries it unchanged reuses the seed's objects.
///
/// The app crate first (every patch replays or carries it), then the
/// crates the most edits would re-emit: a crate is in the patch of an
/// edit to itself or to any workspace crate it depends on, so the more of
/// those it depends on, the sooner it is needed. Ties by name, so the
/// order is stable.
fn workspace_seeds(ws: &dev_overlay::Workspace) -> Vec<build_web::hotpatch_build::PatchCrate> {
    let reach = |pkg: &str| -> usize {
        let mut seen: BTreeSet<&str> = BTreeSet::new();
        let mut stack = vec![pkg];
        while let Some(p) = stack.pop() {
            for d in ws.crates.get(p).map(|c| &c.deps).into_iter().flatten() {
                if seen.insert(d.as_str()) {
                    stack.push(d.as_str());
                }
            }
        }
        seen.len()
    };
    let mut order: Vec<(&str, bool, usize)> =
        ws.crates.keys().map(|p| (p.as_str(), *p == ws.tip, reach(p))).collect();
    order.sort_by(|a, b| b.1.cmp(&a.1).then(b.2.cmp(&a.2)).then(a.0.cmp(b.0)));
    order
        .into_iter()
        .filter_map(|(p, _, _)| {
            Some(build_web::hotpatch_build::PatchCrate::carried(ws.crate_name(p)?.to_string(), ws.source_key(p)))
        })
        .collect()
}

/// Each workspace crate's current source key on disk, by rustc crate
/// name — what a seed checks before and after it runs, so its digests
/// become a crate's baseline only when it compiled the base's sources
/// (`WasmPatchBuilder::with_source_probe`). Reads the crate's files: a
/// background cost, paid by the seed threads.
fn source_probe(ws: &dev_overlay::Workspace) -> build_web::hotpatch_build::SourceProbe {
    let dirs: BTreeMap<String, PathBuf> = ws
        .crates
        .iter()
        .filter_map(|(p, c)| Some((ws.crate_name(p)?.to_string(), c.dir.clone())))
        .collect();
    Arc::new(move |crate_name: &str| {
        let dir = dirs.get(crate_name)?;
        dev_overlay::archive::read_crate(dir).ok().map(|s| s.build_key())
    })
}

/// What the loop does next with a save [`handle_save`] looked at.
#[derive(Debug)]
enum Handled {
    /// Patched, or nothing to do.
    Done,
    /// Rebuild; the reason is already logged.
    Rebuild,
    /// A newer save overtook it before anything reached a page: nothing
    /// was pushed and the archives did not move.
    Superseded(dev_events::SupersededWork),
}

/// Why a hot patch was not built.
#[derive(Debug)]
enum PatchFailure {
    /// It could not be: the loop rebuilds, and says why.
    Failed(String),
    /// A newer save overtook it; its replays were killed.
    Superseded,
}

impl From<String> for PatchFailure {
    fn from(why: String) -> Self {
        PatchFailure::Failed(why)
    }
}

/// A built hot patch, as the loop pushes and reports it. Its steps are
/// not here: [`handle_save`] collected them as they ended.
struct PatchEvent {
    json: String,
    redirected: usize,
    crates: Vec<dev_events::CrateTiming>,
    skipped: Vec<String>,
    bytes: u64,
}

/// Where a hot patch's builder hands each step as it ends.
type OnStep<'a> = &'a dyn Fn(&'static str, Duration);

/// A hot patch's steps. Each is reported as a `patch_step` when it ends,
/// so a patch that is superseded or fails still says where its time went,
/// and kept for the `patch_built` that lists them all.
struct PatchSteps<'a> {
    reporter: &'a dev_events::Reporter,
    done: std::cell::RefCell<Vec<dev_events::Timing>>,
}

impl<'a> PatchSteps<'a> {
    fn new(reporter: &'a dev_events::Reporter) -> Self {
        Self { reporter, done: Default::default() }
    }

    fn push(&self, name: &'static str, took: Duration) {
        let step = dev_events::Timing::new(name, took);
        self.reporter.emit(dev_events::DevEvent::PatchStep {
            target: TARGET.into(),
            step: step.name.clone(),
            ms: step.ms,
        });
        self.done.borrow_mut().push(step);
    }

    fn take(&self) -> Vec<dev_events::Timing> {
        std::mem::take(&mut self.done.borrow_mut())
    }
}

/// Decide a save and apply it if it can be patched: an overlay patch, or
/// a hot patch built by `build_patch`. Anything else is `Rebuild`.
///
/// `superseded` is asked right before anything reaches a page (and the
/// patch builder asks it throughout, killing its replays): when a newer
/// save has arrived, nothing is pushed, the archives stay where they were,
/// and the answer is `Superseded` — the caller restarts on the union.
///
/// After a hot patch the archives of the crates the save EDITED are
/// replaced with a scan of their sources as read just before the patch
/// started (a carried crate's sources did not move, and its archive
/// already says so). Read before, scanned alongside the compile: a scan
/// of CrewForge's app crate is 3.4 s, and one taken after the patch
/// described any save made meanwhile as already applied, so that save
/// was decided "unchanged" and never reached the page.
fn handle_save(
    ws: &mut dev_overlay::Workspace,
    dir: &Path,
    memo: &dev_overlay::ScanMemo,
    saved: &[dev_overlay::SavedFile],
    premint: bool,
    signal: &ReloadSignal,
    reporter: &dev_events::Reporter,
    build_patch: &mut dyn FnMut(
        &[build_web::hotpatch_build::PatchCrate],
        OnStep<'_>,
    ) -> std::result::Result<PatchEvent, PatchFailure>,
    superseded: &(dyn Fn() -> bool + Sync),
) -> Handled {
    let started = std::time::Instant::now();
    let decided = |decision| {
        reporter.emit(dev_events::DevEvent::Decided { target: TARGET.into(), decision })
    };
    match escalate::decide(ws, signal, reporter, saved, premint) {
        dev_overlay::WorkspaceDecision::Patch(patches) => {
            let count = patches.len();
            decided(dev_events::Decision::Overlay { sites: count });
            let mut payloads = Vec::with_capacity(count);
            for patch in &patches {
                match serde_json::to_string(&overlay_decide::wire_payload(patch)) {
                    Ok(json) => payloads.push(json),
                    Err(e) => reporter.error("dev-reload", format!("cannot encode patch: {e}")),
                }
            }
            // Deciding took milliseconds, but a batch can land in them.
            if superseded() {
                return Handled::Superseded(dev_events::SupersededWork::Overlay);
            }
            ws.advance(saved);
            // Reported BEFORE the push: the page acks as soon as the patch
            // reaches it, and an ack must never precede the push it acks
            // in the session's order.
            reporter.emit(dev_events::DevEvent::OverlayPushed {
                target: TARGET.into(),
                sites: count,
                ms: started.elapsed().as_millis() as u64,
            });
            for json in payloads {
                signal.push_patch(json);
            }
            Handled::Done
        }
        dev_overlay::WorkspaceDecision::Unchanged if !saved.is_empty() => {
            decided(dev_events::Decision::Unchanged);
            Handled::Done
        }
        dev_overlay::WorkspaceDecision::Unchanged => {
            // Nothing the archives describe was saved (a deleted file, a
            // path under no crate): rebuilding is the only honest answer.
            decided(dev_events::Decision::Rebuild { reason: None });
            Handled::Rebuild
        }
        dev_overlay::WorkspaceDecision::HotPatch(plan) => {
            // A body edit: new CODE, which the overlay cannot carry.
            // Build a wasm patch and send it, so the page swaps the
            // function bodies and rebuilds its tree without losing what
            // is on screen.
            //
            // Any failure falls through to a rebuild, which is always
            // correct. A patch that half-applies would leave the page
            // running code the source no longer describes, with nothing
            // to say so.
            let crates = patch_crates(ws, &plan);
            decided(dev_events::Decision::HotPatch {
                crates: crates.iter().map(|c| c.crate_name.clone()).collect(),
                files: plan.files.clone(),
            });
            let read = ws.read_sources(plan.edited.iter().map(String::as_str));
            let tip = ws.tip.clone();
            let steps = PatchSteps::new(reporter);
            steps.push("decide", started.elapsed());
            let on_step = |name: &'static str, took: Duration| steps.push(name, took);
            // The scan stops when the patch does. The replays are killed
            // within milliseconds of a newer save, but the join below used
            // to wait out the whole crate's scan first — 1.4 s on
            // CrewForge's projects crate, on every save its editor
            // reported twice — before the restart could begin. A cancelled
            // scan yields `None` and writes nothing.
            let (built, scanned) = std::thread::scope(|scope| {
                // Through the session's memo: only the files the save
                // moved are scanned again (`archive::scan_sources_reusing`);
                // the whole app crate was 3.4 s on CrewForge.
                let scan = scope.spawn(|| {
                    dev_overlay::Workspace::scan_read_reusing(dir, &tip, read, superseded, memo)
                });
                let built = build_patch(&crates, &on_step);
                // Usually done during the compile; a patch that outran it
                // (a small crate's, or one that failed early) waits here.
                let joining = std::time::Instant::now();
                let scanned = scan.join().expect("the archive scan panicked");
                let waited = joining.elapsed();
                if waited >= Duration::from_millis(1) {
                    steps.push("scan-wait", waited);
                }
                (built, scanned)
            });
            match built {
                // Built, but from sources a newer save has already moved:
                // never pushed. The archives stay put, so the restart
                // decides the union against what the page runs.
                Ok(_) | Err(PatchFailure::Superseded) if superseded() => {
                    Handled::Superseded(dev_events::SupersededWork::HotPatch)
                }
                // Killed, but the burst hit its limit between the kill and
                // the check above: still nothing to push, so restart.
                Err(PatchFailure::Superseded) => {
                    Handled::Superseded(dev_events::SupersededWork::HotPatch)
                }
                Ok(event) => {
                    // `superseded` never goes back to false (a save that
                    // arrived stays arrived), and it was false just above,
                    // so it was false every time the scan asked.
                    let scanned = scanned.expect("a scan is only cancelled once the patch is superseded");
                    let installing = std::time::Instant::now();
                    ws.install(scanned);
                    ws.note_patched(&plan);
                    steps.push("install", installing.elapsed());
                    // Before the push, for the reason the overlay arm gives.
                    reporter.emit(dev_events::DevEvent::PatchBuilt {
                        target: TARGET.into(),
                        files: plan.files.clone(),
                        crates: event.crates,
                        redirected: event.redirected,
                        steps: steps.take(),
                        skipped: event.skipped,
                        bytes: event.bytes,
                        ms: started.elapsed().as_millis() as u64,
                    });
                    signal.push_hot_patch(event.json);
                    Handled::Done
                }
                Err(PatchFailure::Failed(why)) => {
                    reporter.emit(dev_events::DevEvent::PatchFailed {
                        target: TARGET.into(),
                        files: plan.files.clone(),
                        reason: why,
                    });
                    Handled::Rebuild
                }
            }
        }
        dev_overlay::WorkspaceDecision::Rebuild(why) => {
            decided(dev_events::Decision::Rebuild { reason: Some(why.to_string()) });
            Handled::Rebuild
        }
    }
}

/// Why this save must build whatever its files say, if it must.
///
/// `last_build_failed`: a save is decided from its OWN files against the
/// archives, and a failed build leaves the archives alone and names none of
/// the files it failed on anywhere else. So a save that only restores a file
/// to its built text, or only moves server code, reads as "unchanged" while
/// the failed save's other files have never been built, and the page runs
/// the old code with no error showing.
fn owed_rebuild(
    stale_hit: bool,
    reload_owed: bool,
    last_build_failed: bool,
    undescribed: bool,
) -> Option<&'static str> {
    if undescribed {
        Some("a file the archives cannot describe changed (a manifest, a non-Rust file, or a deleted file)")
    } else if last_build_failed {
        Some("the last build failed, so the page does not have the sources it was building")
    } else if stale_hit {
        Some("saved while the first build ran, so the served bundle may not have it")
    } else if reload_owed {
        Some("a newer save superseded the rebuild in flight, whose bundle no page has loaded yet")
    } else {
        None
    }
}

/// Run a rebuild and, if it succeeds, install the workspace it compiled:
/// re-read from `cargo metadata` (the save may have moved the workspace
/// itself), which also forgets every crate an earlier patch carried, and
/// scanned from the sources as read just before the build started — for
/// the reason [`handle_save`] gives. `scan` is that read and scan,
/// already running ([`RebuildScan::start`]).
///
/// `then` gets the build's result BEFORE the scan is waited for: it is
/// where the caller publishes the reload, and the page must not wait on
/// the scan (on a 32-crate workspace, joining it first held the reload
/// ~7 s past a 6 s build). The scan describes the build for the NEXT save's decision, which is the
/// only thing that needs it — and the loop takes no save until this
/// returns, so no decision is made against a half-installed workspace.
///
/// A FAILED rebuild leaves the archives alone. The page still runs the
/// old build (and any patches on it), and an archive advanced to the
/// failed source would decide the next save against code that never ran:
/// a shape edit that failed to compile, then a body-only fix to it, was
/// a "body-only" hot patch over a base that never had the new shape.
fn rebuild_with_snapshot<T, R>(
    ws: &mut dev_overlay::Workspace,
    scan: RebuildScan,
    reporter: &dev_events::Reporter,
    build: impl FnOnce() -> Result<T>,
    then: impl FnOnce(Result<T>) -> R,
) -> R {
    let built = build();
    let ok = built.is_ok();
    let r = then(built);
    let fresh = scan.finish(reporter);
    if ok {
        // The session's choice of tiers outlives the workspace a rebuild
        // re-reads from `cargo metadata`.
        let additive = ws.additive;
        *ws = fresh;
        ws.additive = additive;
    }
    r
}

/// The archive scan a rebuild starts beside its compile: every crate's
/// sources read at the moment the build starts, scanned on a thread of
/// its own. Crates whose sources a memoized scan already covers are not
/// scanned again ([`dev_overlay::ScanMemo`]), so after the first rebuild
/// this is the crates the save touched, not the whole workspace.
struct RebuildScan {
    handle: std::thread::JoinHandle<dev_overlay::Workspace>,
}

/// The stage name a rebuild's archive scan reports under when it outlives
/// the reload (see [`RebuildScan::finish`]).
const ARCHIVE_SCAN_STAGE: &str = "archive-scan";

impl RebuildScan {
    /// `reach` is the PREVIOUS build's (the one now starting has not
    /// reported yet): the scan skips crates it did not compile, and the
    /// caller confines the result to the new build's once it is known.
    fn start(
        ws: &dev_overlay::Workspace,
        dir: &Path,
        memo: &Arc<dev_overlay::ScanMemo>,
        reach: Option<build_web::LocalPackages>,
    ) -> Self {
        let packages: Vec<String> = ws.crates.keys().cloned().collect();
        // Read NOW, on this thread: the archive must describe the sources
        // the build is about to compile, not whatever a save made since.
        let read: BTreeMap<String, Option<dev_overlay::archive::CrateSources>> =
            ws.read_sources(packages.iter().map(String::as_str)).into_iter().collect();
        let dir = dir.to_path_buf();
        let memo = memo.clone();
        Self::spawn(move || {
            let mut fresh = unscanned_workspace(&dir, reach.as_ref());
            // A crate the save just added has not been read yet; it is
            // read now.
            let missing: Vec<String> =
                fresh.crates.keys().filter(|p| !read.contains_key(*p)).cloned().collect();
            let mut all: Vec<_> =
                read.into_iter().filter(|(p, _)| fresh.crates.contains_key(p)).collect();
            all.extend(fresh.read_sources(missing.iter().map(String::as_str)));
            let scanned =
                dev_overlay::Workspace::scan_read_reusing(&dir, &fresh.tip.clone(), all, &|| false, &memo)
                    .expect("a scan that is never cancelled finishes");
            fresh.install(scanned);
            fresh
        })
    }

    fn spawn(scan: impl FnOnce() -> dev_overlay::Workspace + Send + 'static) -> Self {
        let handle = std::thread::Builder::new()
            .name("idealyst-archive-scan".into())
            .spawn(scan)
            .expect("spawn the archive scan thread");
        Self { handle }
    }

    /// Wait for the scan. When it is still running — the reload already
    /// went out, and the next save cannot be decided without it — the
    /// wait is reported as an `archive-scan` stage of the web target, so
    /// a save that lands meanwhile is not left sitting with nothing on
    /// the stream to say why.
    fn finish(self, reporter: &dev_events::Reporter) -> dev_overlay::Workspace {
        if self.handle.is_finished() {
            return self.handle.join().expect("the archive scan panicked");
        }
        reporter.emit(dev_events::DevEvent::StageStarted {
            target: TARGET.into(),
            stage: ARCHIVE_SCAN_STAGE.into(),
        });
        let waited = std::time::Instant::now();
        let fresh = self.handle.join().expect("the archive scan panicked");
        reporter.emit(dev_events::DevEvent::StageFinished {
            target: TARGET.into(),
            stage: ARCHIVE_SCAN_STAGE.into(),
            ms: waited.elapsed().as_millis() as u64,
        });
        fresh
    }
}

/// The paths one watcher batch names.
fn event_paths(
    events: &std::result::Result<
        Vec<notify_debouncer_mini::DebouncedEvent>,
        notify_debouncer_mini::notify::Error,
    >,
) -> Vec<PathBuf> {
    match events {
        Ok(evs) => evs.iter().map(|e| e.path.clone()).collect(),
        Err(_) => Vec::new(),
    }
}

/// The crate's package name, for locating its descriptor archive.
fn dir_package_name(dir: &Path) -> String {
    std::fs::read_to_string(dir.join("Cargo.toml"))
        .ok()
        .and_then(|t| toml::from_str::<toml::Value>(&t).ok())
        .and_then(|m| {
            m.get("package")?.get("name")?.as_str().map(str::to_string)
        })
        .unwrap_or_default()
}

/// Read the changed files the decision needs, each routed to the crate
/// of the workspace that owns it, with its package-relative path.
///
/// Only `.rs` files are read. A path under no known crate is skipped, as
/// is one that no longer reads (a deleted file): with nothing left the
/// decision is `Unchanged` on an empty save, and the caller rebuilds —
/// the right answer for a save the archives cannot describe. A file of a
/// local package OUTSIDE the workspace is kept, so the decision can name
/// it when it rebuilds.
fn read_saved(ws: &dev_overlay::Workspace, paths: &[PathBuf]) -> Vec<dev_overlay::SavedFile> {
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for path in paths {
        let (package, relative) = match ws.route(path) {
            dev_overlay::Route::Crate { package, relative }
            | dev_overlay::Route::Outside { package, relative } => (package, relative),
            dev_overlay::Route::Unknown | dev_overlay::Route::NotBuilt { .. } => continue,
        };
        if !seen.insert((package.clone(), relative.clone())) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(path) else { continue };
        out.push(dev_overlay::SavedFile {
            package,
            file: overlay_decide::ChangedFile { path: relative, text },
        });
    }
    out
}

/// The first saved path the decision cannot judge from the archives: one
/// routed to no crate's `.rs` sources (a `Cargo.toml`, `Cargo.lock`, cargo
/// config, a non-Rust file under `src/`), or one that no longer reads (a
/// deleted file). [`read_saved`] skips such a path, so a batch naming it
/// beside an `.rs` file whose bytes the archive already has would be
/// decided `Unchanged` and never built. Its presence makes the save a
/// rebuild, the answer it already gets when it is saved alone. Scratch
/// files ([`saved_paths`]) and files of crates the build never compiled
/// (dropped by [`drop_not_built`] first) are not saves.
fn undescribed_change(ws: &dev_overlay::Workspace, paths: &[PathBuf]) -> Option<PathBuf> {
    saved_paths(paths).into_iter().find(|p| match ws.route(p) {
        dev_overlay::Route::Crate { .. } | dev_overlay::Route::Outside { .. } => !p.is_file(),
        dev_overlay::Route::Unknown => true,
        dev_overlay::Route::NotBuilt { .. } => false,
    })
}

/// Remove from `paths` every file of a crate the served base's build did
/// not compile ([`dev_overlay::Route::NotBuilt`]); return those files, for
/// the log.
fn drop_not_built(ws: &dev_overlay::Workspace, paths: &mut Vec<PathBuf>) -> Vec<String> {
    let mut dropped = Vec::new();
    paths.retain(|p| match ws.route(p) {
        dev_overlay::Route::NotBuilt { package } => {
            let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            dropped.push(format!("{package}/{name}"));
            false
        }
        _ => true,
    });
    dropped.sort();
    dropped.dedup();
    dropped
}

/// The builder's view of a plan: each crate to re-emit by rustc crate
/// name, with the source key its objects must match to be reused.
fn patch_crates(
    ws: &dev_overlay::Workspace,
    plan: &dev_overlay::HotPatchPlan,
) -> Vec<build_web::hotpatch_build::PatchCrate> {
    plan.replay
        .iter()
        .map(|package| {
            let name = ws.crate_name(package).unwrap_or(package.as_str()).to_string();
            let key = plan.source_keys.get(package).cloned();
            let additive = plan.added.contains_key(package) || ws.added_since_base(package);
            if plan.edited.contains(package) {
                build_web::hotpatch_build::PatchCrate::new(name, key).with_additions(additive)
            } else {
                build_web::hotpatch_build::PatchCrate::carried(name, key).with_additions(additive)
            }
        })
        .collect()
}

/// The paths a save is reported as: each once, without an editor's
/// scratch files. Editors and tools write beside the file they save — a
/// `.name.swp`, an `.!12345!name.rs` from `sed -i`, a `name.rs~` backup —
/// and the watcher sees those too; naming them in "what changed" says
/// nothing about the save. The decision still reads every path (it skips
/// what it cannot route); this only shapes the report.
fn saved_paths(paths: &[PathBuf]) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    for p in paths {
        let Some(name) = p.file_name().and_then(|n| n.to_str()) else { continue };
        if dev_events::is_scratch_file(name) {
            continue;
        }
        if !out.contains(p) {
            out.push(p.clone());
        }
    }
    out
}

/// Whether the paths an attempt collected call for any work.
///
/// No paths and no successful batch is a watcher error: nothing to do.
/// Paths that are ALL scratch files ([`saved_paths`] keeps none) are not
/// a save either. That case matters: a temp-and-rename save
/// (`skeleton.rs.tmp.20647.8b2d7e43908b` renamed over `skeleton.rs`, or
/// GNU `sed -i`'s `sedAaNZmz`) can reach the watcher as a batch that names
/// only the temp file, with the renamed file in the next batch. The temp
/// file is gone by the time it is read, so the decision saw an empty save
/// and REBUILT ("nothing the archives describe was saved"); the real
/// file's batch then superseded that rebuild, and the reload it owed
/// forced a second rebuild too. Every agent edit was a full reload and
/// never a hot patch. Skipped here, the renamed file's own batch decides
/// the save.
fn names_work(paths: &[PathBuf], any_ok: bool) -> bool {
    if paths.is_empty() {
        return any_ok;
    }
    !saved_paths(paths).is_empty()
}

/// Paths as event data. The watch set is reported at startup and
/// whenever it changes: a watcher that follows a dependency graph is only
/// trustworthy if you can see what it decided to follow.
fn display_all(paths: &[PathBuf]) -> Vec<String> {
    paths.iter().map(|p| p.display().to_string()).collect()
}

fn drain<T>(rx: &mpsc::Receiver<T>) -> Vec<T> {
    let mut out = Vec::new();
    while let Ok(item) = rx.try_recv() {
        out.push(item);
    }
    out
}

/// What one watcher batch amounts to, once its files have been read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Batch {
    /// At least one saved file's bytes differ from what the watcher last
    /// saw of it (or it no longer reads): a save.
    Save,
    /// Every path is a saved file whose bytes the watcher has already
    /// seen: a duplicate event. Dropped.
    Unchanged,
    /// Not a save — editor scratch files, a watcher error — but still
    /// handed to the loop, as before.
    Other,
}

/// The bytes the watcher last saw of each saved file, as a digest.
///
/// Why: one save can reach the watcher as two batches. CrewForge's
/// devcontainer delivered every save twice, and the second batch — the
/// same bytes — superseded the hot patch the first had started, which
/// then restarted from scratch: "hot patch superseded by a newer save",
/// ~1.5 s lost on every save. A batch that names only files whose content
/// has not moved is not a save, so it supersedes nothing and is not sent.
///
/// Compared against what the WATCHER last saw, not against what the page
/// runs: the attempt reads the files itself after the batch is sent, so
/// it always sees bytes at least as new as these. A batch that observed a
/// half-written file records the partial bytes; the write that completes
/// it then differs and counts, as it must.
#[derive(Default)]
struct SeenContent(HashMap<PathBuf, Option<[u8; 32]>>);

impl SeenContent {
    fn classify(
        &mut self,
        events: &std::result::Result<
            Vec<notify_debouncer_mini::DebouncedEvent>,
            notify_debouncer_mini::notify::Error,
        >,
    ) -> Batch {
        let paths = event_paths(events);
        let saved = saved_paths(&paths);
        if saved.is_empty() {
            return Batch::Other;
        }
        let mut changed = false;
        // Every file is read, not just up to the first change: each
        // digest recorded here is what the next batch compares against.
        for path in &saved {
            changed |= self.moved(path);
        }
        if changed {
            Batch::Save
        } else if paths.iter().all(|p| saved.contains(p)) {
            Batch::Unchanged
        } else {
            Batch::Other
        }
    }

    /// Whether `path`'s bytes differ from the last ones seen, recording
    /// the new ones. A deleted file counts once, as bytes of its own: its
    /// second report is a duplicate like any other. A path that exists but
    /// does not read (a directory) always counts as moved.
    fn moved(&mut self, path: &Path) -> bool {
        use sha2::Digest as _;
        let now = match std::fs::read(path) {
            Ok(bytes) => Some(sha2::Sha256::digest(&bytes).into()),
            Err(_) if path.exists() => {
                self.0.remove(path);
                return true;
            }
            Err(_) => None,
        };
        self.0.insert(path.to_path_buf(), now) != Some(now)
    }
}

/// The saves a watcher has seen: how many, and when the recent ones
/// arrived. Written by the watcher thread, read by the work in flight.
#[derive(Default)]
struct SaveLog(Mutex<SaveLogInner>);

#[derive(Default)]
struct SaveLogInner {
    count: u64,
    /// `(save number, arrival)` for the last [`SAVE_LOG_LEN`] saves.
    recent: std::collections::VecDeque<(u64, std::time::Instant)>,
}

/// How many arrivals [`SaveLog`] remembers. Only the FIRST save after an
/// attempt's snapshot is ever looked up; one that has scrolled out is
/// older than this many saves since, which a supersession check treats
/// as early (see [`Supersede::is_superseded`]).
const SAVE_LOG_LEN: usize = 64;

impl SaveLog {
    fn record(&self) {
        let mut log = self.0.lock().unwrap_or_else(|p| p.into_inner());
        log.count += 1;
        let n = log.count;
        log.recent.push_back((n, std::time::Instant::now()));
        if log.recent.len() > SAVE_LOG_LEN {
            log.recent.pop_front();
        }
    }

    fn count(&self) -> u64 {
        self.0.lock().unwrap_or_else(|p| p.into_inner()).count
    }

    /// When save number `n` arrived, if it is recent enough to be known.
    fn arrived(&self, n: u64) -> Option<std::time::Instant> {
        let log = self.0.lock().unwrap_or_else(|p| p.into_inner());
        log.recent.iter().find(|(m, _)| *m == n).map(|(_, at)| *at)
    }
}

/// The saves a `--no-watch` session holds back ([`BuildOptions::no_watch`]):
/// the paths every batch named, until a rebuild request takes them.
///
/// A request also takes what the disk holds that no batch has named yet
/// ([`Self::take`]): see [`dev_events::disk_stamps`].
#[derive(Clone, Default)]
struct Queued {
    held: Arc<Mutex<Vec<PathBuf>>>,
    /// The watcher's own record. A save taken from the disk is recorded here,
    /// so its late event is a duplicate rather than a queued save.
    seen: Arc<Mutex<SeenContent>>,
    disk: Arc<Mutex<dev_events::disk_stamps::DiskStamps>>,
}

impl Queued {
    /// A queue for a watcher that filters its batches through `seen`.
    fn seeing(seen: Arc<Mutex<SeenContent>>) -> Self {
        Self { seen, ..Self::default() }
    }

    /// The roots [`Self::take`] looks under. Called BEFORE they are watched,
    /// so a save from here on is either reported by the watcher or found
    /// there. Starting a watch can block (macOS FSEvents registers the stream
    /// with `fseventsd`, measured at over 500 ms), and the stream misses a
    /// save made before it is registered; recorded after the watch, that save
    /// would also be in the record, and a request would call it unchanged.
    /// No test here can land a save inside a watch's start; dev-server's
    /// `regression_under_no_watch_a_save_while_the_watch_starts_is_taken_by_the_next_request`
    /// pins the same ordering on its change loop.
    fn follow(&self, roots: &[PathBuf]) {
        self.disk.lock().unwrap_or_else(|p| p.into_inner()).follow(roots);
    }

    /// Hold a batch back. Says so — `change_detected` opens the target's
    /// episode in every status view, and a log line says what to do — and
    /// returns `false` for a batch that names no work (only an editor's
    /// scratch files, or a watcher error), which is not queued.
    fn hold(&self, paths: Vec<PathBuf>, ok: bool, target: &str, reporter: &dev_events::Reporter) -> bool {
        if !names_work(&paths, ok) {
            return false;
        }
        let total = {
            let mut q = self.held.lock().unwrap_or_else(|p| p.into_inner());
            for p in paths {
                if !q.contains(&p) {
                    q.push(p);
                }
            }
            q.clone()
        };
        reporter.emit(dev_events::DevEvent::ChangeDetected {
            target: target.into(),
            paths: display_all(&saved_paths(&total)),
            crates: Vec::new(),
            folded: 0,
        });
        reporter.log(
            format!("dev-reload {target}"),
            format!(
                "{} file(s) changed and queued (--no-watch); a rebuild request applies them",
                saved_paths(&total).len()
            ),
        );
        true
    }

    /// Everything held back and everything the disk has moved to since the
    /// last take, emptying the queue. A file whose bytes the watcher has
    /// already seen is not new: it is held, or a request already took it.
    ///
    /// The watcher holds `seen` from classifying a batch until the batch is
    /// held, so a file cannot be judged seen here while its batch is still on
    /// its way into `held`.
    fn take(&self) -> Vec<PathBuf> {
        let mut seen = self.seen.lock().unwrap_or_else(|p| p.into_inner());
        let moved = self.disk.lock().unwrap_or_else(|p| p.into_inner()).moved();
        let mut held = self.held.lock().unwrap_or_else(|p| p.into_inner());
        for path in moved {
            if seen.moved(&path) && !held.contains(&path) {
                held.push(path);
            }
        }
        std::mem::take(&mut *held)
    }
}

/// What a `--no-watch` loop runs for a message that reached its inbox.
/// Saves never do (the watcher holds them in `queued`); a rebuild request
/// becomes the saves it finds ([`Queued::take`]) as ONE save, decided like
/// any other — or, with none, stays a forced rebuild. Without `--no-watch`
/// every message is its own.
fn release(msg: WatchMsg, queued: Option<&Queued>) -> Vec<WatchMsg> {
    match (msg, queued) {
        (WatchMsg::Rebuild(request), Some(q)) => {
            let held = q.take();
            if held.is_empty() {
                vec![WatchMsg::Rebuild(request)]
            } else {
                std::iter::once(WatchMsg::Paths(held)).chain(request.map(WatchMsg::Request)).collect()
            }
        }
        (msg, _) => vec![msg],
    }
}

/// Hand a watcher batch to its loop, and log it if it is a save.
///
/// Sent BEFORE it is logged. [`run_save`] snapshots the count before it
/// drains the channel, so a count that moved past its snapshot always
/// means a batch that is in the channel (or already drained): never a
/// save the work in flight cannot see and yet is not superseded by.
/// Logging first could let a save land between the drain and the send,
/// after the snapshot, and its result would be applied without it.
fn notify_save<M>(tx: &mpsc::Sender<M>, saves: &SaveLog, save: bool, msg: M) {
    let _ = tx.send(msg);
    if save {
        saves.record();
    }
}

/// Whether the work for one save has been overtaken by a newer save.
///
/// Handed to the work itself, which asks it while it runs (a hot patch's
/// replays are killed the moment it says yes) and once more right before
/// its result would reach a page.
#[derive(Clone)]
pub struct Supersede {
    saves: Arc<SaveLog>,
    /// The save count when this attempt drained its batches.
    seen: u64,
    /// When the burst's first batch arrived: a save that arrives later
    /// than [`MAX_COALESCE_MS`] past it supersedes nothing.
    burst_started: std::time::Instant,
    limit: Duration,
}

impl Supersede {
    /// A newer save arrived since this attempt started, and it arrived
    /// while the burst was young enough that restarting beats applying.
    ///
    /// Judged by when the save ARRIVED, not by when this is asked: a
    /// rebuild runs longer than the limit, and a save made 300 ms into it
    /// must still keep its (by then stale) result off the page. Asked at
    /// the end, "is the burst still young" would say no, and it did — the
    /// first cut applied the stale rebuild and reloaded twice.
    ///
    /// This still bounds the restarts: an attempt that starts after the
    /// limit can only be overtaken by saves that arrive after it, which
    /// supersede nothing, so it is applied.
    pub fn is_superseded(&self) -> bool {
        if self.saves.count() == self.seen {
            return false;
        }
        match self.saves.arrived(self.seen + 1) {
            Some(at) => at < self.burst_started + self.limit,
            // Scrolled out of the log: older than `SAVE_LOG_LEN` saves
            // since this attempt started, so it arrived early on.
            None => true,
        }
    }
}

/// How one attempt at a save ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Attempt {
    /// Applied, failed, or nothing to do: the save is over.
    Finished,
    /// A newer save overtook it and nothing reached a page. Start over on
    /// the union of every batch since the burst began.
    Superseded,
}

/// Run one save to its end, starting over whenever a newer save
/// overtakes the work in flight.
///
/// `first` is the batch that woke the loop. Each attempt drains whatever
/// else has arrived and is handed EVERY batch since the burst began — the
/// union, so a file only an earlier batch named is still part of the save
/// — plus the [`Supersede`] token it must consult before applying
/// anything. Reading the files happens inside the attempt, so a restart
/// sees their final contents.
///
/// The work starts the moment a batch arrives; there is no quiet window
/// (see [`MAX_COALESCE_MS`] for what that cost and why this replaces it).
/// Generic over the message and the attempt so the policy is testable
/// against a plain channel and fake builds — the loops themselves are
/// infinite and own a real filesystem watcher.
fn run_save<M>(
    rx: &mpsc::Receiver<M>,
    saves: &Arc<SaveLog>,
    first: Vec<M>,
    limit: Duration,
    mut attempt: impl FnMut(&[M], &Supersede) -> Attempt,
) {
    let burst_started = std::time::Instant::now();
    let mut batches = first;
    loop {
        // Snapshot BEFORE the drain: see `notify_save`.
        let token = Supersede { saves: saves.clone(), seen: saves.count(), burst_started, limit };
        batches.extend(drain(rx));
        if attempt(&batches, &token) == Attempt::Finished {
            return;
        }
    }
}

/// Spawn a watcher on `paths` that runs `on_change` for each
/// debounced event batch, and bumps `signal` after each successful
/// call so connected browsers reload. Used by paths that aren't the
/// full wasm rebuild — the icon-source watcher in `cmd::dev`, which
/// re-runs `icon_gen::sync_web_icons` when the project's SVG/PNG
/// changes, and a full-stack project's server.
///
/// `label` appears in `[dev-reload <label>]` log lines so the user
/// can tell which watcher fired. Failed callbacks log to stderr but
/// don't bump the signal (or kill the thread) — the next change
/// re-tries.
///
/// A callback returning [`Rebuilt::Unchanged`] also leaves the signal
/// alone: it ran fine, it just produced the same artifact, so waking
/// consumers would be pure churn (see [`Rebuilt`]).
pub fn start_watch<F>(
    paths: Vec<PathBuf>,
    signal: Arc<ReloadSignal>,
    label: &'static str,
    reporter: dev_events::Reporter,
    on_change: F,
) -> Result<JoinHandle<()>>
where
    F: FnMut() -> Result<Rebuilt> + Send + 'static,
{
    start_watch_with(paths, signal, label, reporter, false, on_change).map(|(handle, _)| handle)
}

/// A way into a [`start_watch_with`] watcher's loop from outside it.
#[derive(Clone)]
pub struct WatchControl {
    tx: mpsc::Sender<WatchMsg>,
}

impl WatchControl {
    /// Run the watcher's callback now, as if a save had needed it — or,
    /// under `--no-watch`, apply the saves it has queued. `false` when
    /// the watcher is gone.
    pub fn request_rebuild(&self) -> bool {
        self.tx.send(WatchMsg::Rebuild(None)).is_ok()
    }

    /// [`Self::request_rebuild`], for session request `request`; see
    /// [`ReloadSignal::request_rebuild_numbered`].
    pub fn request_rebuild_numbered(&self, request: u64) -> bool {
        self.tx.send(WatchMsg::Rebuild(Some(request))).is_ok()
    }

    /// Run `job` on the watcher's thread between saves: not a save, so it
    /// neither takes what a `--no-watch` queue holds nor wakes anyone. `false`
    /// when the watcher is gone.
    pub fn run_between_saves(&self, job: QueuedJob) -> bool {
        self.tx.send(WatchMsg::Job(job)).is_ok()
    }
}

/// [`start_watch`], with `--no-watch` ([`BuildOptions::no_watch`]: saves
/// are queued until a rebuild request), and the handle that requests one.
pub fn start_watch_with<F>(
    paths: Vec<PathBuf>,
    signal: Arc<ReloadSignal>,
    label: &'static str,
    reporter: dev_events::Reporter,
    no_watch: bool,
    on_change: F,
) -> Result<(JoinHandle<()>, WatchControl)>
where
    F: FnMut() -> Result<Rebuilt> + Send + 'static,
{
    start_watch_patching(paths, signal, label, reporter, no_watch, |_: &[PathBuf], _: &Supersede| Patched::Rebuild, on_change)
}

/// What a [`start_watch_patching`] patch step did with a save.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Patched {
    /// Applied in place: the save is over, nothing is rebuilt or woken.
    /// The step has reported it.
    Applied,
    /// Not patchable, or the patch failed (the step said why): build.
    Rebuild,
    /// A newer save overtook it before anything was applied: start over
    /// on the union of the saves.
    Superseded,
}

/// [`start_watch_with`], offering each save to `patch` before building.
///
/// `patch` gets the saved paths and the save's supersession token, and
/// runs after `change_detected` and BEFORE `build_started`, so a save it
/// applies never shows as a build. A rebuild request with no saves behind
/// it (`r`, a session request) and a save that owes consumers a wake-up
/// skip it and build. Under `--no-watch` a request that releases queued
/// saves is those saves, and offers them like any other. The full-stack
/// server's watcher uses it for its in-place patches.
pub fn start_watch_patching<F, P>(
    paths: Vec<PathBuf>,
    signal: Arc<ReloadSignal>,
    label: &'static str,
    reporter: dev_events::Reporter,
    no_watch: bool,
    mut patch: P,
    mut on_change: F,
) -> Result<(JoinHandle<()>, WatchControl)>
where
    F: FnMut() -> Result<Rebuilt> + Send + 'static,
    P: FnMut(&[PathBuf], &Supersede) -> Patched + Send + 'static,
{
    let (tx, rx) = mpsc::channel::<WatchMsg>();
    let control = WatchControl { tx: tx.clone() };
    let handle = thread::Builder::new()
        .name(format!("idealyst-watch-{label}"))
        .spawn(move || {
            let saves = Arc::new(SaveLog::default());
            let counted = saves.clone();
            // The bundle watcher's two filters (see `watch_loop`):
            // a batch that repeats bytes already seen is dropped here, and
            // one naming only scratch files is no work below. Without them
            // a temp-then-rename save starts a full server build on the
            // temp file's batch, then another for the real save.
            let seen = Arc::new(Mutex::new(SeenContent::default()));
            let queued: Option<Queued> = no_watch.then(|| Queued::seeing(seen.clone()));
            let holds = queued.clone();
            let hold_reporter = reporter.clone();
            let debouncer = match new_debouncer(Duration::from_millis(DEBOUNCE_MS), move |r| {
                // Held to the end of the batch: see `Queued::take`.
                let mut seen = seen.lock().unwrap_or_else(|p| p.into_inner());
                match seen.classify(&r) {
                    Batch::Unchanged => {}
                    _ if holds.is_some() => {
                        let q = holds.as_ref().expect("checked");
                        q.hold(event_paths(&r), r.is_ok(), label, &hold_reporter);
                    }
                    Batch::Save => notify_save(&tx, &counted, true, WatchMsg::Fs(r)),
                    Batch::Other => notify_save(&tx, &counted, false, WatchMsg::Fs(r)),
                }
            }) {
                Ok(d) => d,
                Err(e) => {
                    reporter.error(format!("dev-reload {label}"), format!("watcher init failed: {e}"));
                    return;
                }
            };
            if let Some(q) = &queued {
                q.follow(&paths);
            }
            // Watch each path non-recursively first — the typical
            // case is a handful of asset files, not directories.
            // The watcher silently tolerates a missing path (the
            // user can add an icon mid-session and the next regen
            // hits a different code path).
            for path in &paths {
                let mode = if path.is_dir() {
                    RecursiveMode::Recursive
                } else {
                    RecursiveMode::NonRecursive
                };
                if let Err(e) = debouncer.watch(path, mode) {
                    reporter.warn(
                        format!("dev-reload {label}"),
                        format!("cannot watch {}: {e}", path.display()),
                    );
                }
            }
            reporter.emit(dev_events::DevEvent::Watching {
                target: label.into(),
                roots: display_all(&paths),
                rewatch: false,
            });
            reporter.emit(dev_events::DevEvent::WatcherReady { target: label.into() });

            // A superseded run that CHANGED the artifact left it changed on
            // disk without waking anyone; the run that finally finishes the
            // save must wake consumers even if it changes nothing more.
            let mut owed = false;
            // A patch covers its own save; the failed build's other files
            // need a build (see `owed_rebuild`).
            let mut last_build_failed = false;
            while let Ok(msg) = rx.recv() {
                let mut first = release(msg, queued.as_ref());
                first.extend(drain(&rx));
                let mut deferred = Deferred::default();
                deferred.note(&first);
                if only_deferred(&first) {
                    deferred.jobs.iter().for_each(|job| job());
                    continue;
                }
                if first.iter().all(|m| matches!(m, WatchMsg::Fs(Err(_)))) {
                    continue;
                }
                // Saves a retried patch took from the `--no-watch` queue.
                let mut retaken: Vec<PathBuf> = Vec::new();
                run_save(&rx, &saves, first, Duration::from_millis(MAX_COALESCE_MS), |batches, token| {
                    deferred.note(batches);
                    let requests = request_ids(batches);
                    let mut forced = batches.iter().any(|m| matches!(m, WatchMsg::Rebuild(_)));
                    let mut paths: Vec<PathBuf> = retaken.clone();
                    let mut any_ok = !retaken.is_empty();
                    let mut fs_batches = usize::from(!retaken.is_empty());
                    for m in batches {
                        match m {
                            WatchMsg::Fs(r) => {
                                fs_batches += 1;
                                any_ok |= r.is_ok();
                                paths.extend(event_paths(r));
                            }
                            WatchMsg::Paths(p) => {
                                fs_batches += 1;
                                any_ok = true;
                                paths.extend(p.iter().cloned());
                            }
                            WatchMsg::Rebuild(_) | WatchMsg::Request(_) | WatchMsg::Check(_) | WatchMsg::Job(_) => {}
                        }
                    }
                    let folded = fs_batches.saturating_sub(1);
                    // The callback re-runs one whole build, so the paths do
                    // not steer it; they are what a status view shows as the
                    // save (the full-stack server's row, the page's badge).
                    // Only scratch files: the temp half of a temp-and-rename
                    // save, whose real file arrives in its own batch. A run
                    // the last attempt owes a wake-up, or one a rebuild
                    // request asked for, still goes ahead.
                    let work = names_work(&paths, any_ok);
                    // A request whose released saves are no work still asks
                    // for a build, as one with nothing queued does. One that
                    // released real saves IS those saves, and `--no-watch`
                    // has no other way to reach the patch step below.
                    forced |= !requests.is_empty() && !work;
                    if !forced && !owed && !work {
                        return Attempt::Finished;
                    }
                    report_taken(&reporter, label, &requests);
                    if fs_batches > 0 {
                        reporter.emit(dev_events::DevEvent::ChangeDetected {
                            target: label.into(),
                            paths: display_all(&saved_paths(&paths)),
                            crates: Vec::new(),
                            folded,
                        });
                    }
                    if fs_batches > 0 && !forced && !owed && !last_build_failed {
                        match patch(&saved_paths(&paths), token) {
                            Patched::Applied => return Attempt::Finished,
                            // A patch gives up when a source moved under its
                            // replay. Under `--no-watch` that save is in the
                            // queue, not in these batches, so it must be taken
                            // for the retry; one the disk cannot name (no file
                            // moved since the last request) only a build
                            // covers, and retrying would give up forever.
                            Patched::Superseded => match &queued {
                                None => return Attempt::Superseded,
                                Some(q) => {
                                    let more = q.take();
                                    if !more.is_empty() {
                                        retaken.extend(more);
                                        return Attempt::Superseded;
                                    }
                                }
                            },
                            Patched::Rebuild => {}
                        }
                    }
                    reporter.emit(dev_events::DevEvent::BuildStarted {
                        target: label.into(),
                        cause: if fs_batches == 0 {
                            dev_events::BuildCause::Forced
                        } else {
                            dev_events::BuildCause::Save { folded }
                        },
                    });
                    let started = std::time::Instant::now();
                    // Not killed mid-run: the callback is opaque (a cargo
                    // build, an icon regeneration) and writes its artifact
                    // in place. It finishes; a superseded result just never
                    // wakes anyone.
                    let result = on_change();
                    last_build_failed = result.is_err();
                    if token.is_superseded() {
                        owed |= matches!(result, Ok(Rebuilt::Changed));
                        reporter.emit(dev_events::DevEvent::Superseded {
                            target: label.into(),
                            work: dev_events::SupersededWork::Rebuild,
                            ms: started.elapsed().as_millis() as u64,
                        });
                        return Attempt::Superseded;
                    }
                    let finished = |outcome| {
                        reporter.emit(dev_events::DevEvent::BuildFinished {
                            target: label.into(),
                            outcome,
                            ms: started.elapsed().as_millis() as u64,
                        })
                    };
                    match result {
                        // Reported before the generation moves: see `bump_after`.
                        Ok(Rebuilt::Changed) => {
                            signal.bump_after(|gen| finished(dev_events::BuildOutcome::Reloaded { gen }));
                        }
                        Ok(Rebuilt::Unchanged) if owed => {
                            signal.bump_after(|gen| finished(dev_events::BuildOutcome::Reloaded { gen }));
                        }
                        Ok(Rebuilt::Unchanged) => finished(dev_events::BuildOutcome::Unchanged),
                        Err(e) => {
                            finished(dev_events::BuildOutcome::Failed { error: e.to_string() });
                            // The last good artifact is the superseded run's,
                            // which nobody was told about.
                            if owed {
                                signal.bump();
                            }
                        }
                    }
                    owed = false;
                    // No drain: a batch that arrived while the build ran, past
                    // the supersession limit, is the next save.
                    Attempt::Finished
                });
                deferred.jobs.iter().for_each(|job| job());
            }
        })
        .context("spawn watch thread")?;
    Ok((handle, control))
}

/// The cargo target dir a bundle build of `dir` with `opts` compiles into
/// ([`build_web::web_target_dir`]).
pub fn web_target_dir(dir: &Path, opts: &BuildOptions) -> PathBuf {
    build_web::web_target_dir(dir, &to_build_web_options(opts))
}

/// Run one bundle build.
///
/// Returns the whole artifact rather than just "did the wasm move":
/// the hot-patch tier needs the served module's path and the captures
/// directory, and both are decided inside the build. A caller that only
/// wants the reload decision reads `wasm_changed`.
fn build_wasm(dir: &Path, opts: &BuildOptions) -> Result<build_web::BuildArtifact> {
    // Delegate to `build_web::build` — it generates the wrapper,
    // runs wasm-pack against it, and copies `pkg/` into `dir`.
    // Same path `idealyst build web` uses; the dev loop is just
    // "do that, but on debounced file changes".
    build_web::build(dir, to_build_web_options(opts))
}

/// Check `request` of the bundle at `dir`: the session's own cargo build
/// ([`build_web::compile_only`]), reported apart from the session's builds
/// ([`dev_events::check`]). Everything a page can see comes after cargo, and
/// the packaged module carries no record of it, so the next real build finds
/// cargo's module differs from what the passes last ran over and packages it.
fn run_web_check(dir: &Path, opts: &BuildOptions, request: u64) {
    dev_events::check::run(&opts.reporter, TARGET, request, None, |private| {
        let mut web = to_build_web_options(opts);
        web.reporter = private.clone();
        build_web::compile_only(dir, web).map_err(|e| format!("{e:#}"))
    });
}

/// Keep the directory this session's configuration builds in from being
/// retired by a one-off session with other flags
/// ([`build_web::protect_configured_build`]). `None`: the project configures
/// nothing, and any earlier protection is dropped.
pub fn protect_configured_build(dir: &Path, configured: Option<&BuildOptions>, session: &BuildOptions) {
    let session = to_build_web_options(session);
    let configured = configured.map(to_build_web_options);
    build_web::protect_configured_build(dir, configured.as_ref(), &session);
}

/// Map the dev-loop options onto a full `build_web::BuildOptions`.
/// Split out of [`build_wasm`] so the premint/hydrate interaction is
/// unit-testable without running a build.
fn to_build_web_options(opts: &BuildOptions) -> build_web::BuildOptions {
    let premint = opts.premint || opts.premint_only || opts.premint_report;
    build_web::BuildOptions {
        wasm_split: opts.wasm_split,
        hot_patch: opts.hot_patch,
        debuginfo: opts.debuginfo,
        // Dev reload always builds the full vocabulary: the flag is a
        // release-bundle lever, and a dev rebuild that dropped a
        // primitive would panic at mount mid-session.
        primitives: None,
        premint_only: opts.premint_only,
        premint_report: opts.premint_report,
        release: false,
        source: opts.source.clone(),
        user_features: opts.features.clone(),
        // Full-stack standalone-server dev passes a `dist/web` here
        // so the bundle the server serves is restaged each rebuild;
        // the plain dev-http / in-crate paths leave it `None` and
        // get the default pkg-into-project copy.
        bundle_out_dir: opts.bundle_out_dir.clone(),
        // Re-injected on every rebuild because `stage_bundle` copies
        // the project's `index.html` fresh each time.
        robot_relay_url: opts.robot_relay_url.clone(),
        head_script: opts.head_script.clone(),
        runtime_server_url: opts.runtime_server_url.clone(),
        dev_opt: opts.dev_opt,
        gzip: false,
        // Dev rebuilds skip the q11 encode; `.br` siblings are a
        // deploy-artifact concern (`idealyst build --web --release`).
        brotli: false,
        // Dev keeps panic messages — stripping them is a
        // production-only `idealyst build --web --strip-panics` thing.
        strip_panics: false,
        // Dev-loop builds support `dev --ssr` hand-offs — EXCEPT under
        // premint, which cannot combine with SSR adoption (the SSR HTML
        // carries live-minted classes, the hydrating client stamps
        // preminted ones; `build_web` refuses the pair). A premint dev
        // session trades the SSR hand-off for exercising the real
        // premint attach paths.
        hydrate: !premint,
        // Dev-loop builds skip data pruning — iteration speed
        // beats bundle size, and the heuristic adds a pass per
        // rebuild.
        prune_dead_data_min: None,
        premint,
        reporter: opts.reporter.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    /// A served base that indexes: one function in an active element
    /// segment. Enough for `WasmPatchBuilder::new`.
    fn tiny_served_base(dir: &Path) -> PathBuf {
        let mut m = walrus::Module::default();
        let table = m.tables.add_local(false, 2, Some(2), walrus::RefType::FUNCREF);
        m.exports.add("__indirect_function_table", table);
        let mut b = walrus::FunctionBuilder::new(&mut m.types, &[], &[]);
        b.name("__Root_hot_impl".to_string()).func_body();
        let f = m.funcs.add_local(b.local_func(vec![]));
        m.elements.add(
            walrus::ElementKind::Active {
                table,
                offset: walrus::ConstExpr::Value(walrus::ir::Value::I32(1)),
            },
            walrus::ElementItems::Functions(vec![f]),
        );
        let path = dir.join("app_bg.wasm");
        std::fs::write(&path, m.emit_wasm()).unwrap();
        path
    }

    fn armed_base(dir: &Path) -> HotPatchBase {
        std::fs::create_dir_all(dir.join("caps")).unwrap();
        HotPatchBase {
            serve_root: dir.to_path_buf(),
            crate_name: "app".into(),
            armed: true,
            artifact: build_web::BuildArtifact {
                pkg_dir: dir.to_path_buf(),
                wrapper_dir: dir.to_path_buf(),
                bundle_dir: None,
                entry_js: None,
                wasm_changed: true,
                served_wasm: tiny_served_base(dir),
                captures_dir: Some(dir.join("caps")),
                symbol_aliases: None,
                data_symbols: None,
                local_packages: None,
            },
            builder: None,
            indexing: None,
            retired: None,
            reporter: dev_events::Reporter::new(),
            serial: 0,
            resumed_objects: Vec::new(),
        }
    }

    /// Regression: the base was indexed at the first SAVE (2.4 s on
    /// CrewForge), so the first patch after every rebuild paid for it.
    /// `warm` indexes it right after the build instead, and again after
    /// each rebuild.
    ///
    /// Regression (CrewForge): `warm` then indexed ON the watch thread,
    /// ~1.0 s after every rebuild before the next save could start. It
    /// returns with the index being made elsewhere; the first patch joins it.
    #[test]
    fn regression_the_base_is_indexed_before_the_first_save() {
        let tmp = tempfile::tempdir().unwrap();
        let mut base = armed_base(tmp.path());
        base.warm(Vec::new(), None);
        assert!(base.builder.is_none() && base.indexing.is_some(), "warm indexes off the watch thread");
        base.ensure_builder().unwrap();
        assert!(base.builder.is_some() && base.indexing.is_none(), "the patch joins it");

        let artifact = armed_base(&tmp.path().join("next")).artifact;
        base.rebuilt(artifact);
        assert!(base.builder.is_none(), "a rebuild must drop the old index");
        base.warm(Vec::new(), None);
        // A rebuild before the index is joined drops it too.
        base.rebuilt(armed_base(&tmp.path().join("next")).artifact);
        assert!(base.builder.is_none() && base.indexing.is_none());
        base.warm(Vec::new(), None);
        base.ensure_builder().unwrap();
        assert!(base.builder.is_some(), "and warm must index the new base");
    }

    /// A resumed base's builder counts on from the last session's patch
    /// number (a page may hold `patch-N.wasm` under that URL) and starts
    /// with its replayed objects; a rebuild keeps the numbering and drops
    /// the objects, which were compiled against the old base.
    #[test]
    fn a_resumed_builder_continues_the_numbering_and_reuses_the_objects() {
        let tmp = tempfile::tempdir().unwrap();
        let mut base = armed_base(tmp.path());
        let obj = tmp.path().join("app.rcgu.o");
        std::fs::write(&obj, b"o").unwrap();
        base.serial = 5;
        base.resumed_objects = vec![("app".into(), "key".into(), vec![obj.clone()])];
        base.warm(Vec::new(), None);
        // While the index is made, a resume record still names them.
        assert_eq!(base.resumed_objects.len(), 1);
        base.ensure_builder().unwrap();
        let builder = base.builder.as_ref().expect("indexed");
        assert_eq!(builder.serial(), 5);
        assert_eq!(builder.reusable_objects(), vec![("app".to_string(), "key".to_string(), vec![obj])]);

        base.rebuilt(armed_base(&tmp.path().join("next")).artifact);
        assert_eq!(base.serial(), 5, "the numbering survives a rebuild");
        base.warm(Vec::new(), None);
        base.ensure_builder().unwrap();
        assert!(base.builder.as_ref().unwrap().reusable_objects().is_empty(), "objects of the old base");
    }

    /// The record a resume reads: the replay, the newest hot patch's module
    /// kept beside it (restaging clears the served one), the numbering;
    /// none at all for a base whose inputs could not be stamped.
    #[test]
    fn the_resume_record_keeps_the_newest_patch_module() {
        let tmp = tempfile::tempdir().unwrap();
        let base = armed_base(tmp.path());
        let served = build_web::patches_dir(&base.serve_root);
        std::fs::create_dir_all(&served).unwrap();
        std::fs::write(served.join("patch-2.wasm"), b"patch two").unwrap();
        let signal = ReloadSignal::new();
        signal.push_hot_patch(r#"{"url":"/pkg/hotpatch/patch-1.wasm","table":{}}"#.into());
        signal.push_patch("{}".into());
        signal.push_hot_patch(r#"{"url":"/pkg/hotpatch/patch-2.wasm","table":{}}"#.into());
        let ws = dev_overlay::Workspace::single("app", tmp.path(), "app");
        let kept = tmp.path().join("kept");
        let inputs = vec![];
        let state = resume_snapshot(&ws, &base, &signal, Some(&inputs), "env", &kept).expect("a record");
        assert_eq!(state.patch_file.as_deref(), Some("patch-2.wasm"));
        assert_eq!(std::fs::read(kept.join("patch-2.wasm")).unwrap(), b"patch two");
        let replay: Vec<_> = state.replay.iter().map(|r| (r.hot, r.json.contains("patch-2"))).collect();
        assert_eq!(replay, vec![(false, false), (true, true)]);
        assert!(resume_snapshot(&ws, &base, &signal, None, "env", &kept).is_none());
    }

    /// An unarmed session never pays for an index it cannot use.
    #[test]
    fn an_unarmed_session_does_not_index() {
        let tmp = tempfile::tempdir().unwrap();
        let mut base = armed_base(tmp.path());
        base.armed = false;
        base.warm(Vec::new(), None);
        assert!(base.builder.is_none() && base.indexing.is_none());
    }

    /// Regression: after a hot patch the archive was advanced over the
    /// SAVED files only, but a patch re-emits every file of the crate.
    /// A file edited outside the save (by a formatter, a second editor,
    /// a branch switch the watcher folded away) came back running new
    /// site keys the archive never saw, and the next literal save diffed
    /// against a stale picture.
    #[test]
    fn regression_the_archive_after_a_hot_patch_covers_files_outside_the_save() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(
            dir.join("Cargo.toml"),
            "[package]\nname = \"rescan-probe\"\nversion = \"0.0.0\"\n",
        )
        .unwrap();
        std::fs::write(dir.join("src/lib.rs"), "mod a;\nmod b;\n").unwrap();
        std::fs::write(dir.join("src/a.rs"), "fn a() { ui! { text { \"a\" } } }\n").unwrap();
        std::fs::write(dir.join("src/b.rs"), "fn b() { ui! { text { \"b\" } } }\n").unwrap();

        let rescan = || {
            let mut ws = dev_overlay::Workspace::single("rescan-probe", dir, "rescan_probe");
            ws.rescan(dir, ["rescan-probe"]);
            ws.crates["rescan-probe"].archive.clone()
        };
        let before = rescan().expect("an archive");
        let b_before = before.files.get("src/b.rs").expect("b.rs scanned").content.clone();

        // `b.rs` changes, but the save that produced the patch was a.rs.
        std::fs::write(
            dir.join("src/b.rs"),
            "fn b() { ui! { text { \"b\" } } }\nfn c() { ui! { text { \"c\" } } }\n",
        )
        .unwrap();
        let after = rescan().expect("an archive");
        assert_ne!(
            after.files.get("src/b.rs").expect("b.rs scanned").content,
            b_before,
            "the archive must describe b.rs as it is now, not as it was at the last build"
        );
        assert!(
            after.sites.len() > before.sites.len(),
            "b.rs's new site is missing: {} -> {}",
            before.sites.len(),
            after.sites.len()
        );
    }

    /// A two-crate workspace on disk, the lab's layout: the app at the
    /// root, `lab-shared` in a subdirectory, as `cargo metadata` would
    /// describe it.
    /// Regression (CrewForge): only the app crate was seeded, so a
    /// library's first patch replayed every dependent cold (30.5–35.0 s).
    /// Every workspace crate is seeded now — the app first, then the
    /// crates the most edits would re-emit.
    #[test]
    fn regression_every_workspace_crate_is_seeded_app_first() {
        let pkg = |id: &str| {
            serde_json::json!({"id": id, "name": id, "manifest_path": format!("/w/{id}/Cargo.toml"),
                               "source": null, "targets": [{"kind": ["lib"], "name": id.replace('-', "_")}]})
        };
        let node = |id: &str, deps: &[&str]| {
            serde_json::json!({"id": id, "deps": deps.iter().map(|d| serde_json::json!(
                {"pkg": d, "dep_kinds": [{"kind": null}]})).collect::<Vec<_>>()})
        };
        let meta = serde_json::json!({
            "packages": [pkg("app"), pkg("screen-b"), pkg("screen-a"), pkg("kit"), pkg("core")],
            "workspace_members": ["app", "screen-a", "screen-b", "kit", "core"],
            "resolve": {"root": "app", "nodes": [
                node("app", &["screen-a", "screen-b", "kit"]),
                node("screen-a", &["kit", "core"]),
                node("screen-b", &["kit"]),
                node("kit", &["core"]),
                node("core", &[]),
            ]}
        });
        let ws = dev_overlay::Workspace::from_metadata(&meta, Path::new("/w/app")).expect("tip found");
        let names: Vec<String> = workspace_seeds(&ws).into_iter().map(|c| c.crate_name).collect();
        assert_eq!(names, vec!["app", "screen_a", "screen_b", "kit", "core"]);
    }

    fn two_crate_workspace(root: &Path) -> dev_overlay::Workspace {
        // Real manifests, so `cargo metadata` over them (a rebuild's
        // workspace reload) sees the same two crates.
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::create_dir_all(root.join("lab-shared/src")).unwrap();
        std::fs::write(
            root.join("Cargo.toml"),
            "[package]\nname = \"app\"\nversion = \"0.0.0\"\nedition = \"2021\"\n\n\
             [dependencies]\nlab-shared = { path = \"lab-shared\" }\n\n[workspace]\n",
        )
        .unwrap();
        std::fs::write(
            root.join("lab-shared/Cargo.toml"),
            "[package]\nname = \"lab-shared\"\nversion = \"0.0.0\"\nedition = \"2021\"\n",
        )
        .unwrap();
        std::fs::write(root.join("src/lib.rs"), "pub fn app() -> u32 { lab_shared::v() }\n").unwrap();
        std::fs::write(root.join("lab-shared/src/lib.rs"), "pub fn v() -> u32 { 1 }\n").unwrap();
        let m = |p: &Path| p.join("Cargo.toml").display().to_string();
        let meta = serde_json::json!({
            "packages": [
                {"id": "app", "name": "app", "manifest_path": m(root), "source": null,
                 "targets": [{"kind": ["rlib"], "name": "app"}]},
                {"id": "s", "name": "lab-shared", "manifest_path": m(&root.join("lab-shared")),
                 "source": null, "targets": [{"kind": ["lib"], "name": "lab_shared"}]}
            ],
            "workspace_members": ["app", "s"],
            "resolve": {"root": "app", "nodes": [
                {"id": "app", "deps": [{"pkg": "s", "dep_kinds": [{"kind": null}]}]},
                {"id": "s", "deps": []}
            ]}
        });
        let mut ws = dev_overlay::Workspace::from_metadata(&meta, root).expect("tip found");
        ws.rescan_all(root);
        ws
    }

    /// Regression (CrewForge, 38 web saves in a week, ~25 min): the server
    /// binary is a workspace member that turns on `shared/server`, which
    /// pulls in a server-only crate. `cargo metadata` unifies features
    /// across members, so the web watcher followed that crate, and every
    /// save in it planned a hot patch of it and all its dependents or
    /// rebuilt a bundle that could not change. Confined to what the build
    /// compiled — read from a real `cargo build` of the app — the crate is
    /// neither watched nor patchable, and a save of it alone is no work.
    #[test]
    fn regression_server_only_crate_saves_never_reach_the_web_loop() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let krate = |name: &str, extra: &str, lib: &str| {
            std::fs::create_dir_all(root.join(name).join("src")).unwrap();
            std::fs::write(
                root.join(name).join("Cargo.toml"),
                format!("[package]\nname = \"{name}\"\nversion = \"0.0.0\"\nedition = \"2021\"\n{extra}"),
            )
            .unwrap();
            std::fs::write(root.join(name).join("src/lib.rs"), lib).unwrap();
        };
        std::fs::write(
            root.join("Cargo.toml"),
            "[workspace]\nresolver = \"2\"\nmembers = [\"app\", \"shared\", \"srvonly\", \"server\"]\n",
        )
        .unwrap();
        krate("app", "[dependencies]\nshared = { path = \"../shared\" }\n", "pub fn app() -> u32 { shared::v() }\n");
        krate(
            "shared",
            "[dependencies]\nsrvonly = { path = \"../srvonly\", optional = true }\n\
             [features]\nserver = [\"dep:srvonly\"]\n",
            "pub fn v() -> u32 { 1 }\n",
        );
        krate("srvonly", "", "pub fn db() {}\n");
        krate(
            "server",
            "[dependencies]\nshared = { path = \"../shared\", features = [\"server\"] }\n",
            "pub fn serve() -> u32 { shared::v() }\n",
        );
        let app = root.join("app");
        let srvonly_file = root.join("srvonly/src/lib.rs");

        // The over-approximation this guards against.
        assert!(
            watch_roots(&app.join("Cargo.toml")).contains(&root.join("srvonly/src")),
            "cargo metadata no longer unifies across members; this test's premise is gone"
        );

        let out = Command::new("cargo")
            .args(["build", "-p", "app", "--message-format=json", "--offline", "--target-dir"])
            .arg(root.join("target"))
            .current_dir(&root)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let lines: Vec<&str> = std::str::from_utf8(&out.stdout).unwrap().lines().collect();
        let mut reach = build_web::LocalPackages::from_messages(&lines);
        assert_eq!(reach.all, BTreeSet::from([app.clone(), root.join("shared")]));
        // A host build stands in for the wasm one (the test machine need
        // not have the wasm target): its crates are what the wasm build
        // would compile for `wasm32-unknown-unknown`.
        reach.wasm = reach.all.clone();

        let roots = session_roots(&app, Some(&reach));
        assert!(roots.contains(&root.join("shared/src")), "{roots:?}");
        assert!(!roots.iter().any(|r| r.starts_with(root.join("srvonly"))), "{roots:?}");

        let ws = unscanned_workspace(&app, Some(&reach));
        assert_eq!(ws.crates.keys().collect::<Vec<_>>(), vec!["app", "shared"]);
        assert!(ws.crates["app"].deps.contains("shared"));
        assert_eq!(ws.route(&srvonly_file), dev_overlay::Route::NotBuilt { package: "srvonly".into() });

        // A save of server code alone leaves nothing to decide; one that
        // also touches a client crate keeps that file.
        let mut only_server = vec![srvonly_file.clone()];
        assert_eq!(drop_not_built(&ws, &mut only_server), vec!["srvonly/lib.rs".to_string()]);
        assert!(only_server.is_empty());
        let shared_file = root.join("shared/src/lib.rs");
        let mut mixed = vec![srvonly_file.clone(), shared_file.clone()];
        drop_not_built(&ws, &mut mixed);
        assert_eq!(mixed, vec![shared_file]);
    }

    /// A resumed session runs no cargo, so the reach must come back from
    /// the state, or `try_resume`'s inputs (confined roots) and the
    /// recorded ones differ and no resume is ever taken.
    #[test]
    fn the_resume_state_keeps_the_builds_reach() {
        let reach = build_web::LocalPackages {
            all: BTreeSet::from([PathBuf::from("/w/app"), PathBuf::from("/w/macros")]),
            wasm: BTreeSet::from([PathBuf::from("/w/app")]),
        };
        let stored = resume::Reach::from(&reach);
        let json = serde_json::to_string(&stored).unwrap();
        let back: resume::Reach = serde_json::from_str(&json).unwrap();
        assert_eq!(build_web::LocalPackages::from(&back), reach);
    }

    /// Regression: the dev loop read a save through ONE crate's eyes, so
    /// a file of a sibling crate was dropped before the decision ever
    /// saw it and every save there rebuilt. It is routed to its own crate
    /// now, and a body edit there is a hot patch that re-emits the
    /// library and the app, with a key for each.
    #[test]
    fn regression_a_sibling_crate_save_reaches_the_decision() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let ws = two_crate_workspace(&root);
        std::fs::write(root.join("lab-shared/src/lib.rs"), "pub fn v() -> u32 { 2 }\n").unwrap();
        let saved = read_saved(
            &ws,
            &[root.join("lab-shared/src/lib.rs"), root.join("lab-shared/Cargo.toml")],
        );
        assert_eq!(saved.len(), 1, "only the .rs file is read");
        assert_eq!(saved[0].package, "lab-shared");
        assert_eq!(saved[0].file.path, "src/lib.rs");
        let dev_overlay::WorkspaceDecision::HotPatch(plan) = ws.decide(&saved, false) else {
            panic!("a body edit in a workspace library is a hot patch");
        };
        let crates = patch_crates(&ws, &plan);
        assert_eq!(
            crates.iter().map(|c| c.crate_name.as_str()).collect::<Vec<_>>(),
            vec!["lab_shared", "app"],
            "keyed by rustc crate name, dependencies first"
        );
        assert!(crates.iter().all(|c| c.source_key.is_some()));
        assert_eq!(
            crates.iter().map(|c| c.edited).collect::<Vec<_>>(),
            vec![true, false],
            "only the saved crate is required to be in the wasm build"
        );
    }

    fn patched_ok() -> std::result::Result<PatchEvent, PatchFailure> {
        Ok(PatchEvent {
            json: "{}".into(),
            redirected: 1,
            crates: Vec::new(),
            skipped: Vec::new(),
            bytes: 10,
        })
    }

    fn save_of(path: &str) -> WatchMsg {
        WatchMsg::Fs(Ok(vec![notify_debouncer_mini::DebouncedEvent {
            path: PathBuf::from(path),
            kind: notify_debouncer_mini::DebouncedEventKind::Any,
        }]))
    }

    /// Regression: a session whose FIRST web build failed ended (taking a
    /// full-stack server down with it) instead of waiting for the fix, as
    /// a later failed build does. The retry loop builds again on the next
    /// save — not on an editor's scratch file — until a build succeeds.
    #[test]
    fn regression_a_failed_first_build_waits_for_the_next_save() {
        let (tx, rx) = mpsc::channel();
        tx.send(save_of("/w/src/.app.rs.swp")).unwrap();
        let attempts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = attempts.clone();
        let worker = std::thread::spawn(move || {
            retry_first_build(&rx, None, |_| {}, |_| {
                // The first retry still fails; the second is fixed.
                match count.fetch_add(1, std::sync::atomic::Ordering::SeqCst) {
                    0 => None,
                    n => Some(n),
                }
            })
        });
        let tries = || attempts.load(std::sync::atomic::Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(tries(), 0, "a scratch file is not a save");
        tx.send(save_of("/w/src/app.rs")).unwrap();
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(tries(), 1, "the save built again");
        tx.send(save_of("/w/src/app.rs")).unwrap();
        let built = worker.join().unwrap();
        assert_eq!(built, Some(1), "the fixed build is the session's first");
    }

    /// Under `--no-watch` saves are held, so only a rebuild request builds
    /// again; and with the inbox closed (the session ending) the loop
    /// gives up rather than wait forever.
    #[test]
    fn a_failed_first_build_under_no_watch_waits_for_a_rebuild_request() {
        let (tx, rx) = mpsc::channel();
        let queued = Queued::default();
        let (reporter, _q) = capture();
        assert!(queued.hold(vec![PathBuf::from("/w/src/app.rs")], true, TARGET, &reporter));
        tx.send(WatchMsg::Rebuild(Some(3))).unwrap();
        let mut attempts = 0;
        let built = retry_first_build(&rx, Some(&queued), |_| {}, |requests| {
            assert_eq!(requests, &[3], "the attempt applies the request that released the queue");
            attempts += 1;
            Some(attempts)
        });
        assert_eq!(built, Some(1));
        assert!(queued.take().is_empty(), "the request released the queued save");

        drop(tx);
        assert_eq!(retry_first_build(&rx, Some(&queued), |_| {}, |_| Some(())), None);
    }

    /// A check during a failed first build answers (whoever asked is
    /// waiting), builds nothing, and leaves the queue for a rebuild request.
    #[test]
    fn a_check_after_a_failed_first_build_is_answered_and_builds_nothing() {
        let (tx, rx) = mpsc::channel();
        let queued = Queued::default();
        let (reporter, _q) = capture();
        assert!(queued.hold(vec![PathBuf::from("/w/src/app.rs")], true, TARGET, &reporter));
        tx.send(WatchMsg::Check(7)).unwrap();
        drop(tx);
        let mut checks = Vec::new();
        let built = retry_first_build(&rx, Some(&queued), |n| checks.push(n), |_| Some(()));
        assert_eq!(built, None, "a check is not a build");
        assert_eq!(checks, [7]);
        assert_eq!(queued.take().len(), 1, "a check released the queued save");
    }

    /// A check goes through the queue but is no rebuild request: it must not
    /// take the saves a `--no-watch` session holds, or the next real request
    /// would find nothing to apply and its numbering would be off.
    #[test]
    fn a_check_leaves_the_saves_it_compiled_queued() {
        let queued = Queued::default();
        let (reporter, _q) = capture();
        assert!(queued.hold(vec![PathBuf::from("/w/src/app.rs")], true, TARGET, &reporter));
        let released = release(WatchMsg::Check(1), Some(&queued));
        assert!(only_deferred(&released));
        let released = release(WatchMsg::Job(Arc::new(|| {})), Some(&queued));
        assert!(only_deferred(&released));
        let released = release(WatchMsg::Rebuild(Some(4)), Some(&queued));
        assert_eq!(request_ids(&released), [4], "numbered by the rebuild series alone");
        assert!(matches!(&released[0], WatchMsg::Paths(p) if p.len() == 1), "the request still applies them");
    }

    /// Regression (CrewForge want_6b0f5002): `idealyst dev --no-watch`
    /// started after workspace crates were edited resumed the last base
    /// ("nothing it was built from has moved, so cargo did not run") and
    /// HELD the edits in the `--no-watch` queue, so the page ran the old
    /// code until a rebuild request while the server half, built cold, ran
    /// the new. Edits made while no session ran predate the session — a cold
    /// start would have compiled them into its base — so they reach the
    /// loop's inbox as a save even under `--no-watch`, and nothing is queued.
    #[test]
    fn regression_no_watch_resume_applies_edits_made_while_no_session_ran() {
        let (tx, rx) = mpsc::channel();
        let queued = Queued::default();
        let saves = SaveLog::default();
        let (reporter, _q) = capture();
        let edited = PathBuf::from("/w/crates/shared/src/lib.rs");
        hand_off_offline_edits(vec![edited.clone()], Some(&queued), &tx, &saves, &reporter);
        let msg = rx.try_recv().expect("the offline edit never reached the loop's inbox");
        // What the `--no-watch` loop runs for it: the save itself.
        let released = release(msg, Some(&queued));
        assert!(
            matches!(&released[..], [WatchMsg::Paths(p)] if p == &vec![edited.clone()]),
            "the loop does not decide the offline edit as a save"
        );
        assert_eq!(saves.count(), 1, "counted as a save, so newer saves supersede its work");
        assert!(queued.take().is_empty(), "the offline edit was queued for a rebuild request");

        // Without `--no-watch` the same save, and no edits is no save.
        hand_off_offline_edits(vec![edited.clone()], None, &tx, &saves, &reporter);
        assert!(matches!(rx.try_recv(), Ok(WatchMsg::Paths(p)) if p == vec![edited]));
        hand_off_offline_edits(Vec::new(), Some(&queued), &tx, &saves, &reporter);
        assert!(rx.try_recv().is_err());
        assert_eq!(saves.count(), 2);
    }

    /// A batch drained into a save still hands over its checks, however many
    /// attempts the save takes.
    #[test]
    fn a_check_drained_into_a_save_runs_once_after_it() {
        let job: QueuedJob = Arc::new(|| {});
        let batch = vec![WatchMsg::Check(2), WatchMsg::Job(job.clone()), WatchMsg::Paths(vec![])];
        let mut deferred = Deferred::default();
        deferred.note(&batch);
        deferred.note(&batch);
        assert_eq!(deferred.checks.into_iter().collect::<Vec<_>>(), [2]);
        assert_eq!(deferred.jobs.len(), 1);
        assert!(!only_deferred(&batch));
    }

    /// A job runs between saves, on the watcher's thread: it is no save and no
    /// build to anyone reading the session, it wakes nobody, and what
    /// `--no-watch` holds is still there for the rebuild request after it.
    #[test]
    fn a_job_between_saves_is_no_build_and_keeps_the_held_saves() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        std::fs::create_dir_all(&src).unwrap();
        let (reporter, q) = capture();
        let builds = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = builds.clone();
        let signal = ReloadSignal::new();
        let (_handle, control) = start_watch_with(vec![src.clone()], signal.clone(), "server", reporter, true, move || {
            counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(Rebuilt::Changed)
        })
        .unwrap();
        let wait = |pred: &dyn Fn(&[dev_events::Envelope]) -> bool, seen: &mut Vec<dev_events::Envelope>| {
            let deadline = Instant::now() + Duration::from_secs(20);
            loop {
                seen.extend(q.drain());
                if pred(seen) {
                    return;
                }
                assert!(Instant::now() < deadline, "timed out: {seen:#?}");
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        let mut seen = Vec::new();
        wait(&|e| e.iter().any(|x| matches!(x.event, dev_events::DevEvent::WatcherReady { .. })), &mut seen);
        std::fs::write(src.join("a.rs"), "1").unwrap();
        wait(&|e| e.iter().any(|x| matches!(x.event, dev_events::DevEvent::ChangeDetected { .. })), &mut seen);
        seen.clear();

        let (ran_tx, ran_rx) = mpsc::channel();
        let ran_tx = Mutex::new(ran_tx);
        assert!(control.run_between_saves(Arc::new(move || {
            ran_tx.lock().unwrap().send(std::thread::current().name().map(String::from)).unwrap();
        })));
        let thread = ran_rx.recv_timeout(Duration::from_secs(20)).expect("the job ran");
        assert_eq!(thread.as_deref(), Some("idealyst-watch-server"), "it ran in the watcher's queue");
        std::thread::sleep(Duration::from_millis(200));
        seen.extend(q.drain());
        assert_eq!(builds.load(std::sync::atomic::Ordering::SeqCst), 0, "a job ran the build");
        assert_eq!(signal.current(), 0, "a job woke consumers");
        assert!(
            !seen.iter().any(|e| matches!(
                e.event,
                dev_events::DevEvent::BuildStarted { .. } | dev_events::DevEvent::BuildFinished { .. } | dev_events::DevEvent::RebuildTaken { .. }
            )),
            "{seen:#?}"
        );

        assert!(control.request_rebuild_numbered(1));
        wait(&|e| e.iter().any(|x| matches!(x.event, dev_events::DevEvent::BuildFinished { .. })), &mut seen);
        assert_eq!(builds.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert!(
            seen.iter().any(|e| matches!(&e.event, dev_events::DevEvent::ChangeDetected { paths, .. } if !paths.is_empty())),
            "the request applied the save the job left alone: {seen:#?}"
        );
    }

    /// A reporter whose events a test can read back.
    fn capture() -> (dev_events::Reporter, dev_events::Queue) {
        let r = dev_events::Reporter::new();
        let q = dev_events::Queue::new();
        r.add_sink(Arc::new(q.clone()));
        (r, q)
    }

    fn events(q: &dev_events::Queue) -> Vec<dev_events::DevEvent> {
        q.drain().into_iter().map(|e| e.event).collect()
    }

    /// Regression: after a hot patch the loop rescanned the crates from
    /// disk and then drained the channel. A save made while the patch
    /// compiled was both dropped AND already in the new archive, so even
    /// re-deciding it said "unchanged" — on CrewForge one of four quick
    /// saves in ui-shared never reached the page, with no message. The
    /// archive now describes the sources as the patch started.
    #[test]
    fn regression_a_save_made_while_a_patch_compiles_is_still_a_change() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let mut ws = two_crate_workspace(&root);
        let file = root.join("lab-shared/src/lib.rs");
        std::fs::write(&file, "pub fn v() -> u32 { 2 }\n").unwrap();
        let saved = read_saved(&ws, &[file.clone()]);
        let signal = ReloadSignal::new();
        let mut build = |_: &[build_web::hotpatch_build::PatchCrate], _: OnStep<'_>| {
            // The author saves again while rustc runs.
            std::fs::write(&file, "pub fn v() -> u32 { 3 }\n").unwrap();
            patched_ok()
        };
        let (reporter, _) = capture();
        assert!(matches!(
            handle_save(&mut ws, &root, &dev_overlay::ScanMemo::default(), &saved, false, &signal, &reporter, &mut build, &|| false),
            Handled::Done
        ));
        assert_eq!(signal.patches_since(0).len(), 1);

        let next = read_saved(&ws, &[file.clone()]);
        assert!(
            matches!(ws.decide(&next, false), dev_overlay::WorkspaceDecision::HotPatch(_)),
            "the save made during the patch must be decided as a change of its own"
        );
    }

    /// A body edit that patches reports its decision, then the patch
    /// with the plan's files and its timings — what the panel and the
    /// JSON sink read to say "patched in N ms". The builder's steps sit
    /// between the loop's own `decide` and `install`, each also reported
    /// as it ended.
    #[test]
    fn a_patched_save_reports_its_decision_and_the_patch() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let mut ws = two_crate_workspace(&root);
        let file = root.join("lab-shared/src/lib.rs");
        std::fs::write(&file, "pub fn v() -> u32 { 2 }\n").unwrap();
        let saved = read_saved(&ws, &[file]);
        let signal = ReloadSignal::new();
        let (reporter, q) = capture();
        let mut build = |_: &[build_web::hotpatch_build::PatchCrate], on_step: OnStep<'_>| {
            on_step("cargo", Duration::from_millis(5));
            patched_ok()
        };
        handle_save(&mut ws, &root, &dev_overlay::ScanMemo::default(), &saved, false, &signal, &reporter, &mut build, &|| false);
        let got = events(&q);
        assert_eq!(
            got[0],
            dev_events::DevEvent::Decided {
                target: "web".into(),
                decision: dev_events::Decision::HotPatch {
                    crates: vec!["lab_shared".into(), "app".into()],
                    files: vec!["lab-shared/src/lib.rs".into()],
                },
            }
        );
        let Some(dev_events::DevEvent::PatchBuilt { files, redirected, steps, bytes, .. }) = got.last() else {
            panic!("expected the built patch last, got {got:?}");
        };
        assert_eq!(files, &vec!["lab-shared/src/lib.rs".to_string()]);
        assert_eq!((*redirected, *bytes), (1, 10));
        let names: Vec<&str> = steps.iter().map(|t| t.name.as_str()).filter(|n| *n != "scan-wait").collect();
        assert_eq!(names, ["decide", "cargo", "install"]);
        assert_eq!(steps.iter().find(|t| t.name == "cargo").map(|t| t.ms), Some(5));
        assert_eq!(patch_steps(&got), steps.iter().map(|t| t.name.clone()).collect::<Vec<_>>());
    }

    /// The `patch_step`s in `events`, by name.
    fn patch_steps(events: &[dev_events::DevEvent]) -> Vec<String> {
        events
            .iter()
            .filter_map(|e| match e {
                dev_events::DevEvent::PatchStep { step, .. } => Some(step.clone()),
                _ => None,
            })
            .collect()
    }

    /// Regression: a hot patch that failed or was superseded reported no
    /// timing at all — its steps only reached the `patch_built` it never
    /// sent — so `--metrics` could not say where a 15 s save that fell
    /// back to a rebuild, or a 17.9 s superseded patch, spent its time.
    /// Every step it finished is reported as it ends.
    #[test]
    fn regression_an_unbuilt_hot_patch_still_reports_its_steps() {
        for superseded in [false, true] {
            let tmp = tempfile::tempdir().unwrap();
            let root = tmp.path().canonicalize().unwrap();
            let mut ws = two_crate_workspace(&root);
            let file = root.join("lab-shared/src/lib.rs");
            std::fs::write(&file, "pub fn v() -> u32 { 2 }\n").unwrap();
            let saved = read_saved(&ws, &[file]);
            let signal = ReloadSignal::new();
            let (reporter, q) = capture();
            let mut build = |_: &[build_web::hotpatch_build::PatchCrate], on_step: OnStep<'_>| {
                on_step("seed-wait", Duration::from_millis(7));
                on_step("cargo", Duration::from_millis(9));
                if superseded {
                    Err(PatchFailure::Superseded)
                } else {
                    Err(PatchFailure::Failed("no capture".into()))
                }
            };
            handle_save(&mut ws, &root, &dev_overlay::ScanMemo::default(), &saved, false, &signal, &reporter, &mut build, &|| superseded);
            let got = events(&q);
            assert!(!got.iter().any(|e| matches!(e, dev_events::DevEvent::PatchBuilt { .. })), "{got:?}");
            let names: Vec<String> = patch_steps(&got).into_iter().filter(|n| n != "scan-wait").collect();
            assert_eq!(names, ["decide", "seed-wait", "cargo"], "superseded: {superseded}");
            assert!(got.contains(&dev_events::DevEvent::PatchStep { target: "web".into(), step: "cargo".into(), ms: 9 }));
        }
    }

    /// A patch that cannot be built says why and hands the save to the
    /// rebuild — the event the plain sink prints as `[hotpatch] … but no
    /// patch: …; rebuilding`.
    #[test]
    fn a_failed_patch_reports_the_reason_and_rebuilds() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let mut ws = two_crate_workspace(&root);
        let file = root.join("lab-shared/src/lib.rs");
        std::fs::write(&file, "pub fn v() -> u32 { 2 }\n").unwrap();
        let saved = read_saved(&ws, &[file]);
        let signal = ReloadSignal::new();
        let (reporter, q) = capture();
        let mut build =
            |_: &[build_web::hotpatch_build::PatchCrate], _: OnStep<'_>| Err(PatchFailure::Failed("no capture".to_string()));
        assert!(matches!(
            handle_save(&mut ws, &root, &dev_overlay::ScanMemo::default(), &saved, false, &signal, &reporter, &mut build, &|| false),
            Handled::Rebuild
        ));
        assert!(signal.patches_since(0).is_empty());
        assert_eq!(
            events(&q).last(),
            Some(&dev_events::DevEvent::PatchFailed {
                target: "web".into(),
                files: vec!["lab-shared/src/lib.rs".into()],
                reason: "no capture".into(),
            })
        );
    }

    /// A shape edit is decided as a rebuild, with the decision's reason.
    #[test]
    fn a_shape_edit_reports_a_rebuild_with_its_reason() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let mut ws = two_crate_workspace(&root);
        let file = root.join("lab-shared/src/lib.rs");
        std::fs::write(&file, "pub fn v(n: u32) -> u32 { n }\n").unwrap();
        let saved = read_saved(&ws, &[file]);
        let signal = ReloadSignal::new();
        let (reporter, q) = capture();
        let mut build = |_: &[build_web::hotpatch_build::PatchCrate], _: OnStep<'_>| patched_ok();
        assert!(matches!(
            handle_save(&mut ws, &root, &dev_overlay::ScanMemo::default(), &saved, false, &signal, &reporter, &mut build, &|| false),
            Handled::Rebuild
        ));
        let got = events(&q);
        let [dev_events::DevEvent::Decided {
            decision: dev_events::Decision::Rebuild { reason: Some(why) },
            ..
        }] = got.as_slice()
        else {
            panic!("expected one rebuild decision, got {got:?}");
        };
        assert!(why.contains("lab-shared/src/lib.rs"), "{why}");
    }

    /// A page's ack reaches the session as a typed event; a body this
    /// version does not understand is refused, not guessed at.
    #[test]
    fn a_page_ack_is_reported_as_an_event() {
        let signal = ReloadSignal::new();
        // Nobody listening: parsed and dropped.
        assert!(signal.page_ack(r#"{"kind":"connected","gen":1}"#));
        let (reporter, q) = capture();
        signal.report_acks_to(reporter);
        assert!(signal.page_ack(r#"{"kind":"hot_patch","redirected":3,"carried":2}"#));
        assert!(!signal.page_ack(r#"{"kind":"teleported"}"#));
        assert!(!signal.page_ack("not json"));
        assert_eq!(
            events(&q),
            vec![dev_events::DevEvent::PageAck {
                target: "web".into(),
                ack: dev_events::PageAck::HotPatch { redirected: Some(3), carried: Some(2) },
            }]
        );
    }

    /// Regression (#564): a hot patch that threw on a page reloaded into
    /// the base stayed in the replay, so every reload — and every later
    /// session resuming the base — was replayed it and went blank again.
    /// A failed hot-patch ack takes it out of the replay and asks for one
    /// rebuild, however many pages report the failure.
    #[test]
    fn regression_564_a_hot_patch_a_page_could_not_run_leaves_the_replay_and_rebuilds() {
        let signal = ReloadSignal::new();
        let (tx, rx) = std::sync::mpsc::channel();
        *signal.rebuild.lock().unwrap() = Some(tx);
        signal.push_hot_patch(r#"{"url":"/p1","table":{}}"#.into());
        assert_eq!(signal.connect_snapshot().replay.len(), 1);

        let failed = r#"{"kind":"failed","what":"hot_patch","error":"boom"}"#;
        assert!(signal.page_ack(failed));
        assert!(signal.connect_snapshot().replay.is_empty(), "a reloaded page is not replayed it again");
        assert!(matches!(rx.try_recv(), Ok(WatchMsg::Rebuild(None))), "the session rebuilds");

        assert!(signal.page_ack(failed), "a second page reporting the same failure");
        assert!(rx.try_recv().is_err(), "asks for no second rebuild");
    }

    /// An overlay the page could not apply is not this: the rebuild that
    /// carries it is the escalation's job, and the replay keeps its patches.
    #[test]
    fn a_failed_overlay_ack_keeps_the_replay() {
        let signal = ReloadSignal::new();
        let (tx, rx) = std::sync::mpsc::channel();
        *signal.rebuild.lock().unwrap() = Some(tx);
        signal.push_hot_patch(r#"{"url":"/p1","table":{}}"#.into());
        assert!(signal.page_ack(r#"{"kind":"failed","what":"overlay","error":"x"}"#));
        assert_eq!(signal.connect_snapshot().replay.len(), 1);
        assert!(rx.try_recv().is_err());
    }

    /// Regression: the overlay push reached the page before the session
    /// reported it, so the page's ack could precede `overlay_pushed` (the
    /// events E2E saw `decided, page_ack, overlay_pushed`). The report now
    /// goes out first; at the moment it is emitted, nothing is pushed yet.
    #[test]
    fn regression_an_overlay_push_is_reported_before_the_page_can_see_it() {
        struct PushedAtReport(Arc<ReloadSignal>, Arc<Mutex<Option<usize>>>);
        impl dev_events::Sink for PushedAtReport {
            fn emit(&self, e: &dev_events::Envelope) {
                if matches!(e.event, dev_events::DevEvent::OverlayPushed { .. }) {
                    *self.1.lock().unwrap() = Some(self.0.patches_since(0).len());
                }
            }
        }
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().canonicalize().unwrap();
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("Cargo.toml"), "[package]\nname = \"probe\"\nversion = \"0.0.0\"\n")
            .unwrap();
        std::fs::write(dir.join("src/lib.rs"), "fn a() { ui! { text { \"a\" } } }\n").unwrap();
        let mut ws = dev_overlay::Workspace::single("probe", &dir, "probe");
        ws.rescan(&dir, ["probe"]);
        std::fs::write(dir.join("src/lib.rs"), "fn a() { ui! { text { \"b\" } } }\n").unwrap();
        let saved = read_saved(&ws, &[dir.join("src/lib.rs")]);

        let signal = ReloadSignal::new();
        let reporter = dev_events::Reporter::new();
        let at_report = Arc::new(Mutex::new(None));
        reporter.add_sink(Arc::new(PushedAtReport(signal.clone(), at_report.clone())));
        let mut build = |_: &[build_web::hotpatch_build::PatchCrate], _: OnStep<'_>| patched_ok();
        assert!(matches!(
            handle_save(&mut ws, &dir, &dev_overlay::ScanMemo::default(), &saved, false, &signal, &reporter, &mut build, &|| false),
            Handled::Done
        ));
        assert_eq!(*at_report.lock().unwrap(), Some(0), "reported before anything was pushed");
        assert_eq!(signal.patches_since(0).len(), 1, "and pushed after");
    }

    /// Regression: the generation moved BEFORE the rebuild was reported,
    /// so a fast page's `reloading` ack reached the session ahead of the
    /// `build_finished` it answered (the events E2E caught it). The report
    /// now runs inside the bump, before any listener can see the new
    /// generation.
    #[test]
    fn regression_a_rebuild_is_reported_before_pages_see_its_generation() {
        let signal = ReloadSignal::new();
        let seen_during = std::cell::Cell::new(None);
        let gen = signal.bump_after(|gen| {
            // A listener polling now still sees the old generation.
            seen_during.set(Some((gen, signal.current())));
        });
        assert_eq!(seen_during.get(), Some((1, 0)));
        assert_eq!((gen, signal.current()), (1, 1));
        assert_eq!(signal.bump(), 2);
    }

    /// Regression (full-stack reload race): a save that rebuilt both the
    /// bundle and the project's server told the page to reload the moment
    /// the bundle was done — onto the OLD server, which the loop then
    /// killed to start the new one, so the page loaded against a server
    /// that no longer matched it or hit a closed port mid-restart. With a
    /// hold outstanding the rebuild is still reported, but the generation
    /// pages see moves once, when the hold goes.
    #[test]
    fn regression_a_reload_waits_for_the_server_hold_and_happens_once() {
        let signal = ReloadSignal::new();
        signal.set(1);
        let hold = signal.hold_reloads();
        assert!(signal.reloads_held());
        let reported = std::cell::RefCell::new(Vec::new());
        // Two bundle rebuilds land while the server is still building.
        signal.bump_after(|gen| reported.borrow_mut().push(gen));
        signal.bump_after(|gen| reported.borrow_mut().push(gen));
        assert_eq!(*reported.borrow(), vec![2, 3], "each rebuild is reported as it finishes");
        assert_eq!(signal.current(), 1, "no page is told to reload while the server is held");
        assert_eq!(signal.wait_past(1, Duration::from_millis(20)), 1);
        drop(hold);
        assert!(!signal.reloads_held());
        assert_eq!(signal.current(), 3, "one reload, to the newest bundle, once the hold goes");
        // Unheld, a bump publishes at once again.
        assert_eq!(signal.bump(), 4);
        assert_eq!(signal.current(), 4);
    }

    /// Two holds (a server rebuild started while the previous restart
    /// was still waiting for its port): the reload waits for both.
    #[test]
    fn nested_reload_holds_release_on_the_last() {
        let signal = ReloadSignal::new();
        let a = signal.hold_reloads();
        let b = signal.hold_reloads();
        signal.bump();
        drop(a);
        assert_eq!(signal.current(), 0);
        drop(b);
        assert_eq!(signal.current(), 1);
        // A hold with nothing pending publishes nothing.
        drop(signal.hold_reloads());
        assert_eq!(signal.current(), 1);
    }

    /// A release on another thread wakes a page's stream that is waiting
    /// on the generation — the SSE writer blocks in `wait_past_either`.
    /// Regression (live, welcome): a save made between the first build and
    /// the watch registering raised no event, and the archives scanned
    /// after it took the new bytes as the baseline, so the page ran the old
    /// code and nothing ever said so. The loop finds such files by mtime;
    /// this is the half a unit test can reach (the loop itself needs a real
    /// wasm build, and is checked by running a session).
    #[test]
    fn regression_files_saved_since_the_build_began_are_found() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        std::fs::create_dir_all(src.join("nested")).unwrap();
        std::fs::create_dir_all(src.join("target")).unwrap();
        let manifest = dir.path().join("Cargo.toml");
        for p in [src.join("old.rs"), manifest.clone()] {
            std::fs::write(&p, "old").unwrap();
        }
        std::thread::sleep(Duration::from_millis(20));
        let since = std::time::SystemTime::now();
        std::thread::sleep(Duration::from_millis(20));
        for p in [
            src.join("nested/saved.rs"),
            src.join(".saved.rs.swp"),
            src.join("target/out.rs"),
        ] {
            std::fs::write(&p, "new").unwrap();
        }
        let roots = vec![src.clone(), manifest.clone()];
        assert_eq!(modified_since(&roots, since), vec![src.join("nested/saved.rs")]);
        std::fs::write(&manifest, "edited").unwrap();
        assert_eq!(modified_since(&roots, since), vec![manifest.clone(), src.join("nested/saved.rs")]);
    }

    #[test]
    fn releasing_a_hold_wakes_waiters() {
        let signal = ReloadSignal::new();
        let hold = signal.hold_reloads();
        signal.bump();
        let waiter = {
            let signal = signal.clone();
            std::thread::spawn(move || signal.wait_past(0, Duration::from_secs(10)))
        };
        std::thread::sleep(Duration::from_millis(50));
        drop(hold);
        assert_eq!(waiter.join().unwrap(), 1);
    }

    /// The full-stack server's watcher reports each save it sees as a
    /// `change_detected` (the saved files, without editor scratch files)
    /// before the build it runs, so the server's row and the page's badge
    /// can say what changed, not only `build_started`.
    #[test]
    fn a_labelled_watcher_reports_the_change_before_its_build() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        std::fs::create_dir_all(&src).unwrap();
        let (reporter, q) = capture();
        let (built_tx, built_rx) = mpsc::channel();
        let _watch = start_watch(vec![src.clone()], ReloadSignal::new(), "server", reporter, move || {
            let _ = built_tx.send(());
            Ok(Rebuilt::Unchanged)
        })
        .unwrap();
        // The watch is registered once `watching` is out.
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let mut seen = Vec::new();
        while !seen.iter().any(|e| matches!(e, dev_events::DevEvent::WatcherReady { .. })) {
            assert!(std::time::Instant::now() < deadline, "the watcher never said it takes saves");
            seen.extend(events(&q));
            std::thread::sleep(Duration::from_millis(10));
        }
        // `watcher_ready` follows `watching`: a consumer waiting for saves
        // to be taken waits for it (`dev_session` `wait`).
        let at = |f: fn(&dev_events::DevEvent) -> bool| seen.iter().position(f).unwrap();
        assert!(
            at(|e| matches!(e, dev_events::DevEvent::Watching { .. }))
                < at(|e| matches!(e, dev_events::DevEvent::WatcherReady { target } if target == "server")),
            "{seen:?}"
        );
        std::fs::write(src.join("main.rs"), "fn main() {}\n").unwrap();
        std::fs::write(src.join(".main.rs.swp"), "x").unwrap();
        built_rx.recv_timeout(Duration::from_secs(20)).expect("the save ran the build");
        std::thread::sleep(Duration::from_millis(100));
        let evs = events(&q);
        let change = evs
            .iter()
            .position(|e| matches!(e, dev_events::DevEvent::ChangeDetected { .. }))
            .expect("a change_detected");
        let started = evs
            .iter()
            .position(|e| matches!(e, dev_events::DevEvent::BuildStarted { .. }))
            .expect("a build_started");
        assert!(change < started, "{evs:?}");
        let dev_events::DevEvent::ChangeDetected { target, paths, .. } = &evs[change] else {
            unreachable!()
        };
        assert_eq!(target, "server");
        assert!(paths.iter().any(|p| p.ends_with("main.rs")), "{paths:?}");
        assert!(!paths.iter().any(|p| p.ends_with(".main.rs.swp")), "{paths:?}");
    }

    /// Regression (CrewForge): every rebuild re-ran `cargo metadata` on
    /// the watch thread to refresh the watch roots, before the next save
    /// could start. Only a manifest, the lock or a cargo config can move
    /// them.
    #[test]
    fn regression_only_a_moved_manifest_re_resolves_the_watch_roots() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let app = root.join("crates/app");
        let lib = root.join("crates/ui");
        for d in [&app.join("src"), &lib.join("src")] {
            std::fs::create_dir_all(d).unwrap();
        }
        for f in [root.join("Cargo.toml"), app.join("Cargo.toml"), lib.join("Cargo.toml"), app.join("src/lib.rs")] {
            std::fs::write(f, "").unwrap();
        }
        let watched = vec![app.join("Cargo.toml"), app.join("src"), lib.join("Cargo.toml"), lib.join("src")];
        let before = ManifestStamp::of(&app, &watched);
        let bump = |f: &Path| {
            let t = std::fs::metadata(f).unwrap().modified().unwrap() + Duration::from_secs(5);
            std::fs::File::options().write(true).open(f).unwrap().set_modified(t).unwrap();
        };

        // A source save: nothing to re-resolve.
        bump(&app.join("src/lib.rs"));
        assert_eq!(ManifestStamp::of(&app, &watched), before);

        // The unwatched workspace root, a watched library, a new lock and
        // a new cargo config each move it.
        for f in [root.join("Cargo.toml"), lib.join("Cargo.toml")] {
            let at = ManifestStamp::of(&app, &watched);
            bump(&f);
            assert_ne!(ManifestStamp::of(&app, &watched), at, "{}", f.display());
        }
        for f in [root.join("Cargo.lock"), root.join(".cargo/config.toml")] {
            let at = ManifestStamp::of(&app, &watched);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(&f, "").unwrap();
            assert_ne!(ManifestStamp::of(&app, &watched), at, "{}", f.display());
        }
    }

    /// Regression (CrewForge): the full-stack server's watcher built on
    /// the temp half of every temp-and-rename save (`[server] changed:`
    /// with no path, a full cargo pass) and again on a batch repeating
    /// bytes it had already built. Only a batch naming a real file with
    /// new bytes builds.
    #[test]
    fn regression_the_server_watcher_ignores_scratch_only_and_repeated_batches() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        std::fs::create_dir_all(&src).unwrap();
        let (reporter, q) = capture();
        let (built_tx, built_rx) = mpsc::channel();
        let _watch = start_watch(vec![src.clone()], ReloadSignal::new(), "server", reporter, move || {
            let _ = built_tx.send(());
            Ok(Rebuilt::Unchanged)
        })
        .unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !events(&q).iter().any(|e| matches!(e, dev_events::DevEvent::Watching { .. })) {
            assert!(std::time::Instant::now() < deadline, "the watcher never started");
            std::thread::sleep(Duration::from_millis(10));
        }
        let quiet = Duration::from_millis(DEBOUNCE_MS * 4 + 500);

        // The temp file alone, written and removed: no build.
        let temp = src.join("main.rs.tmp.20647.8b2d7e43908b");
        std::fs::write(&temp, "fn main() {}\n").unwrap();
        std::fs::remove_file(&temp).unwrap();
        assert!(built_rx.recv_timeout(quiet).is_err(), "a scratch-only batch built");

        // The real file: one build.
        std::fs::write(src.join("main.rs"), "fn main() {}\n").unwrap();
        built_rx.recv_timeout(Duration::from_secs(20)).expect("the save ran the build");

        // The same bytes again (a duplicate event, a no-op rewrite): none.
        std::fs::write(src.join("main.rs"), "fn main() {}\n").unwrap();
        assert!(built_rx.recv_timeout(quiet).is_err(), "unchanged bytes built again");

        // New bytes: built.
        std::fs::write(src.join("main.rs"), "fn main() { let _ = 1; }\n").unwrap();
        built_rx.recv_timeout(Duration::from_secs(20)).expect("an edit builds");
    }

    /// The full-stack server's watcher offers each save to its in-place
    /// patch first: a save the patch applies never starts a build (no
    /// `build_started`, the build closure never runs), one it refuses
    /// builds as before, and a rebuild request skips the patch.
    #[test]
    fn a_save_the_patch_step_applies_never_builds() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        std::fs::create_dir_all(&src).unwrap();
        let (reporter, q) = capture();
        let (built_tx, built_rx) = mpsc::channel();
        let (offered_tx, offered_rx) = mpsc::channel::<Vec<PathBuf>>();
        let (_watch, control) = start_watch_patching(
            vec![src.clone()],
            ReloadSignal::new(),
            "server",
            reporter,
            false,
            move |paths: &[PathBuf], _: &Supersede| {
                let _ = offered_tx.send(paths.to_vec());
                // `apply.rs` patches; anything else rebuilds.
                if paths.iter().all(|p| p.ends_with("apply.rs")) { Patched::Applied } else { Patched::Rebuild }
            },
            move || {
                let _ = built_tx.send(());
                Ok(Rebuilt::Unchanged)
            },
        )
        .unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !events(&q).iter().any(|e| matches!(e, dev_events::DevEvent::Watching { .. })) {
            assert!(std::time::Instant::now() < deadline, "the watcher never started");
            std::thread::sleep(Duration::from_millis(10));
        }
        let quiet = Duration::from_millis(DEBOUNCE_MS * 4 + 500);

        std::fs::write(src.join("apply.rs"), "pub fn f() {}\n").unwrap();
        let offered = offered_rx.recv_timeout(Duration::from_secs(20)).expect("the save was not offered to the patch");
        assert!(offered.iter().any(|p| p.ends_with("apply.rs")), "{offered:?}");
        assert!(built_rx.recv_timeout(quiet).is_err(), "an applied patch also built");
        assert!(
            !events(&q).iter().any(|e| matches!(e, dev_events::DevEvent::BuildStarted { .. })),
            "an applied patch reported a build"
        );

        std::fs::write(src.join("rebuild.rs"), "pub fn g() {}\n").unwrap();
        offered_rx.recv_timeout(Duration::from_secs(20)).expect("the second save was not offered");
        built_rx.recv_timeout(Duration::from_secs(20)).expect("a refused patch must build");

        assert!(control.request_rebuild());
        built_rx.recv_timeout(Duration::from_secs(20)).expect("a rebuild request builds");
        assert!(offered_rx.try_recv().is_err(), "a rebuild request was offered to the patch");
    }

    /// CrewForge A18: under `--no-watch` every save arrives through a rebuild
    /// request, and any request skipped the patch step, so `--no-watch` never
    /// patched the server. A request that releases queued saves is those
    /// saves and decides like them; what it answers is still reported. One
    /// with nothing queued, or only scratch files, stays a forced build.
    #[test]
    fn regression_under_no_watch_a_request_offers_its_queued_saves_to_the_patch() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        std::fs::create_dir_all(&src).unwrap();
        let (reporter, q) = capture();
        let (built_tx, built_rx) = mpsc::channel();
        let (offered_tx, offered_rx) = mpsc::channel::<Vec<PathBuf>>();
        let (_watch, control) = start_watch_patching(
            vec![src.clone()],
            ReloadSignal::new(),
            "server",
            reporter,
            true,
            move |paths: &[PathBuf], _: &Supersede| {
                let _ = offered_tx.send(paths.to_vec());
                // By the file that decides: FSEvents can also name the fresh
                // temp directory the test created just before the watch.
                if paths.iter().any(|p| p.ends_with("rebuild.rs")) { Patched::Rebuild } else { Patched::Applied }
            },
            move || {
                let _ = built_tx.send(());
                Ok(Rebuilt::Unchanged)
            },
        )
        .unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let mut seen = Vec::new();
        while !seen.iter().any(|e| matches!(e, dev_events::DevEvent::Watching { .. })) {
            assert!(std::time::Instant::now() < deadline, "the watcher never started");
            seen.extend(events(&q));
            std::thread::sleep(Duration::from_millis(10));
        }
        let quiet = Duration::from_millis(DEBOUNCE_MS * 4 + 500);
        let wait_taken = |request: u64| {
            let deadline = std::time::Instant::now() + Duration::from_secs(20);
            let mut seen = Vec::new();
            while !seen.iter().any(|e| matches!(e, dev_events::DevEvent::RebuildTaken { request: r, .. } if *r == request)) {
                assert!(std::time::Instant::now() < deadline, "request {request} was never taken: {seen:?}");
                seen.extend(events(&q));
                std::thread::sleep(Duration::from_millis(10));
            }
        };

        // A queued save the patch applies: no build, and the request is taken.
        std::fs::write(src.join("apply.rs"), "pub fn f() {}\n").unwrap();
        assert!(offered_rx.recv_timeout(quiet).is_err(), "a save was offered before any request");
        assert!(control.request_rebuild_numbered(1));
        let offered = offered_rx.recv_timeout(Duration::from_secs(20)).expect("the queued save was not offered to the patch");
        assert!(offered.iter().any(|p| p.ends_with("apply.rs")), "{offered:?}");
        wait_taken(1);
        assert!(built_rx.recv_timeout(quiet).is_err(), "an applied patch also built");

        // A queued save the patch refuses: it builds, as that save.
        std::fs::write(src.join("rebuild.rs"), "pub fn g() {}\n").unwrap();
        std::thread::sleep(quiet);
        assert!(control.request_rebuild_numbered(2));
        offered_rx.recv_timeout(Duration::from_secs(20)).expect("the second queued save was not offered");
        built_rx.recv_timeout(Duration::from_secs(20)).expect("a refused patch must build");
        wait_taken(2);

        // Nothing queued: forced, and the patch is not asked.
        std::thread::sleep(quiet);
        assert!(control.request_rebuild_numbered(3));
        built_rx.recv_timeout(Duration::from_secs(20)).expect("a request with nothing queued forces a build");
        assert!(offered_rx.try_recv().is_err(), "a forced build was offered to the patch");

        // Only an editor's scratch file queued: no work, so the request forces too.
        std::thread::sleep(quiet);
        std::fs::write(src.join(".apply.rs.swp"), "x").unwrap();
        std::thread::sleep(quiet);
        assert!(control.request_rebuild_numbered(4));
        built_rx.recv_timeout(Duration::from_secs(20)).expect("a request whose queue is no work forces a build");
        assert!(offered_rx.try_recv().is_err(), "a scratch file was offered to the patch");
    }

    /// Two agents' rebuild requests: the second arrives while the first's
    /// build runs. It must not join that build (whose outcome then answers
    /// the first agent alone) but be taken by the next one, so a wait on
    /// request 1 ends when the first build does.
    #[test]
    fn a_request_made_during_a_build_is_taken_by_the_next_build() {
        let dir = tempfile::tempdir().unwrap();
        let (reporter, q) = capture();
        let (started_tx, started_rx) = mpsc::channel();
        let (gate_tx, gate_rx) = mpsc::channel::<()>();
        let (_watch, control) =
            start_watch_with(vec![dir.path().to_path_buf()], ReloadSignal::new(), "server", reporter, false, move || {
                let _ = started_tx.send(());
                let _ = gate_rx.recv_timeout(Duration::from_secs(20));
                Ok(Rebuilt::Unchanged)
            })
            .unwrap();
        assert!(control.request_rebuild_numbered(1));
        started_rx.recv_timeout(Duration::from_secs(20)).expect("request 1 never built");
        assert!(control.request_rebuild_numbered(2));
        gate_tx.send(()).unwrap();
        started_rx.recv_timeout(Duration::from_secs(20)).expect("request 2 never built");
        gate_tx.send(()).unwrap();
        let mut seen = Vec::new();
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        while seen.iter().filter(|e| matches!(e, dev_events::DevEvent::BuildFinished { .. })).count() < 2 {
            assert!(std::time::Instant::now() < deadline, "the builds never finished: {seen:?}");
            seen.extend(events(&q));
            std::thread::sleep(Duration::from_millis(10));
        }
        let order: Vec<String> = seen
            .iter()
            .filter_map(|e| match e {
                dev_events::DevEvent::RebuildTaken { request, .. } => Some(format!("taken {request}")),
                dev_events::DevEvent::BuildStarted { .. } => Some("started".into()),
                dev_events::DevEvent::BuildFinished { .. } => Some("finished".into()),
                dev_events::DevEvent::Superseded { .. } => Some("superseded".into()),
                _ => None,
            })
            .collect();
        assert_eq!(order, ["taken 1", "started", "finished", "taken 2", "started", "finished"]);
    }

    /// `--no-watch`: a save is queued, not built — and reported, so a
    /// status view and an agent see it — and a rebuild request runs the
    /// callback once for everything queued. A request with nothing queued
    /// still forces a build, as the panel's `r` always did.
    #[test]
    fn under_no_watch_saves_wait_for_a_rebuild_request() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        std::fs::create_dir_all(&src).unwrap();
        let (reporter, q) = capture();
        let (built_tx, built_rx) = mpsc::channel();
        let (_watch, control) =
            start_watch_with(vec![src.clone()], ReloadSignal::new(), "server", reporter, true, move || {
                let _ = built_tx.send(());
                Ok(Rebuilt::Unchanged)
            })
            .unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !events(&q).iter().any(|e| matches!(e, dev_events::DevEvent::Watching { .. })) {
            assert!(std::time::Instant::now() < deadline, "the watcher never started");
            std::thread::sleep(Duration::from_millis(10));
        }
        let quiet = Duration::from_millis(DEBOUNCE_MS * 4 + 500);

        std::fs::write(src.join("main.rs"), "fn main() {}\n").unwrap();
        std::fs::write(src.join("lib.rs"), "pub fn f() {}\n").unwrap();
        assert!(built_rx.recv_timeout(quiet).is_err(), "a save built under --no-watch");
        let queued = events(&q).into_iter().rev().find_map(|e| match e {
            dev_events::DevEvent::ChangeDetected { paths, .. } => Some(paths),
            _ => None,
        });
        let queued = queued.expect("the queued save was not reported");
        assert!(queued.iter().any(|p| p.ends_with("main.rs")) && queued.iter().any(|p| p.ends_with("lib.rs")), "{queued:?}");

        // One request: one build, for both files, reported as applying it.
        assert!(control.request_rebuild_numbered(7));
        built_rx.recv_timeout(Duration::from_secs(20)).expect("the request applied the queue");
        assert!(built_rx.recv_timeout(quiet).is_err(), "the queue built twice");
        let applied = events(&q);
        let at = |f: &dyn Fn(&dev_events::DevEvent) -> bool| applied.iter().position(|e| f(e));
        let taken = at(&|e| matches!(e, dev_events::DevEvent::RebuildTaken { request: 7, .. }));
        let started = at(&|e| matches!(e, dev_events::DevEvent::BuildStarted { .. }));
        assert!(taken.is_some() && taken < started, "request 7 must be taken before its build starts: {applied:?}");

        // Nothing queued: the request still builds.
        assert!(control.request_rebuild());
        built_rx.recv_timeout(Duration::from_secs(20)).expect("a request with nothing queued forces a build");
        assert!(events(&q).iter().any(|e| matches!(
            e,
            dev_events::DevEvent::BuildStarted { cause: dev_events::BuildCause::Forced, .. }
        )));
    }

    /// A save and its rebuild request with no gap, twice. The first request
    /// reached the loop before the watcher reported the save, so it forced a
    /// build; the second then released the FIRST save, whose bytes that build
    /// had compiled ("no change that reaches the program"), and left the new
    /// edit queued behind it.
    #[test]
    fn regression_a_request_sent_before_the_watcher_saw_a_save_still_applies_it() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        std::fs::create_dir_all(&src).unwrap();
        let (reporter, q) = capture();
        let (built_tx, built_rx) = mpsc::channel();
        let (offered_tx, offered_rx) = mpsc::channel::<Vec<(String, Option<String>)>>();
        let (_watch, control) = start_watch_patching(
            vec![src.clone()],
            ReloadSignal::new(),
            "server",
            reporter,
            true,
            move |paths: &[PathBuf], _: &Supersede| {
                let read = paths
                    .iter()
                    .map(|p| (p.file_name().unwrap().to_string_lossy().into_owned(), std::fs::read_to_string(p).ok()))
                    .collect();
                let _ = offered_tx.send(read);
                Patched::Applied
            },
            move || {
                let _ = built_tx.send(());
                Ok(Rebuilt::Unchanged)
            },
        )
        .unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !events(&q).iter().any(|e| matches!(e, dev_events::DevEvent::Watching { .. })) {
            assert!(std::time::Instant::now() < deadline, "the watcher never started");
            std::thread::sleep(Duration::from_millis(10));
        }
        let quiet = Duration::from_millis(DEBOUNCE_MS * 4 + 500);
        // What FSEvents says about the fresh directory is not a save of ours.
        std::thread::sleep(quiet);
        let offered = |file: &str, bytes: &str| {
            let got = offered_rx.recv_timeout(Duration::from_secs(20)).expect("the save was not offered");
            assert!(
                got.iter().any(|(name, read)| name == file && read.as_deref() == Some(bytes)),
                "{file} with {bytes:?} was not offered: {got:?}"
            );
        };

        std::fs::write(src.join("first.rs"), "1").unwrap();
        assert!(control.request_rebuild_numbered(1));
        offered("first.rs", "1");
        // A different file: the request cannot pick it up by re-reading the
        // one the watcher reported.
        std::fs::write(src.join("second.rs"), "2").unwrap();
        assert!(control.request_rebuild_numbered(2));
        offered("second.rs", "2");
        // The same file again, and a deletion.
        std::fs::write(src.join("second.rs"), "3").unwrap();
        assert!(control.request_rebuild_numbered(3));
        offered("second.rs", "3");
        std::fs::remove_file(src.join("first.rs")).unwrap();
        assert!(control.request_rebuild_numbered(4));
        let got = offered_rx.recv_timeout(Duration::from_secs(20)).expect("the deletion was not offered");
        assert!(got.iter().any(|(name, read)| name == "first.rs" && read.is_none()), "{got:?}");
        assert!(built_rx.try_recv().is_err(), "a request that had a save behind it built instead of offering it");

        // The late events are the saves already taken: nothing is left queued.
        events(&q);
        std::thread::sleep(quiet);
        let queued: Vec<_> =
            events(&q).into_iter().filter(|e| matches!(e, dev_events::DevEvent::ChangeDetected { .. })).collect();
        assert!(queued.is_empty(), "a save a request took was queued again: {queued:?}");

        // A request with nothing behind it is still a forced build.
        assert!(control.request_rebuild_numbered(5));
        built_rx.recv_timeout(Duration::from_secs(20)).expect("a request with nothing queued forces a build");
    }

    /// `ServerHot::try_patch` gives up when a source moved under its replay.
    /// Under `--no-watch` that save never reaches the inbox, so the retry had
    /// the same batch, gave up the same way, and spun until the next request.
    #[test]
    fn regression_under_no_watch_a_patch_that_gives_up_retries_with_the_save_that_moved() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        std::fs::create_dir_all(&src).unwrap();
        let (reporter, q) = capture();
        let (offered_tx, offered_rx) = mpsc::channel::<Vec<PathBuf>>();
        let moved = src.join("moved_under_the_replay.rs");
        let mut calls = 0;
        let (_watch, control) = start_watch_patching(
            vec![src.clone()],
            ReloadSignal::new(),
            "server",
            reporter,
            true,
            move |paths: &[PathBuf], _: &Supersede| {
                calls += 1;
                let _ = offered_tx.send(paths.to_vec());
                match calls {
                    1 => {
                        std::fs::write(&moved, "pub fn m() {}\n").unwrap();
                        Patched::Superseded
                    }
                    _ => Patched::Applied,
                }
            },
            || Ok(Rebuilt::Unchanged),
        )
        .unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !events(&q).iter().any(|e| matches!(e, dev_events::DevEvent::Watching { .. })) {
            assert!(std::time::Instant::now() < deadline, "the watcher never started");
            std::thread::sleep(Duration::from_millis(10));
        }
        std::fs::write(src.join("save.rs"), "pub fn s() {}\n").unwrap();
        assert!(control.request_rebuild_numbered(1));
        let first = offered_rx.recv_timeout(Duration::from_secs(20)).expect("the save was not offered");
        assert!(first.iter().any(|p| p.ends_with("save.rs")), "{first:?}");
        let retry = offered_rx.recv_timeout(Duration::from_secs(20)).expect("the patch was not retried");
        assert!(
            retry.iter().any(|p| p.ends_with("save.rs")) && retry.iter().any(|p| p.ends_with("moved_under_the_replay.rs")),
            "the retry must be the union: {retry:?}"
        );
    }

    /// A patch covers its own save. After a failed build the other files of
    /// the failed save still need one, so the next save builds.
    #[test]
    fn regression_a_save_after_a_failed_build_is_not_offered_to_the_patch() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        std::fs::create_dir_all(&src).unwrap();
        let (reporter, q) = capture();
        let (offered_tx, offered_rx) = mpsc::channel();
        let (built_tx, built_rx) = mpsc::channel();
        let mut builds = 0;
        let (_watch, control) = start_watch_patching(
            vec![src.clone()],
            ReloadSignal::new(),
            "server",
            reporter,
            true,
            move |paths: &[PathBuf], _: &Supersede| {
                let _ = offered_tx.send(paths.to_vec());
                Patched::Rebuild
            },
            move || {
                builds += 1;
                let _ = built_tx.send(());
                if builds == 1 {
                    anyhow::bail!("E0560")
                }
                Ok(Rebuilt::Unchanged)
            },
        )
        .unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !events(&q).iter().any(|e| matches!(e, dev_events::DevEvent::Watching { .. })) {
            assert!(std::time::Instant::now() < deadline, "the watcher never started");
            std::thread::sleep(Duration::from_millis(10));
        }
        std::fs::write(src.join("broken.rs"), "pub fn b() {}\n").unwrap();
        assert!(control.request_rebuild_numbered(1));
        offered_rx.recv_timeout(Duration::from_secs(20)).expect("the first save was not offered");
        built_rx.recv_timeout(Duration::from_secs(20)).expect("the first save did not build");

        std::fs::write(src.join("fix.rs"), "pub fn f() {}\n").unwrap();
        assert!(control.request_rebuild_numbered(2));
        built_rx.recv_timeout(Duration::from_secs(20)).expect("the save after the failure did not build");
        assert!(offered_rx.try_recv().is_err(), "the save after the failure went to the patch");
    }

    /// A patch that gives up with no file to blame has nothing a retry could
    /// change, so it builds instead of retrying forever.
    #[test]
    fn regression_under_no_watch_a_patch_that_gives_up_with_nothing_moved_builds() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        std::fs::create_dir_all(&src).unwrap();
        let (reporter, q) = capture();
        let (built_tx, built_rx) = mpsc::channel();
        let (_watch, control) = start_watch_patching(
            vec![src.clone()],
            ReloadSignal::new(),
            "server",
            reporter,
            true,
            |_: &[PathBuf], _: &Supersede| Patched::Superseded,
            move || {
                let _ = built_tx.send(());
                Ok(Rebuilt::Unchanged)
            },
        )
        .unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !events(&q).iter().any(|e| matches!(e, dev_events::DevEvent::Watching { .. })) {
            assert!(std::time::Instant::now() < deadline, "the watcher never started");
            std::thread::sleep(Duration::from_millis(10));
        }
        std::fs::write(src.join("save.rs"), "pub fn s() {}\n").unwrap();
        assert!(control.request_rebuild_numbered(1));
        built_rx.recv_timeout(Duration::from_secs(20)).expect("the patch retried forever instead of building");
    }

    #[test]
    fn a_request_takes_what_moved_on_disk_unless_the_watcher_saw_those_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let a = root.join("a.rs");
        std::fs::write(&a, "a").unwrap();
        let q = Queued::default();
        q.follow(std::slice::from_ref(&root));
        assert!(q.take().is_empty(), "files present when it started following are no saves");

        std::fs::write(&a, "a2").unwrap();
        assert_eq!(q.take(), [a.clone()]);
        assert!(q.take().is_empty(), "taken once");
        assert!(!q.seen.lock().unwrap().moved(&a), "the late event for it is a duplicate");

        // Rewritten with bytes the watcher has seen: its batch is held, or
        // already taken. Not a new save.
        std::fs::write(&a, "a3").unwrap();
        q.seen.lock().unwrap().moved(&a);
        assert!(q.take().is_empty(), "bytes already seen are not new");

        std::fs::remove_file(&a).unwrap();
        assert_eq!(q.take(), [a.clone()]);
        assert!(!q.seen.lock().unwrap().moved(&a), "the late event for a deletion is a duplicate");
    }

    #[test]
    fn a_rebuild_request_takes_the_queue_or_forces_a_build() {
        let q = Queued::default();
        let reporter = dev_events::Reporter::new();
        assert!(matches!(release(WatchMsg::Rebuild(None), Some(&q))[..], [WatchMsg::Rebuild(None)]), "nothing queued: forced");
        assert!(q.hold(vec![PathBuf::from("/w/src/a.rs"), PathBuf::from("/w/src/b.rs")], true, "web", &reporter));
        assert!(q.hold(vec![PathBuf::from("/w/src/a.rs")], true, "web", &reporter), "a file saved twice");
        assert!(!q.hold(vec![PathBuf::from("/w/src/.a.rs.swp")], true, "web", &reporter), "scratch files are no work");
        match &release(WatchMsg::Rebuild(Some(5)), Some(&q))[..] {
            [WatchMsg::Paths(p), WatchMsg::Request(5)] => {
                assert_eq!(p, &vec![PathBuf::from("/w/src/a.rs"), PathBuf::from("/w/src/b.rs")])
            }
            _ => panic!("the queue was not released, or the request it answers was lost"),
        }
        assert!(q.take().is_empty(), "releasing empties the queue");
        // Without --no-watch every message is its own.
        assert!(matches!(release(WatchMsg::Rebuild(Some(6)), None)[..], [WatchMsg::Rebuild(Some(6))]));
    }

    /// A save is reported by the files it saved, once each — not by the
    /// scratch files the editor (or `sed -i`) wrote beside them, which the
    /// live panel showed as `.!21378!app.rs, app.rs`.
    #[test]
    fn regression_a_save_is_reported_without_editor_scratch_files() {
        let p = |s: &str| PathBuf::from(s);
        assert_eq!(
            saved_paths(&[
                p("/w/src/.!21378!app.rs"),
                p("/w/src/app.rs"),
                p("/w/src/.app.rs.swp"),
                p("/w/src/app.rs~"),
                p("/w/src/#app.rs#"),
                p("/w/src/app.rs"),
            ]),
            vec![p("/w/src/app.rs")]
        );
    }

    /// Regression: a temp-and-rename save (editor/agent writes, GNU
    /// `sed -i`) never hot-patched. The
    /// watcher delivered the temp file alone in one batch; it read as an
    /// empty save, which rebuilds, and the renamed file's batch then
    /// superseded that rebuild and owed a reload. A batch of only scratch
    /// files is no work; the one naming the final path is the save.
    #[test]
    fn regression_a_temp_and_rename_save_does_not_rebuild_on_the_temp_file() {
        let p = |s: &str| PathBuf::from(s);
        for temp in [
            "/w/src/sketches/skeleton.rs.tmp.20647.8b2d7e43908b",
            "/w/src/sketches/sedAaNZmz",
        ] {
            assert!(!names_work(&[p(temp)], true), "{temp} alone is not a save");
            assert!(saved_paths(&[p(temp)]).is_empty(), "{temp} alone must not supersede work in flight");
            assert!(names_work(&[p(temp), p("/w/src/sketches/skeleton.rs")], true));
        }
        // What still does work: a watcher batch that named something real,
        // a non-Rust file (a manifest edit rebuilds), and an empty but
        // successful batch (resume's offline edits arrive that way).
        assert!(names_work(&[p("/w/Cargo.toml")], true));
        assert!(names_work(&[], true));
        assert!(!names_work(&[], false));
    }

    /// A rebuild request needs a running watch loop to go to.
    #[test]
    fn a_rebuild_request_reaches_the_watch_loop_inbox() {
        let signal = ReloadSignal::new();
        assert!(!signal.request_rebuild(), "no loop yet: the request must say it went nowhere");
        let (tx, rx) = mpsc::channel();
        *signal.rebuild.lock().unwrap() = Some(tx);
        assert!(signal.request_rebuild());
        assert!(matches!(rx.try_recv(), Ok(WatchMsg::Rebuild(None))));
        assert!(signal.request_rebuild_numbered(9));
        assert!(matches!(rx.try_recv(), Ok(WatchMsg::Rebuild(Some(9)))));
    }

    /// Regression: the web watcher opened its inbox only after the first
    /// build returned, so an agent's `dev_session` `rebuild` during that build was
    /// refused (no watcher to go to) and its request number went
    /// nowhere. The request now queues and the loop takes it first.
    #[test]
    fn regression_a_rebuild_requested_during_the_first_build_is_queued() {
        let signal = ReloadSignal::new();
        let (took, _tx, rx) = with_inbox(&signal, || signal.request_rebuild_numbered(3));
        assert!(took, "a request during the first build must be accepted");
        assert!(matches!(rx.try_recv(), Ok(WatchMsg::Rebuild(Some(3)))));
    }

    /// Regression: a FAILED rebuild still rescanned, so the archives
    /// described source that never ran. A library shape edit that did not
    /// compile, then a body-only fix to it, was planned as a hot patch
    /// over a base that never had the new shape. The archives stay put on
    /// failure, and advance on success.
    #[test]
    fn regression_a_failed_rebuild_does_not_advance_the_archives() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let mut ws = two_crate_workspace(&root);
        let file = root.join("lab-shared/src/lib.rs");
        // A shape edit that (in this story) does not compile.
        std::fs::write(&file, "pub fn v(n: u32) -> u32 { n + 1 }\n").unwrap();
        let memo = Arc::new(dev_overlay::ScanMemo::default());
        let reporter = dev_events::Reporter::new();
        let scan = RebuildScan::start(&ws, &root, &memo, None);
        let built: Result<()> =
            rebuild_with_snapshot(&mut ws, scan, &reporter, || anyhow::bail!("E0308"), |b| b);
        assert!(built.is_err());
        // The fix is body-only relative to the FAILED source...
        std::fs::write(&file, "pub fn v(n: u32) -> u32 { n + 2 }\n").unwrap();
        let saved = read_saved(&ws, &[file.clone()]);
        assert!(
            matches!(ws.decide(&saved, false), dev_overlay::WorkspaceDecision::Rebuild(_)),
            "...but the running base never had that shape: it must rebuild"
        );

        // A rebuild that succeeds installs what it compiled.
        let scan = RebuildScan::start(&ws, &root, &memo, None);
        rebuild_with_snapshot(&mut ws, scan, &reporter, || Ok(()), |b| b).unwrap();
        assert!(ws.crates.contains_key("lab-shared"), "the reload kept the workspace");
        std::fs::write(&file, "pub fn v(n: u32) -> u32 { n + 3 }\n").unwrap();
        let saved = read_saved(&ws, &[file]);
        assert!(matches!(ws.decide(&saved, false), dev_overlay::WorkspaceDecision::HotPatch(_)));
    }

    /// Regression (#460, CrewForge): a `--no-watch` rebuild request released
    /// a batch of the app's `Cargo.toml` (a dependency bump) and an `.rs`
    /// file re-saved with identical bytes. `read_saved` skips the manifest,
    /// the `.rs` file alone decides `Unchanged`, and the loop answered "no
    /// UI or code change": the page kept the old dependencies. A watching
    /// session batching the same two files took the same path. The web loop
    /// needs a real bundle build to run, so this covers the decision it
    /// takes before `handle_save`.
    #[test]
    fn regression_a_manifest_edit_beside_an_unchanged_file_rebuilds() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let ws = two_crate_workspace(&root);
        let manifest = root.join("Cargo.toml");
        let app = root.join("src/lib.rs");
        let batch = vec![app.clone(), manifest.clone()];

        let saved = read_saved(&ws, &batch);
        assert!(
            matches!(ws.decide(&saved, false), dev_overlay::WorkspaceDecision::Unchanged),
            "decided from the files it reads, the batch looks like nothing"
        );
        let undescribed = undescribed_change(&ws, &batch);
        assert_eq!(undescribed.as_deref(), Some(manifest.as_path()));
        assert!(owed_rebuild(false, false, false, undescribed.is_some()).is_some(), "so it must rebuild");

        // Every other file the archives cannot judge is the same case; a
        // batch of `.rs` files that read, or of scratch files, is not.
        let lock = root.join("Cargo.lock");
        std::fs::write(&lock, "# lock\n").unwrap();
        assert!(undescribed_change(&ws, &[app.clone(), lock]).is_some());
        let gone = root.join("lab-shared/src/gone.rs");
        assert!(undescribed_change(&ws, &[app.clone(), gone]).is_some(), "a deleted file");
        assert!(undescribed_change(&ws, &[app.clone(), root.join("src/lib.rs.tmp.1.ab")]).is_none());
        assert!(undescribed_change(&ws, &[app, root.join("lab-shared/src/lib.rs")]).is_none());
    }

    /// Regression (CrewForge): a batch failed to build, and a fix restored
    /// one of its files to the built text. Decided alone that file is
    /// unchanged, so the answer was "no UI or code change" with the batch's
    /// other file never built and the page on the old code, until a restart.
    /// The web loop needs a real bundle build to run, so this covers the
    /// decision it takes; the watcher loop's half has its own test below.
    #[test]
    fn regression_a_save_after_a_failed_rebuild_is_not_answered_unchanged() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let mut ws = two_crate_workspace(&root);
        let app = root.join("src/lib.rs");
        let built_text = std::fs::read_to_string(&app).unwrap();
        // The batch: a shape edit in the library, a broken call in the app.
        std::fs::write(root.join("lab-shared/src/lib.rs"), "pub fn v(n: u32) -> u32 { n }\n").unwrap();
        std::fs::write(&app, "pub fn app() -> u32 { lab_shared::w() }\n").unwrap();
        let memo = Arc::new(dev_overlay::ScanMemo::default());
        let reporter = dev_events::Reporter::new();
        let scan = RebuildScan::start(&ws, &root, &memo, None);
        let built: Result<()> =
            rebuild_with_snapshot(&mut ws, scan, &reporter, || anyhow::bail!("E0560"), |b| b);
        assert!(built.is_err());

        // The fix restores the app's file. The library is still unbuilt.
        std::fs::write(&app, built_text).unwrap();
        let saved = read_saved(&ws, &[app]);
        assert!(
            matches!(ws.decide(&saved, false), dev_overlay::WorkspaceDecision::Unchanged),
            "decided from its own files, the save looks like nothing"
        );
        assert!(owed_rebuild(false, false, true, false).is_some(), "so a failed build must owe one");
        assert!(owed_rebuild(false, false, false, false).is_none(), "and a good one owes nothing");
    }

    /// Regression: a rebuild-tier save on CrewForge reloaded the page
    /// ~13 s after the save although its build was done in ~6 s. The
    /// rebuild joined the archive scan (every crate of the workspace,
    /// rescanned) BEFORE it published the reload, and nothing on the event
    /// stream covered the wait. The reload (`then`) now runs while the
    /// scan is still going; the scan is joined after it, and installed.
    #[test]
    fn regression_a_rebuild_publishes_its_reload_before_the_archive_scan_finishes() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let mut ws = two_crate_workspace(&root);
        let fresh = ws.clone();
        // The scan cannot finish until `then` has run — or, when `then`
        // waits on the scan (the bug), until the gate times out.
        let (gate_tx, gate_rx) = mpsc::channel::<()>();
        let scan_done = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let done = scan_done.clone();
        let scan = RebuildScan::spawn(move || {
            let _ = gate_rx.recv_timeout(Duration::from_secs(5));
            done.store(true, Ordering::SeqCst);
            fresh
        });
        let (reporter, q) = capture();
        let published_while_scanning = rebuild_with_snapshot(&mut ws, scan, &reporter, || Ok(()), |b| {
            b.unwrap();
            let scanning = !scan_done.load(Ordering::SeqCst);
            // Ignored: a scan that already timed out has hung up.
            let _ = gate_tx.send(());
            scanning
        });
        assert!(published_while_scanning, "the reload waited on the archive scan");
        assert!(scan_done.load(Ordering::SeqCst), "the scan is joined before the rebuild returns");
        // The wait for the scan, past the reload, is on the stream.
        let evs = events(&q);
        let stage = |e: &dev_events::DevEvent, started: bool| match e {
            dev_events::DevEvent::StageStarted { target, stage } => {
                started && target == TARGET && stage == ARCHIVE_SCAN_STAGE
            }
            dev_events::DevEvent::StageFinished { target, stage, .. } => {
                !started && target == TARGET && stage == ARCHIVE_SCAN_STAGE
            }
            _ => false,
        };
        let started = evs.iter().position(|e| stage(e, true)).expect("archive-scan stage started");
        let finished = evs.iter().position(|e| stage(e, false)).expect("archive-scan stage finished");
        assert!(started < finished, "{evs:?}");
    }

    /// A scan that finished before the reload went out is not a wait:
    /// no stage is reported for it.
    #[test]
    fn a_scan_done_before_the_reload_reports_no_stage() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let mut ws = two_crate_workspace(&root);
        let fresh = ws.clone();
        let scan = RebuildScan::spawn(move || fresh);
        let (reporter, q) = capture();
        rebuild_with_snapshot(&mut ws, scan, &reporter, || Ok(()), |b| {
            b.unwrap();
            // Let the (instant) scan thread finish first.
            std::thread::sleep(Duration::from_millis(200));
        });
        assert!(
            !events(&q).iter().any(|e| matches!(e, dev_events::DevEvent::StageStarted { .. })),
            "nothing was waited for"
        );
    }

    /// After a rebuild, only the crates whose sources moved are scanned
    /// again; the rest come from the memo, byte-identical to a fresh scan.
    /// A crate whose sources DID move is never served from the memo.
    #[test]
    fn a_rebuild_rescans_only_the_crates_whose_sources_moved() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        two_crate_workspace(&root);
        let memo = Arc::new(dev_overlay::ScanMemo::default());
        let mut ws = load_workspace(&root, &memo, None);
        let app_before = ws.crates["app"].archive.clone().expect("app scanned");

        let file = root.join("lab-shared/src/lib.rs");
        std::fs::write(&file, "pub fn v() -> u32 { 2 }\npub fn w() {}\n").unwrap();
        let scan = RebuildScan::start(&ws, &root, &memo, None);
        rebuild_with_snapshot(&mut ws, scan, &dev_events::Reporter::new(), || Ok(()), |b| b).unwrap();

        let fresh = |dir: &Path| dev_overlay::scan_crate(dir).unwrap();
        // The moved crate: what a scan of the new source produces.
        assert_eq!(ws.crates["lab-shared"].archive.as_ref(), Some(&fresh(&root.join("lab-shared"))));
        // The untouched one: reused, and identical to a fresh scan.
        assert_eq!(ws.crates["app"].archive.as_ref(), Some(&app_before));
        assert_eq!(app_before, fresh(&root));
    }

    /// `--experimental-build` is the session's, not the workspace's: a
    /// rebuild installs a workspace re-read from `cargo metadata`, and
    /// the next save must still be decided with additive patches on (or
    /// off) as the session started.
    #[test]
    fn a_rebuild_keeps_the_sessions_additive_choice() {
        for additive in [true, false] {
            let tmp = tempfile::tempdir().unwrap();
            let root = tmp.path().canonicalize().unwrap();
            two_crate_workspace(&root);
            let memo = Arc::new(dev_overlay::ScanMemo::default());
            let mut ws = load_workspace(&root, &memo, None);
            ws.additive = additive;
            let scan = RebuildScan::start(&ws, &root, &memo, None);
            rebuild_with_snapshot(&mut ws, scan, &dev_events::Reporter::new(), || Ok(()), |b| b).unwrap();
            assert_eq!(ws.additive, additive);
        }
    }

    /// The memo hands back only SCANS. An overlay patch advances a
    /// workspace archive to the new sources' digests but keeps the old
    /// build's site keys; a rebuild must re-key it from a fresh scan, so
    /// an archive must never be served as the scan of its sources.
    #[test]
    fn the_scan_memo_never_serves_an_advanced_archive() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(
            root.join("Cargo.toml"),
            "[package]\nname = \"memo-probe\"\nversion = \"0.0.0\"\nedition = \"2021\"\n",
        )
        .unwrap();
        let lib = root.join("src/lib.rs");
        let b = "fn b() -> Element { ui! { text(\"b\") } }\n";
        std::fs::write(&lib, format!("fn a() -> Element {{ ui! {{ text(\"a\") }} }}\n{b}")).unwrap();
        let memo = dev_overlay::ScanMemo::default();
        let read = |ws: &dev_overlay::Workspace| ws.read_sources(["memo-probe"]);
        let ws = dev_overlay::Workspace::single("memo-probe", &root, "memo_probe");
        let first = dev_overlay::Workspace::scan_read_reusing(&root, "memo-probe", read(&ws), &|| false, &memo)
            .unwrap();
        // `a`'s body gains a line — an overlay-tier edit — which shifts
        // `b` a line down: a fresh scan re-keys `b`, the advanced archive
        // keeps the key the running binary has.
        std::fs::write(&lib, format!("fn a() -> Element {{ ui! {{\n text(\"a\") }} }}\n{b}")).unwrap();
        let mut advanced = first[0].1.clone().unwrap();
        dev_overlay::advance_archive(
            &mut advanced,
            &[dev_overlay::ChangedFile {
                path: "src/lib.rs".into(),
                text: std::fs::read_to_string(&lib).unwrap(),
            }],
        );
        let again = dev_overlay::Workspace::scan_read_reusing(&root, "memo-probe", read(&ws), &|| false, &memo)
            .unwrap();
        let rescanned = again[0].1.clone().unwrap();
        assert_eq!(rescanned, dev_overlay::scan_crate(&root).unwrap(), "a moved crate is scanned");
        assert_eq!(advanced.build_key(), rescanned.build_key(), "same sources, same key...");
        assert_ne!(advanced, rescanned, "...but the advanced archive is not the scan");
    }

    /// Regression: `IDEALYST_HOTPATCH_NO_SEED=` (exported empty) turned
    /// the seed off, and the first save of that session compiled cold.
    #[test]
    fn regression_an_empty_no_seed_value_leaves_seeding_on() {
        assert!(seeding_enabled(None));
        assert!(seeding_enabled(Some("".into())));
        assert!(seeding_enabled(Some("0".into())));
        assert!(!seeding_enabled(Some("1".into())));
    }

    /// A fake save loop for [`run_save`]: a "file" whose version a writer
    /// thread bumps (sending a batch, then counting it, as the watcher
    /// does), and an attempt that reads it, builds for `build` (asking the
    /// token every few ms when `cancellable`, like a hot patch; ignoring it
    /// like a rebuild), and applies unless superseded.
    struct FakeSaves {
        file: Arc<AtomicU64>,
        saves: Arc<SaveLog>,
        tx: mpsc::Sender<u64>,
        rx: mpsc::Receiver<u64>,
    }

    impl FakeSaves {
        fn new() -> Self {
            let (tx, rx) = mpsc::channel();
            Self { file: Arc::default(), saves: Arc::default(), tx, rx }
        }

        /// Write version `v` of the file and report the save.
        fn save(&self, v: u64) {
            self.file.store(v, Ordering::SeqCst);
            notify_save(&self.tx, &self.saves, true, v);
        }

        /// Writes `versions` in the background, `gap` apart, after `delay`.
        fn writer(&self, delay: Duration, gap: Duration, versions: std::ops::RangeInclusive<u64>) -> JoinHandle<()> {
            let (file, saves, tx) = (self.file.clone(), self.saves.clone(), self.tx.clone());
            thread::spawn(move || {
                thread::sleep(delay);
                for v in versions {
                    file.store(v, Ordering::SeqCst);
                    notify_save(&tx, &saves, true, v);
                    thread::sleep(gap);
                }
            })
        }

        /// Run the first save (already written) to its end. Returns the
        /// versions applied and the number of attempts superseded.
        fn run(&self, first: u64, build: Duration, cancellable: bool, limit: Duration) -> (Vec<u64>, usize) {
            let mut applied = Vec::new();
            let mut superseded = 0;
            let first = self.rx.recv_timeout(Duration::from_secs(5)).map(|m| vec![m]).unwrap_or(vec![first]);
            run_save(&self.rx, &self.saves, first, limit, |_batches, token| {
                let read = self.file.load(Ordering::SeqCst);
                let until = Instant::now() + build;
                while Instant::now() < until {
                    if cancellable && token.is_superseded() {
                        superseded += 1;
                        return Attempt::Superseded;
                    }
                    thread::sleep(Duration::from_millis(2));
                }
                if token.is_superseded() {
                    superseded += 1;
                    return Attempt::Superseded;
                }
                applied.push(read);
                Attempt::Finished
            });
            (applied, superseded)
        }
    }

    /// The replacement for the 400 ms quiet window: a save's work starts
    /// at once, and a burst that lands during it (format-on-save's second
    /// write, a multi-file edit) restarts it, killing the build in flight.
    /// The burst still ends in ONE applied result, from the FINAL
    /// contents.
    #[test]
    fn a_burst_during_a_running_build_applies_once_with_the_latest_content() {
        let f = FakeSaves::new();
        f.save(1);
        // Four more saves 40 ms apart, while the 300 ms "patch" runs.
        let writer = f.writer(Duration::from_millis(30), Duration::from_millis(40), 2..=5);
        let (applied, superseded) = f.run(1, Duration::from_millis(300), true, Duration::from_secs(3));
        writer.join().unwrap();
        assert_eq!(applied, vec![5], "one apply, of the last write");
        assert!(superseded >= 1, "the in-flight work must have been restarted");
        assert!(f.rx.try_recv().is_err(), "every batch of the burst was folded into the save");
    }

    /// A build that cannot be killed (the full rebuild: it writes the
    /// served bundle in place) still runs to its end, but its result is
    /// stale once a newer save has arrived, and is never applied.
    #[test]
    fn a_stale_result_is_discarded_and_the_restart_applies() {
        let f = FakeSaves::new();
        f.save(1);
        let writer = f.writer(Duration::from_millis(50), Duration::ZERO, 2..=2);
        let started = Instant::now();
        let (applied, superseded) = f.run(1, Duration::from_millis(200), false, Duration::from_secs(3));
        writer.join().unwrap();
        assert_eq!(applied, vec![2], "version 1's result was stale and must not be applied");
        assert_eq!(superseded, 1);
        assert!(
            started.elapsed() >= Duration::from_millis(400),
            "the uncancellable build ran to the end before the restart: {:?}",
            started.elapsed()
        );
    }

    /// Regression (found measuring the lab): supersession was judged by
    /// when the check ran, so a 4 s rebuild — longer than the limit — was
    /// never superseded by a save made 300 ms into it: the stale bundle
    /// was reloaded, then the newer save applied on top. What counts is
    /// when the newer save ARRIVED.
    #[test]
    fn regression_a_save_early_in_a_build_longer_than_the_limit_still_supersedes_it() {
        let f = FakeSaves::new();
        f.save(1);
        let writer = f.writer(Duration::from_millis(50), Duration::ZERO, 2..=2);
        let (applied, superseded) =
            f.run(1, Duration::from_millis(400), false, Duration::from_millis(200));
        writer.join().unwrap();
        assert_eq!(applied, vec![2], "the stale result of the long build was applied");
        assert_eq!(superseded, 1);
    }

    /// The flip side: a save that arrives after the limit supersedes
    /// nothing, even while the work is still running.
    #[test]
    fn a_save_after_the_limit_supersedes_nothing() {
        let f = FakeSaves::new();
        f.save(1);
        let writer = f.writer(Duration::from_millis(250), Duration::ZERO, 2..=2);
        let (applied, superseded) =
            f.run(1, Duration::from_millis(400), true, Duration::from_millis(200));
        writer.join().unwrap();
        assert_eq!((applied, superseded), (vec![1], 0));
        assert_eq!(f.rx.try_recv().ok(), Some(2), "the late save is left for the next run");
    }

    /// A lone save starts its work at once: no quiet window, so a save
    /// with nothing after it is applied after its build and nothing more.
    #[test]
    fn a_lone_save_starts_at_once() {
        let f = FakeSaves::new();
        f.save(7);
        let started = Instant::now();
        let (applied, superseded) = f.run(7, Duration::from_millis(20), true, Duration::from_secs(3));
        assert_eq!((applied, superseded), (vec![7], 0));
        assert!(
            started.elapsed() < Duration::from_millis(200),
            "a lone save must not wait for anything: {:?}",
            started.elapsed()
        );
    }

    /// A CONTINUOUS stream of writes must not supersede the work forever —
    /// that starves the build and reproduces "my change never shows up"
    /// from the other direction. Past the limit, the work in flight is
    /// applied; what arrived meanwhile is the next save.
    #[test]
    fn a_continuous_stream_still_applies_by_the_deadline() {
        let f = FakeSaves::new();
        f.save(1);
        let stop = Arc::new(AtomicU64::new(0));
        let writer = {
            let (file, saves, tx, stop) = (f.file.clone(), f.saves.clone(), f.tx.clone(), stop.clone());
            thread::spawn(move || {
                let mut v = 2;
                while stop.load(Ordering::Acquire) == 0 {
                    file.store(v, Ordering::SeqCst);
                    notify_save(&tx, &saves, true, v);
                    v += 1;
                    thread::sleep(Duration::from_millis(20));
                }
            })
        };
        let limit = Duration::from_millis(400);
        let started = Instant::now();
        let (applied, superseded) = f.run(1, Duration::from_millis(100), true, limit);
        let elapsed = started.elapsed();
        stop.store(1, Ordering::Release);
        writer.join().unwrap();
        assert_eq!(applied.len(), 1, "the save ends in an apply despite the stream");
        assert!(superseded >= 1, "the stream did supersede while the burst was young");
        assert!(elapsed >= limit, "superseded until the limit: {elapsed:?}");
        assert!(
            elapsed < limit + Duration::from_millis(400),
            "applied within one build of the limit: {elapsed:?}"
        );
    }

    /// Only a save counts: a batch of nothing but editor scratch files
    /// (vim rewriting its `.swp`) must not restart a patch.
    #[test]
    fn a_scratch_file_batch_does_not_supersede() {
        let batch = |p: &str| {
            Ok(vec![notify_debouncer_mini::DebouncedEvent {
                path: PathBuf::from(p),
                kind: notify_debouncer_mini::DebouncedEventKind::Any,
            }])
        };
        let mut seen = SeenContent::default();
        assert_eq!(seen.classify(&batch("/w/src/app.rs")), Batch::Save);
        assert_eq!(seen.classify(&batch("/w/src/.app.rs.swp")), Batch::Other);
        assert_eq!(seen.classify(&Err(notify_debouncer_mini::notify::Error::generic("x"))), Batch::Other);
    }

    /// Regression: CrewForge's devcontainer delivered every save as two
    /// watcher batches, and the second — the same bytes — superseded the
    /// hot patch the first had started ("hot patch superseded by a newer
    /// save after 1375 ms", then a restart from scratch). A batch naming
    /// only files whose bytes the watcher has already seen is dropped.
    #[test]
    fn regression_a_duplicate_event_for_an_unchanged_save_is_not_a_save() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("app.rs");
        let swp = tmp.path().join(".app.rs.swp");
        let batch = |paths: &[&Path]| {
            Ok(paths
                .iter()
                .map(|p| notify_debouncer_mini::DebouncedEvent {
                    path: p.to_path_buf(),
                    kind: notify_debouncer_mini::DebouncedEventKind::Any,
                })
                .collect())
        };
        let mut seen = SeenContent::default();

        std::fs::write(&file, "fn a() {}\n").unwrap();
        assert_eq!(seen.classify(&batch(&[&file])), Batch::Save, "the first sight of a file is a save");
        assert_eq!(seen.classify(&batch(&[&file])), Batch::Unchanged, "the duplicate event");

        std::fs::write(&file, "fn a() { 1; }\n").unwrap();
        assert_eq!(seen.classify(&batch(&[&file])), Batch::Save, "new bytes are a save");
        // Rewritten with the same bytes (an editor's second write, a
        // format-on-save that changed nothing).
        std::fs::write(&file, "fn a() { 1; }\n").unwrap();
        assert_eq!(seen.classify(&batch(&[&file])), Batch::Unchanged);

        // Scratch files alone stay what they were: not a save, still sent.
        std::fs::write(&swp, "x").unwrap();
        assert_eq!(seen.classify(&batch(&[&swp])), Batch::Other);
        // An unchanged save beside a scratch file: not a save, still sent.
        assert_eq!(seen.classify(&batch(&[&file, &swp])), Batch::Other);
        // A changed file beside an unchanged one is a save — and both are
        // recorded, so the next duplicate of that batch is dropped.
        let other = tmp.path().join("b.rs");
        std::fs::write(&other, "fn b() {}\n").unwrap();
        assert_eq!(seen.classify(&batch(&[&file, &other])), Batch::Save);
        assert_eq!(seen.classify(&batch(&[&file, &other])), Batch::Unchanged);

        // A deleted file always counts, and is forgotten: recreating it
        // with its old bytes is a save again.
        std::fs::remove_file(&file).unwrap();
        assert_eq!(seen.classify(&batch(&[&file])), Batch::Save);
        std::fs::write(&file, "fn a() { 1; }\n").unwrap();
        assert_eq!(seen.classify(&batch(&[&file])), Batch::Save);

        assert_eq!(seen.classify(&Err(notify_debouncer_mini::notify::Error::generic("x"))), Batch::Other);
    }

    /// A hot patch overtaken by a newer save is never pushed, and the
    /// archives stay where they were, so the restart decides the union
    /// against what the page actually runs.
    #[test]
    fn regression_a_superseded_hot_patch_is_not_pushed() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let mut ws = two_crate_workspace(&root);
        let file = root.join("lab-shared/src/lib.rs");
        std::fs::write(&file, "pub fn v() -> u32 { 2 }\n").unwrap();
        let saved = read_saved(&ws, &[file.clone()]);
        let signal = ReloadSignal::new();
        let (reporter, q) = capture();
        // Atomic, not a `Cell`: the scan beside the patch asks it too, from
        // its own thread.
        let newer_save = std::sync::atomic::AtomicBool::new(false);
        let mut build = |_: &[build_web::hotpatch_build::PatchCrate], _: OnStep<'_>| {
            // The author saves again while rustc runs; the build finishes
            // anyway (it was not polling), and the check before the push
            // catches it.
            std::fs::write(&file, "pub fn v() -> u32 { 3 }\n").unwrap();
            newer_save.store(true, std::sync::atomic::Ordering::SeqCst);
            patched_ok()
        };
        let got = handle_save(&mut ws, &root, &dev_overlay::ScanMemo::default(), &saved, false, &signal, &reporter, &mut build, &|| {
            newer_save.load(std::sync::atomic::Ordering::SeqCst)
        });
        assert!(matches!(got, Handled::Superseded(dev_events::SupersededWork::HotPatch)), "{got:?}");
        assert!(signal.patches_since(0).is_empty(), "a stale patch reached the page");
        assert!(
            !events(&q).iter().any(|e| matches!(e, dev_events::DevEvent::PatchBuilt { .. })),
            "a stale patch was reported as built"
        );
        // Not advanced: the restart still sees a body edit to patch.
        let next = read_saved(&ws, &[file]);
        assert!(matches!(ws.decide(&next, false), dev_overlay::WorkspaceDecision::HotPatch(_)));
    }

    /// Regression: a superseded hot patch waited for the archive scan
    /// beside it to finish before the restart could begin — 1.4 s on
    /// CrewForge's projects crate, paid on every save its editor reported
    /// twice ("hot patch superseded by a newer save after 1375 ms"). The
    /// scan now asks the same question the replays do and stops.
    ///
    /// Asserted by what the scan WRITES rather than by a clock: a scan
    /// that ran to the end leaves a descriptor set for the saved sources
    /// in the crate's overlay dir; one that honoured the supersession
    /// leaves the dir untouched. The newer save is already in when the
    /// scan starts, so the outcome does not depend on thread timing.
    #[test]
    fn regression_a_superseded_hot_patch_does_not_wait_for_the_archive_scan() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let mut ws = two_crate_workspace(&root);
        let file = root.join("lab-shared/src/lib.rs");
        std::fs::write(&file, "pub fn v() -> u32 { 2 }\n").unwrap();
        let saved = read_saved(&ws, &[file]);
        assert!(matches!(ws.decide(&saved, false), dev_overlay::WorkspaceDecision::HotPatch(_)));
        let overlay = dev_overlay::crate_overlay_dir(&root, &ws.tip, "lab-shared");
        let listing = || -> std::collections::BTreeSet<PathBuf> {
            std::fs::read_dir(&overlay).map(|d| d.map(|e| e.unwrap().path()).collect()).unwrap_or_default()
        };
        let before = listing();
        let signal = ReloadSignal::new();
        let (reporter, _) = capture();
        let mut build = |_: &[build_web::hotpatch_build::PatchCrate], _: OnStep<'_>| Err(PatchFailure::Superseded);
        let got = handle_save(&mut ws, &root, &dev_overlay::ScanMemo::default(), &saved, false, &signal, &reporter, &mut build, &|| true);
        assert!(matches!(got, Handled::Superseded(dev_events::SupersededWork::HotPatch)), "{got:?}");
        assert_eq!(listing(), before, "the scan ran on after the patch was superseded");
    }

    /// A patch whose replays were killed is superseded, not failed: no
    /// `patch_failed`, and no rebuild.
    #[test]
    fn a_killed_patch_is_superseded_not_failed() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let mut ws = two_crate_workspace(&root);
        let file = root.join("lab-shared/src/lib.rs");
        std::fs::write(&file, "pub fn v() -> u32 { 2 }\n").unwrap();
        let saved = read_saved(&ws, &[file]);
        let signal = ReloadSignal::new();
        let (reporter, q) = capture();
        let mut build = |_: &[build_web::hotpatch_build::PatchCrate], _: OnStep<'_>| Err(PatchFailure::Superseded);
        let got = handle_save(&mut ws, &root, &dev_overlay::ScanMemo::default(), &saved, false, &signal, &reporter, &mut build, &|| true);
        assert!(matches!(got, Handled::Superseded(dev_events::SupersededWork::HotPatch)), "{got:?}");
        assert!(!events(&q).iter().any(|e| matches!(e, dev_events::DevEvent::PatchFailed { .. })));
    }

    /// An overlay decided in the instant a newer save landed is dropped
    /// before the push, and the archives are not advanced.
    #[test]
    fn a_superseded_overlay_is_not_pushed() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().canonicalize().unwrap();
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("Cargo.toml"), "[package]\nname = \"probe\"\nversion = \"0.0.0\"\n")
            .unwrap();
        std::fs::write(dir.join("src/lib.rs"), "fn a() { ui! { text { \"a\" } } }\n").unwrap();
        let mut ws = dev_overlay::Workspace::single("probe", &dir, "probe");
        ws.rescan(&dir, ["probe"]);
        std::fs::write(dir.join("src/lib.rs"), "fn a() { ui! { text { \"b\" } } }\n").unwrap();
        let saved = read_saved(&ws, &[dir.join("src/lib.rs")]);
        assert!(matches!(ws.decide(&saved, false), dev_overlay::WorkspaceDecision::Patch(_)));
        let signal = ReloadSignal::new();
        let (reporter, _) = capture();
        let mut build = |_: &[build_web::hotpatch_build::PatchCrate], _: OnStep<'_>| patched_ok();
        let got = handle_save(&mut ws, &dir, &dev_overlay::ScanMemo::default(), &saved, false, &signal, &reporter, &mut build, &|| true);
        assert!(matches!(got, Handled::Superseded(dev_events::SupersededWork::Overlay)), "{got:?}");
        assert!(signal.patches_since(0).is_empty());
        assert!(matches!(ws.decide(&saved, false), dev_overlay::WorkspaceDecision::Patch(_)), "archives moved");
    }

    /// `welcome_phrase.rs` of the app `idealyst init` generates: the
    /// component as written there (its two sheets shortened).
    const WELCOME_PHRASE: &str = r#"
use std::rc::Rc;

use idealyst::{component, ui, Element, StyleRules, StyleSheet};

use crate::coordinator::WelcomeRefs;
use crate::style_helpers::static_sheet;

#[derive(Default)]
pub struct WelcomePhraseProps {
    pub refs: WelcomeRefs,
}

#[component]
pub fn WelcomePhrase(props: &WelcomePhraseProps) -> Element {
    let refs = props.refs;
    let wrapper = wrapper_sheet();
    let headline = headline_sheet();
    ui! {
        view(style = wrapper) {
            text(style = headline) { "Welcome to Idealyst" }.bind(refs.welcome_text)
        }.bind(refs.welcome)
    }
}

fn wrapper_sheet() -> Rc<StyleSheet> {
    static_sheet("phrase.wrapper", StyleRules { ..Default::default() })
}

fn headline_sheet() -> Rc<StyleSheet> {
    static_sheet("phrase.headline", StyleRules { ..Default::default() })
}
"#;

    /// Regression (#4042): the first thing a new user edits. The headline
    /// carries a `.bind(…)`, a node with a trailing chain was archived
    /// with nothing but its position, and a save of its text was answered
    /// "no UI or code change in this save, no rebuild" with the old text
    /// left on screen. It is an overlay patch, and the save after it too.
    #[test]
    fn regression_welcome_text_edit_is_not_unchanged_4042() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().canonicalize().unwrap();
        std::fs::create_dir_all(dir.join("src/components")).unwrap();
        std::fs::write(dir.join("Cargo.toml"), "[package]\nname = \"playground\"\nversion = \"0.0.1\"\n")
            .unwrap();
        std::fs::write(dir.join("src/lib.rs"), "mod components;\n").unwrap();
        std::fs::write(dir.join("src/components.rs"), "pub mod welcome_phrase;\n").unwrap();
        let file = dir.join("src/components/welcome_phrase.rs");
        std::fs::write(&file, WELCOME_PHRASE).unwrap();
        let mut ws = dev_overlay::Workspace::single("playground", &dir, "playground");
        ws.rescan(&dir, ["playground"]);

        let signal = ReloadSignal::new();
        let (reporter, q) = capture();
        for (nth, headline) in ["Welcome to Idealyst 123", "Welcome toIdealyst 123"].iter().enumerate() {
            std::fs::write(&file, WELCOME_PHRASE.replace("Welcome to Idealyst", headline)).unwrap();
            let saved = read_saved(&ws, &[file.clone()]);
            let mut build = |_: &[build_web::hotpatch_build::PatchCrate], _: OnStep<'_>| {
                panic!("a text literal needs no compiler")
            };
            let got = handle_save(&mut ws, &dir, &dev_overlay::ScanMemo::default(), &saved, false, &signal, &reporter, &mut build, &|| false);
            assert!(matches!(got, Handled::Done), "{got:?}");
            let pushed = signal.patches_since(0);
            assert_eq!(pushed.len(), nth + 1, "{headline:?} never reached the page");
            assert!(format!("{:?}", pushed[nth]).contains(headline), "{:?}", pushed[nth]);
        }
        assert!(!events(&q).iter().any(|e| matches!(
            e,
            dev_events::DevEvent::Decided { decision: dev_events::Decision::Unchanged, .. }
        )));
    }

    /// `Rebuilt::Unchanged` exists so a successful-but-no-op rebuild does
    /// not wake consumers. The full-stack loop turns a generation bump
    /// into a server restart, so bumping on an unchanged binary would
    /// bounce the port for nothing.
    #[test]
    fn unchanged_rebuild_is_distinguishable_from_a_changed_one() {
        assert_ne!(Rebuilt::Changed, Rebuilt::Unchanged);
    }

    fn opts(premint: bool, only: bool, report: bool) -> BuildOptions {
        BuildOptions {
            source: FrameworkSource::Workspace { root: std::path::PathBuf::from("/x") },
            features: Vec::new(),
            bundle_out_dir: None,
            robot_relay_url: None,
            head_script: None,
            runtime_server_url: None,
            hot_patch: false,
            experimental_build: false,
            no_watch: false,
            premint,
            premint_only: only,
            premint_report: report,
            wasm_split: true,
            debuginfo: build_web::DebugInfo::default(),
            dev_opt: build_web::DevOpt::default(),
            reporter: dev_events::Reporter::new(),
        }
    }

    /// Regression: `start_with` returned the first build's error, so a
    /// session that launched on a broken app ended (and a full-stack
    /// session stopped its server) instead of waiting for the fix. A
    /// project whose build fails at once — its manifest does not parse —
    /// now leaves a watcher running that builds again on request, and the
    /// generation stays 0 until a build succeeds.
    #[test]
    fn regression_a_failed_first_build_leaves_the_watcher_running() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("Cargo.toml"), "[package\nnot a manifest").unwrap();
        let (reporter, q) = capture();
        let signal = ReloadSignal::new();
        let handle = start_with(tmp.path(), signal.clone(), BuildOptions { reporter, ..opts(false, false, false) })
            .expect("a failed first build still starts the watcher");

        let mut seen = Vec::new();
        let failures = |seen: &[dev_events::DevEvent]| {
            seen.iter()
                .filter(|e| matches!(e, dev_events::DevEvent::BuildFinished { outcome: dev_events::BuildOutcome::Failed { .. }, .. }))
                .count()
        };
        let wait_for = |seen: &mut Vec<dev_events::DevEvent>, done: &dyn Fn(&[dev_events::DevEvent]) -> bool| {
            for _ in 0..600 {
                seen.extend(events(&q));
                if done(seen) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            panic!("timed out; events: {seen:?}");
        };
        wait_for(&mut seen, &|s| s.iter().any(|e| matches!(e, dev_events::DevEvent::WatcherReady { .. })));
        assert_eq!(failures(&seen), 1, "{seen:?}");
        assert!(!handle.is_finished(), "the watcher is running");

        assert!(signal.request_rebuild(), "a rebuild can be requested");
        wait_for(&mut seen, &|s| failures(s) == 2);
        assert!(
            seen.iter().filter(|e| matches!(e, dev_events::DevEvent::BuildStarted { .. })).count() >= 2,
            "{seen:?}"
        );
        assert_eq!(signal.current(), 0, "no bundle yet");
        assert!(!handle.is_finished(), "still waiting for a build that succeeds");
    }

    /// The dev loop passes the split choice straight through — a
    /// `--no-split` session must not silently start splitting again on
    /// the second rebuild.
    #[test]
    fn wasm_split_choice_reaches_the_web_build() {
        let mut o = opts(false, false, false);
        assert!(to_build_web_options(&o).wasm_split);
        o.wasm_split = false;
        assert!(!to_build_web_options(&o).wasm_split);
    }

    /// Premint dev builds must turn hydration OFF: `build_web` refuses
    /// the premint+hydrate pair, so leaving the dev loop's default
    /// `hydrate: true` in place would make every `dev --premint`
    /// rebuild fail. Each of the three flags implies premint (and so
    /// must flip hydrate), matching `idealyst build`'s semantics.
    #[test]
    fn premint_flags_imply_premint_and_disable_hydrate() {
        for (p, o, r) in [(true, false, false), (false, true, false), (false, false, true)] {
            let mapped = to_build_web_options(&opts(p, o, r));
            assert!(mapped.premint, "({p},{o},{r}) implies premint");
            assert!(!mapped.hydrate, "({p},{o},{r}) must disable hydrate");
        }
        let plain = to_build_web_options(&opts(false, false, false));
        assert!(!plain.premint);
        assert!(plain.hydrate, "non-premint dev builds keep the SSR hand-off");
    }

    #[test]
    fn signal_starts_at_zero() {
        let s = ReloadSignal::new();
        assert_eq!(s.current(), 0);
    }

    #[test]
    fn bump_increments_monotonically() {
        let s = ReloadSignal::new();
        assert_eq!(s.bump(), 1);
        assert_eq!(s.bump(), 2);
        assert_eq!(s.bump(), 3);
        assert_eq!(s.current(), 3);
    }

    #[test]
    fn set_replaces_current() {
        let s = ReloadSignal::new();
        s.set(1);
        assert_eq!(s.current(), 1);
        assert_eq!(s.bump(), 2);
    }

    #[test]
    fn wait_past_returns_immediately_when_already_past() {
        let s = ReloadSignal::new();
        s.set(5);
        let start = Instant::now();
        let got = s.wait_past(3, Duration::from_secs(60));
        assert_eq!(got, 5);
        assert!(
            start.elapsed() < Duration::from_millis(50),
            "wait_past should not block when already past seen; took {:?}",
            start.elapsed()
        );
    }

    #[test]
    fn wait_past_times_out_with_no_bump() {
        let s = ReloadSignal::new();
        s.set(2);
        let start = Instant::now();
        // No bump → must block until timeout, then return current.
        let got = s.wait_past(2, Duration::from_millis(80));
        assert_eq!(got, 2);
        let elapsed = start.elapsed();
        assert!(
            elapsed >= Duration::from_millis(60),
            "wait_past should have waited near full timeout; took {:?}",
            elapsed
        );
    }

    #[test]
    fn wait_past_wakes_on_bump_from_other_thread() {
        let s = ReloadSignal::new();
        let s2 = s.clone();
        let waiter = thread::spawn(move || {
            let start = Instant::now();
            let got = s2.wait_past(0, Duration::from_secs(5));
            (got, start.elapsed())
        });

        // Give the waiter a moment to actually park on the condvar
        // before we bump. Without this, the bump can race ahead of
        // the wait and the test still passes — but only because of
        // the fast-path check inside `wait_past`. Sleeping ensures
        // we actually exercise the notify path.
        thread::sleep(Duration::from_millis(50));
        let new = s.bump();
        assert_eq!(new, 1);

        let (got, elapsed) = waiter.join().expect("waiter panicked");
        assert_eq!(got, 1);
        assert!(
            elapsed < Duration::from_millis(500),
            "waiter should have woken promptly on bump; took {:?}",
            elapsed
        );
    }

    #[test]
    fn wait_past_wakes_all_waiters() {
        let s = ReloadSignal::new();
        let mut handles = Vec::new();
        for _ in 0..4 {
            let s = s.clone();
            handles.push(thread::spawn(move || {
                s.wait_past(0, Duration::from_secs(5))
            }));
        }
        thread::sleep(Duration::from_millis(50));
        s.bump();
        for h in handles {
            assert_eq!(h.join().expect("waiter panicked"), 1);
        }
    }

    /// A `cargo metadata` document shaped like a real multi-crate app
    /// workspace: the app crate depends on a shared UI crate which
    /// depends on an api crate; a SECOND app crate is a workspace
    /// member but nothing depends on it; and the framework arrives by
    /// git while serde arrives from the registry.
    fn workspace_metadata() -> serde_json::Value {
        serde_json::json!({
            "packages": [
                {"id": "app-main", "manifest_path": "/w/crates/app-main/Cargo.toml", "source": null},
                {"id": "ui-shared", "manifest_path": "/w/crates/ui-shared/Cargo.toml", "source": null},
                {"id": "api", "manifest_path": "/w/crates/api/Cargo.toml", "source": null},
                {"id": "app-checkin", "manifest_path": "/w/crates/app-checkin/Cargo.toml", "source": null},
                {"id": "idea-ui", "manifest_path": "/home/u/.cargo/git/checkouts/x/idea-ui/Cargo.toml",
                 "source": "git+https://github.com/IdealystIO/idealyst-native.git?tag=1.3.16"},
                {"id": "serde", "manifest_path": "/home/u/.cargo/registry/src/serde/Cargo.toml",
                 "source": "registry+https://github.com/rust-lang/crates.io-index"}
            ],
            "resolve": {
                "root": "app-main",
                "nodes": [
                    {"id": "app-main", "dependencies": ["ui-shared", "idea-ui", "serde"]},
                    {"id": "ui-shared", "dependencies": ["api", "idea-ui"]},
                    {"id": "api", "dependencies": ["serde"]},
                    {"id": "app-checkin", "dependencies": ["ui-shared"]},
                    {"id": "idea-ui", "dependencies": []},
                    {"id": "serde", "dependencies": []}
                ]
            }
        })
    }

    /// The regression this whole function exists for: a save in a
    /// SIBLING crate must be watched. Before the closure walk the set
    /// was `[<app>/src, <app>/Cargo.toml]`, so editing `ui-shared`
    /// changed the bundle's contents but never triggered a rebuild —
    /// silently, which is what made it so expensive to diagnose.
    #[test]
    fn path_dependencies_are_watched() {
        let dirs = local_package_dirs(&workspace_metadata());
        assert!(dirs.contains(&PathBuf::from("/w/crates/ui-shared")));
        assert!(dirs.contains(&PathBuf::from("/w/crates/api")));
        assert!(dirs.contains(&PathBuf::from("/w/crates/app-main")));
    }

    #[test]
    fn test_only_renderers_of_workspace_dependencies_do_not_wake_the_app() {
        let mut meta = workspace_metadata();
        let api = PathBuf::from("/w/crates/api");
        for (kinds, watched) in [
            (serde_json::json!([{"kind":"dev"}]), false),
            (serde_json::json!([{"kind":"dev"},{"kind":null}]), true),
            (serde_json::json!([{"kind":"build"}]), true),
            (serde_json::json!([]), true),
        ] {
            meta["resolve"]["nodes"][1]["deps"] = serde_json::json!([
                {"pkg":"api", "dep_kinds":kinds}
            ]);
            assert_eq!(local_package_dirs(&meta).contains(&api), watched, "{kinds}");
        }
        // A second name can make the very same package a build input.
        meta["resolve"]["nodes"][1]["deps"] = serde_json::json!([
            {"pkg":"api", "dep_kinds":[{"kind":null}]},
            {"pkg":"api", "dep_kinds":[{"kind":"dev"}]}
        ]);
        assert!(local_package_dirs(&meta).contains(&api));
    }

    /// Registry and git deps can't change under a running session, and
    /// watching a whole `~/.cargo` tree would be a lot of inotify
    /// handles for nothing.
    #[test]
    fn registry_and_git_dependencies_are_not_watched() {
        let dirs = local_package_dirs(&workspace_metadata());
        assert!(
            dirs.iter().all(|d| d.starts_with("/w/")),
            "only local packages should be watched, got {dirs:?}",
        );
    }

    /// The other app in a two-app workspace is a local package but NOT
    /// in this app's closure. Watching it would rebuild the admin
    /// bundle on every kiosk save.
    #[test]
    fn unrelated_workspace_members_are_not_watched() {
        let dirs = local_package_dirs(&workspace_metadata());
        assert!(
            !dirs.contains(&PathBuf::from("/w/crates/app-checkin")),
            "a sibling app nothing depends on should stay out of the watch set",
        );
    }

    /// A virtual workspace manifest resolves no root package, so there
    /// is no closure to walk — fall back to every local member rather
    /// than watching nothing.
    #[test]
    fn virtual_workspace_watches_every_local_member() {
        let mut meta = workspace_metadata();
        meta["resolve"]["root"] = serde_json::Value::Null;
        let dirs = local_package_dirs(&meta);
        assert!(dirs.contains(&PathBuf::from("/w/crates/app-checkin")));
        assert!(dirs.contains(&PathBuf::from("/w/crates/app-main")));
        assert!(dirs.iter().all(|d| d.starts_with("/w/")));
    }

    /// A package with no `source` KEY at all (rather than an explicit
    /// null) is still a local one — don't drop it on a shape cargo is
    /// free to emit either way.
    #[test]
    fn missing_source_key_counts_as_local() {
        let meta = serde_json::json!({
            "packages": [{"id": "solo", "manifest_path": "/w/solo/Cargo.toml"}],
            "resolve": {"root": "solo", "nodes": [{"id": "solo", "dependencies": []}]}
        });
        assert_eq!(local_package_dirs(&meta), vec![PathBuf::from("/w/solo")]);
    }
    /// Both tiers share ONE ordered channel. A save that changed a
    /// literal and a body produces an overlay patch and a hot patch, and
    /// the page must receive them in the order the dev loop decided
    /// them — two channels could not promise that, and applying the
    /// overlay's data to a tree the hot patch has not yet rebuilt shows
    /// the old body with the new label.
    #[test]
    fn the_two_patch_tiers_keep_their_decided_order() {
        let signal = ReloadSignal::new();
        signal.push_patch("{\"a\":1}".into());
        signal.push_hot_patch("{\"b\":2}".into());
        signal.push_patch("{\"c\":3}".into());

        let kinds: Vec<_> = signal.patches_since(0).iter().map(|p| p.kind).collect();
        assert_eq!(
            kinds,
            vec![PatchKind::Overlay, PatchKind::Hot, PatchKind::Overlay],
        );
        let seqs: Vec<_> = signal.patches_since(0).iter().map(|p| p.seq).collect();
        assert_eq!(seqs, vec![1, 2, 3], "one sequence, not one per tier");
    }

    fn dev_state(seq: u64, event: dev_events::DevEvent) -> dev_events::Envelope {
        dev_events::Envelope { v: dev_events::SCHEMA_VERSION, seq, at_ms: seq, event }
    }

    /// Build state rides the patches' channel: the page sees "patched"
    /// after the patch itself, never before, whatever the kinds.
    #[test]
    fn dev_state_is_ordered_with_the_patches() {
        let signal = ReloadSignal::new();
        let web = || "web".to_string();
        signal.push_dev_state(&dev_state(
            1,
            dev_events::DevEvent::Decided {
                target: web(),
                decision: dev_events::Decision::Overlay { sites: 1 },
            },
        ));
        signal.push_patch("{\"a\":1}".into());
        signal.push_dev_state(&dev_state(
            2,
            dev_events::DevEvent::OverlayPushed { target: web(), sites: 1, ms: 3 },
        ));
        signal.push_hot_patch("{\"b\":2}".into());
        let kinds: Vec<_> = signal.patches_since(0).iter().map(|p| p.kind).collect();
        assert_eq!(
            kinds,
            vec![PatchKind::DevState, PatchKind::Overlay, PatchKind::DevState, PatchKind::Hot]
        );
        assert_eq!(PatchKind::DevState.sse_event(), "dev-state");
    }

    /// Regression: a page that loaded after a hot patch — a browser
    /// refresh, a second tab — ran the BASE bundle, which no patch
    /// rebuilds, and nothing re-sent the patch: it showed the pre-edit
    /// code while the session reported the edit as applied (measured on
    /// CrewForge: 26 elements patched in the live tab, 0 after a refresh).
    /// The connect snapshot carries what the base is missing.
    #[test]
    fn regression_a_page_loading_after_a_hot_patch_is_handed_it() {
        let signal = ReloadSignal::new();
        signal.push_hot_patch("{\"hot\":1}".into());
        let snap = signal.connect_snapshot();
        let replay: Vec<_> = snap.replay.iter().map(|p| (p.kind, p.json.as_str())).collect();
        assert_eq!(replay, vec![(PatchKind::Hot, "{\"hot\":1}")]);
        assert_eq!(snap.seq, 1, "the live stream resumes after the replay");
    }

    /// Overlays replay in order; of the hot patches only the newest —
    /// it re-emits every crate patched since the base, so it carries the
    /// older ones' code, and their modules are gone from disk.
    #[test]
    fn the_replay_is_every_overlay_and_the_newest_hot_patch_in_order() {
        let signal = ReloadSignal::new();
        signal.push_patch("o1".into());
        signal.push_hot_patch("h1".into());
        signal.push_patch("o2".into());
        signal.push_hot_patch("h2".into());
        signal.push_patch("o3".into());
        let replay: Vec<_> =
            signal.connect_snapshot().replay.into_iter().map(|p| p.json).collect();
        assert_eq!(replay, vec!["o1", "o2", "h2", "o3"]);
    }

    /// A new base holds every patch before it: a page loading it must not
    /// be handed them again (a hot patch built against the OLD base pairs
    /// with the wrong table slots).
    #[test]
    fn a_replaced_base_has_nothing_to_replay() {
        let signal = ReloadSignal::new();
        signal.push_patch("o1".into());
        signal.push_hot_patch("h1".into());
        signal.base_replaced();
        assert!(signal.connect_snapshot().replay.is_empty());
        signal.push_hot_patch("h2".into());
        let replay: Vec<_> =
            signal.connect_snapshot().replay.into_iter().map(|p| p.json).collect();
        assert_eq!(replay, vec!["h2"]);
    }

    /// The bounded buffer is shared with build-state events, hundreds per
    /// replay's progress. The patch a reloading page needs must survive
    /// them being drained.
    #[test]
    fn the_replay_survives_the_buffer_draining() {
        let signal = ReloadSignal::new();
        signal.push_hot_patch("h1".into());
        for i in 0..(MAX_BUFFERED_PATCHES as u64 + 10) {
            signal.push_dev_state(&dev_state(
                i,
                dev_events::DevEvent::Log { source: "t".into(), line: i.to_string() },
            ));
        }
        assert!(signal.patches_since(0).iter().all(|p| p.kind == PatchKind::DevState));
        let replay: Vec<_> =
            signal.connect_snapshot().replay.into_iter().map(|p| p.json).collect();
        assert_eq!(replay, vec!["h1"]);
    }

    /// A page connecting mid-way gets the state as a snapshot, with the
    /// sequence to continue from — so nothing is both in the snapshot and
    /// sent again, and nothing after it is missed.
    #[test]
    fn a_connecting_page_gets_the_state_then_only_what_follows() {
        let signal = ReloadSignal::new();
        let web = || "web".to_string();
        signal.push_dev_state(&dev_state(
            1,
            dev_events::DevEvent::BuildStarted {
                target: web(),
                cause: dev_events::BuildCause::Save { folded: 0 },
            },
        ));
        signal.push_patch("{}".into());
        let (snapshot, seq) = signal.dev_state_snapshot();
        assert_eq!(snapshot.len(), 1);
        assert!(snapshot[0].contains("\"type\":\"build_started\""), "{snapshot:?}");
        assert_eq!(seq, 2);
        signal.push_dev_state(&dev_state(
            3,
            dev_events::DevEvent::BuildFinished {
                target: web(),
                outcome: dev_events::BuildOutcome::Failed { error: "E0308".into() },
                ms: 5,
            },
        ));
        let after: Vec<_> = signal.patches_since(seq).iter().map(|p| p.kind).collect();
        assert_eq!(after, vec![PatchKind::DevState]);
    }

    /// The page sink forwards the page's projection only, and throttles
    /// cargo progress — but never drops the final count.
    #[test]
    fn the_page_sink_projects_and_throttles() {
        use dev_events::Sink;
        let signal = ReloadSignal::new();
        let sink = PageSink::new(signal.clone());
        let web = || "web".to_string();
        sink.emit(&dev_state(1, dev_events::DevEvent::Log { source: "dev".into(), line: "x".into() }));
        for (i, compiled) in [1u32, 2, 3, 4, 10].into_iter().enumerate() {
            sink.emit(&dev_state(
                2 + i as u64,
                dev_events::DevEvent::CargoProgress {
                    target: web(),
                    compiled,
                    total: Some(10),
                    current: None,
                },
            ));
        }
        let sent: Vec<String> = signal.patches_since(0).into_iter().map(|p| p.json).collect();
        assert!(sent.iter().all(|j| !j.contains("\"type\":\"log\"")), "{sent:?}");
        assert_eq!(sent.len(), 2, "the first count and the final one: {sent:?}");
        assert!(sent[1].contains("\"compiled\":10"));
    }

    /// A listener catches up by sequence regardless of kind, so a page
    /// that missed a hot patch is not handed it again after it reloads.
    #[test]
    fn catching_up_skips_what_a_listener_already_saw() {
        let signal = ReloadSignal::new();
        signal.push_patch("{}".into());
        signal.push_hot_patch("{}".into());
        assert_eq!(signal.patches_since(1).len(), 1);
        assert_eq!(signal.patches_since(2).len(), 0);
    }

}

