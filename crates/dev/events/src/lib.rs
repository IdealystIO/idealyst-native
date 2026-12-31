//! The dev loop's lifecycle, as data.
//!
//! Plain `eprintln!` lines serve a human reading a scrolling terminal
//! and nothing else: an editor cannot tell "a patch landed" from "a
//! build failed" without scraping text, and a status panel cannot show
//! "building, 212/480 crates" unless something says so.
//!
//! So every fact the dev loop reports is a [`DevEvent`], emitted through
//! a [`Reporter`], and fanned out to [`Sink`]s:
//!
//! - [`PlainLines`] renders each event as a human-readable terminal line
//!   (see [`plain`]) for a terminal, a CI log or the MCP dev-runner's
//!   log file;
//! - [`JsonLines`] writes one JSON object per event — the hook for
//!   editors and tools (`idealyst dev --events-file <path>`);
//! - [`Queue`] buffers events for a consumer that drains them on its own
//!   schedule — the interactive panel.
//!
//! Every event is wrapped in an [`Envelope`] carrying a session-relative
//! sequence number and a monotonic timestamp, so a consumer can order
//! events from several threads and measure intervals without trusting
//! the wall clock.
//!
//! The migration is incremental by design: [`DevEvent::Log`] and
//! [`DevEvent::Output`] carry any line nobody has typed yet, tagged by
//! its source, so nothing is dropped while more of the loop learns to
//! speak in typed events.
//!
//! # Hooking in
//!
//! The stream is an open hook, not a closed set of outputs. Four ways in,
//! all carrying the same versioned objects ([`Envelope`], schema from
//! [`json_schema`] / `idealyst dev --events-schema`):
//!
//! 1. **In process**: implement [`Sink`] and [`Reporter::subscribe`] it —
//!    under `idealyst dev`, the session's reporter is [`global`]. Every
//!    built-in output (the plain terminal lines, `--events-file`, the
//!    panel, the page overlay, the HTTP stream) is an ordinary sink, so
//!    the trait is provably enough.
//! 2. **Over HTTP**: `GET /__idealyst/events` on any dev server, or on the
//!    session's own events port (its URL is in `.idealyst/events.url`):
//!    Server-Sent Events, a snapshot of the session first
//!    ([`snapshot`]), then every event live ([`broadcast`]).
//! 3. **From a file or a pipe**: `idealyst dev --events-file <path>` or
//!    `--events json` (stdout), one object per line.
//! 4. **As a command**: `[hooks]` in `dev.toml` maps an event kind to a
//!    shell command that receives the event's JSON on stdin.
//!
//! A sink that counts failed builds:
//!
//! ```
//! use std::sync::{Arc, Mutex};
//! use dev_events::{BuildOutcome, DevEvent, Envelope, Reporter, Sink};
//!
//! #[derive(Default)]
//! struct Failures(Mutex<Vec<String>>);
//!
//! impl Sink for Failures {
//!     fn emit(&self, envelope: &Envelope) {
//!         if let DevEvent::BuildFinished { outcome: BuildOutcome::Failed { error }, .. } =
//!             &envelope.event
//!         {
//!             self.0.lock().unwrap().push(error.clone());
//!         }
//!     }
//! }
//!
//! // Under `idealyst dev` this is `dev_events::global()`.
//! let session = Reporter::new();
//! let failures = Arc::new(Failures::default());
//! session.add_sink(failures.clone()); // or `subscribe(Box::new(..))`
//!
//! session.emit(DevEvent::BuildFinished {
//!     target: "web".into(),
//!     outcome: BuildOutcome::Failed { error: "cargo exited with 101".into() },
//!     ms: 3100,
//! });
//! assert_eq!(*failures.0.lock().unwrap(), vec!["cargo exited with 101".to_string()]);
//! ```
//!
//! A sink runs on the emitting thread with the reporter's fan-out lock
//! held (that is what keeps every sink in sequence order), so it must be
//! quick and must not emit itself — hand slow work to a thread, as the
//! `[hooks]` sink does.

pub mod broadcast;
pub mod cargo;
pub mod check;
pub mod child;
pub mod disk_stamps;
pub mod plain;
pub mod page;
pub mod process;
pub mod snapshot;
pub mod sessions;
pub mod test_run;
#[cfg(feature = "watch")]
pub mod watch;

use std::collections::VecDeque;
use std::io::Write;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use serde::{Deserialize, Serialize};

/// Where the app's code runs during the session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// The default (`--local` names it): each target runs the app itself.
    Local,
    /// `--runtime-server`: the app runs in a host-side sidecar and targets
    /// are thin wire clients.
    RuntimeServer,
}

impl Mode {
    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Local => "local",
            Mode::RuntimeServer => "runtime-server",
        }
    }
}

/// Whether a body edit can be applied as a wasm hot patch this session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum HotTier {
    Armed,
    Off { reason: String },
}

/// What kind of server a [`DevEvent::ServerReady`] announces. Each has
/// its own legacy line, and a consumer may care which (the livereload
/// server is the one a browser should open).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum ServerKind {
    /// `dev --web` in local mode: static files plus the livereload stream.
    Livereload,
    /// `dev --web --runtime-server`: static files plus the
    /// sidecar's URL.
    RuntimeServerBridged,
    /// A full-stack project's own server (bundle and API). Announced
    /// under target `web` — the address is where the page is served —
    /// once the port accepts connections: after the first start, and
    /// again after every restart. The server's own row
    /// ([`SessionServer`]) goes to "running" on it.
    FullStack,
    /// The reload/overlay stream on its own port, beside a full-stack
    /// server.
    ReloadStream,
    /// The session's event stream (`/__idealyst/events`) on its own port.
    Events,
}

/// How a full-stack page reaches the dev session's stream (livereload,
/// patches, the build badge), as [`DevEvent::StreamRoute`] reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum StreamRoute {
    /// Through the app server itself (`/__idealyst/*`, proxied by the
    /// framework's server router): the page's own origin, reachable
    /// wherever the page is.
    SameOrigin,
    /// On the dev session's own port: the app server does not proxy the
    /// stream, so the page must reach that port directly — forwarded,
    /// in a container.
    Port,
}

/// What the watcher decided a save needs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "tier", rename_all = "snake_case")]
pub enum Decision {
    /// Literal/data edits to `ui!` sites: pushed as overlay patches.
    Overlay { sites: usize },
    /// Edits inside function bodies: a wasm hot patch re-emitting these
    /// crates.
    HotPatch { crates: Vec<String>, files: Vec<String> },
    /// Anything else. `reason` is `None` when the save named no file the
    /// archives describe (a deleted file, a path under no crate) — the
    /// rebuild is the only honest answer and there is nothing more to say.
    Rebuild { reason: Option<String> },
    /// The save changed nothing that reaches the program.
    Unchanged,
}

impl Decision {
    /// Short tier name for display.
    pub fn tier(&self) -> &'static str {
        match self {
            Decision::Overlay { .. } => "overlay",
            Decision::HotPatch { .. } => "hot patch",
            Decision::Rebuild { .. } => "rebuild",
            Decision::Unchanged => "unchanged",
        }
    }
}

/// Why a build started.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "cause", rename_all = "snake_case")]
pub enum BuildCause {
    /// The session's first build.
    Initial,
    /// A save the watcher could not patch. `folded` counts the extra
    /// event batches folded into this one build: batches that arrived
    /// together, plus those that superseded earlier work for the same
    /// save (see [`DevEvent::Superseded`]).
    Save { folded: usize },
    /// Someone asked (the panel's `r`).
    Forced,
    /// A build with no watcher behind it: runtime-server mode's thin web
    /// client, a full-stack wire-mode bundle.
    OneShot,
}

/// How a build ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum BuildOutcome {
    /// The initial build finished; browsers get generation `gen`.
    Ready { gen: u64 },
    /// A rebuild produced a new bundle; pages reload to generation `gen`.
    Reloaded { gen: u64 },
    /// Cargo produced an identical module; nothing to reload.
    Unchanged,
    /// The module did not move but the premint stylesheet did.
    PremintRefreshed { gen: u64 },
    /// The build failed. The page keeps running the last good bundle.
    Failed { error: String },
}

/// The work a newer save overtook ([`DevEvent::Superseded`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum SupersededWork {
    /// A decided overlay patch, dropped before it was pushed.
    Overlay,
    /// A hot patch being built: its replays are killed.
    HotPatch,
    /// A rebuild. Not killed — its output is the served bundle, written
    /// in place — so it runs to the end, and pages are not reloaded onto
    /// it; the restart rebuilds and reloads once.
    Rebuild,
}

impl SupersededWork {
    pub fn as_str(self) -> &'static str {
        match self {
            SupersededWork::Overlay => "overlay patch",
            SupersededWork::HotPatch => "hot patch",
            SupersededWork::Rebuild => "rebuild",
        }
    }
}

/// How the runtime-server host applied a save.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum SidecarUpdate {
    /// Re-emitted the user crate and rebound the sidecar's jump table,
    /// in place: clients stay attached.
    HotPatch,
    /// Rebuilt and restarted the sidecar; sessions are replayed onto it.
    Respawn,
}

/// One timed step.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Timing {
    pub name: String,
    pub ms: u64,
}

impl Timing {
    pub fn new(name: impl Into<String>, d: std::time::Duration) -> Self {
        Self { name: name.into(), ms: d.as_millis() as u64 }
    }
}

/// One crate a hot patch re-emitted, and how long its replay took —
/// `None` when its objects were reused from an earlier replay.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CrateTiming {
    pub name: String,
    pub ms: Option<u64>,
}

/// Why cargo recompiled a unit ([`DevEvent::UnitDirty`]).
///
/// `kind` is a short snake_case label ([`cargo::dirty_reason`] lists
/// them); `detail` is what cargo said, or for a changed file just its
/// path. Cargo's log format is not a stable interface, so an
/// unrecognised reason still arrives, as the snake_case of cargo's own
/// variant name with the raw text in `detail`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct DirtyReason {
    pub kind: String,
    pub detail: String,
}

impl DirtyReason {
    /// Whether the unit is dirty only because something it depends on was
    /// rebuilt — the consequence of another unit's reason, not a cause.
    pub fn is_propagated(&self) -> bool {
        matches!(self.kind.as_str(), cargo::DEPENDENCY_REBUILT | "unit_dependency_info_changed")
    }
}

/// A rustc diagnostic, from cargo's JSON message stream.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Diagnostic {
    /// `error`, `warning`, `note`, `help`, `failure-note`, …
    pub level: String,
    /// The one-line message.
    pub message: String,
    /// The lint or error code (`E0308`, `unused_variables`), if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    /// The primary span's file, as rustc printed it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub column: Option<u32>,
    /// The package the diagnostic came from (cargo's `package_id`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package: Option<String>,
    /// The full human rendering, without colour codes.
    pub rendered: String,
    /// The same rendering with cargo's colour codes, when cargo was asked
    /// for colour. The plain sink prints this, so a terminal session
    /// looks exactly as it did when cargo wrote to it directly.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ansi: Option<String>,
}

impl Diagnostic {
    /// `file:line:column`, or as much of it as is known.
    pub fn location(&self) -> Option<String> {
        let file = self.file.as_deref()?;
        Some(match (self.line, self.column) {
            (Some(l), Some(c)) => format!("{file}:{l}:{c}"),
            (Some(l), None) => format!("{file}:{l}"),
            _ => file.to_string(),
        })
    }

    pub fn is_error(&self) -> bool {
        self.level == "error"
    }
}

/// What a page reported back after the dev loop pushed something to it.
///
/// These are facts the browser otherwise knows only in its own
/// console (`[idealyst] hot patch: 3 function(s) redirected`), carried
/// back over the reload stream's ack endpoint so the terminal knows the
/// save actually landed — not just that it was sent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PageAck {
    /// A page connected to the reload stream, running generation `gen`.
    Connected { gen: u64 },
    /// A page is reloading onto generation `gen`.
    Reloading { gen: u64 },
    /// An overlay patch was applied: `applied` nodes updated in place,
    /// `refused` waiting for their site's next render. Both are absent
    /// when the bundle predates the counts.
    Overlay {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        applied: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        refused: Option<u64>,
    },
    /// A hot patch was applied and the tree rebuilt against it.
    HotPatch {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        redirected: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        carried: Option<u64>,
    },
    /// Something the page was sent did not apply. `what` is `overlay` or
    /// `hot_patch`. After a failed hot patch the session drops it from the
    /// replay to reloaded pages and rebuilds (`ReloadSignal::page_ack`).
    Failed { what: String, error: String },
}

/// Whether the session's Robot relay is up, as [`DevEvent::RobotRelay`]
/// reports it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum RelayState {
    /// Apps dial `ws_url`; the MCP server and the Inspector connect to
    /// the TCP bridge on `tcp_port`. `pinned` when that port was asked
    /// for (`--robot-port` / `robot_port`) rather than picked by the OS.
    Listening { ws_url: String, tcp_port: u16, pinned: bool },
    /// The relay could not start; nothing in the session can be driven
    /// over the Robot bridge through it.
    Unavailable { error: String },
}

/// One app connected to the session's Robot relay.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RobotApp {
    /// The relay's id for this connection. Stable while it stays
    /// connected, never reused within a session — a redial is a new id.
    pub id: u64,
    /// The platform the app said it runs on (`web`, `macos`, `ios`, …).
    /// Absent until the app has said `hello`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<String>,
    /// What tells two apps of one platform apart, when the app says
    /// (a browser's name and version).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Whether Robot requests go to this app. The relay drives one app at
    /// a time — the one that connected last.
    pub active: bool,
}

/// Why a full-stack server is not running, as [`DevEvent::ServerDown`]
/// reports it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum ServerDown {
    /// Its port was taken before it was started, so it was not started.
    /// `holder` describes the process listening there, when it could be
    /// found (`pid 4821 (crewforge-server)`).
    PortInUse {
        port: u16,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        holder: Option<String>,
    },
    /// The process exited. `status` is how (`exit status: 1`); `cause`
    /// is the line of its own output that says why, when one does (`Error:
    /// Address already in use (os error 48)`).
    Exited {
        status: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cause: Option<String>,
    },
}

/// The `target` a full-stack project's server files its events under:
/// its build (`build_started`, `stage_*`, `cargo_progress`,
/// `diagnostic`, `build_finished`) and each save its watcher sees
/// (`change_detected`). The plain lines have always labelled that watcher
/// `[dev-reload server]`, so the target stays `server` whatever the
/// server is called; [`SessionServer::name`] is the row's title.
pub const SERVER_TARGET: &str = "server";

/// The `source` of the full-stack server process's own output lines
/// ([`DevEvent::Output`]) — as opposed to `cargo`, its build's.
pub const SERVER_OUTPUT_SOURCE: &str = "server";

/// A full-stack session's server, as [`DevEvent::SessionStarted`]
/// declares it.
///
/// Its lifecycle, in events: `build_started{target: server, cause:
/// initial}` → cargo progress and diagnostics → `build_finished` (`ready`,
/// or `failed` with the running server left alone) → `server_ready{kind:
/// full_stack}` once the port accepts connections. A later save its
/// watcher sees is `change_detected` → `build_started{cause: save}` →
/// `build_finished` — `reloaded` when the binary relinked (the server is
/// then restarted, and `server_ready` follows again), `unchanged` when it
/// did not.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SessionServer {
    /// The target its events carry: [`SERVER_TARGET`].
    pub target: String,
    /// What to call it: the server binary's name (`crewforge-server`),
    /// or its package's when the app names no binary.
    pub name: String,
    /// Where the server process's own output goes (every
    /// `output{source: server}` line), truncated when the session starts:
    /// `<project>/target/idealyst/<package>/server.log`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log_file: Option<String>,
}

impl SessionServer {
    /// A server named `name`, filed under [`SERVER_TARGET`].
    pub fn named(name: impl Into<String>) -> Self {
        Self { target: SERVER_TARGET.into(), name: name.into(), log_file: None }
    }

    /// With its output written to `path`.
    pub fn with_log_file(mut self, path: impl Into<String>) -> Self {
        self.log_file = Some(path.into());
        self
    }
}

/// How one target's check ended ([`DevEvent::CheckFinished`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CheckReport {
    /// The check's number within the session, from 1. Its own series, apart
    /// from rebuild requests: a check applies nothing, and a target's taking
    /// a later rebuild request means it applied the earlier ones.
    pub request: u64,
    /// Whether the build succeeded.
    pub ok: bool,
    /// The units cargo did not find fresh, as `package (kind)`.
    pub compiled: Vec<String>,
    /// The compiler's errors. `file`, `line` and `column` locate each one;
    /// `ansi` is left out.
    pub errors: Vec<Diagnostic>,
    /// Why it failed when the compiler did not say: cargo could not run, or
    /// a package does not resolve.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<String>,
    /// The crate whose test harness this compiled, when it did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tests: Option<String>,
    pub ms: u64,
}

/// Everything the dev loop reports.
///
/// `target` names the row a status view files the event under: `web`
/// for the browser bundle, [`SERVER_TARGET`] for a full-stack server's
/// build and watcher, the platform name for native targets.
///
/// `#[non_exhaustive]` because the stream grows: a new event type is
/// additive on the wire ([`SCHEMA_VERSION`]), and must be in Rust too, or
/// every published crate that matched the enum exhaustively stops
/// compiling against the new release. Consumers match with a `_` arm that
/// ignores what they do not know.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum DevEvent {
    /// The session is configured and about to start its targets.
    SessionStarted {
        app: String,
        targets: Vec<String>,
        mode: Mode,
        hot_tier: HotTier,
        /// The verbose session log every event is also written to.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        log_file: Option<String>,
        /// The project's own server, when the session builds and runs one
        /// (a full-stack web session). Declared here so a status view has
        /// its row from the first frame, before its build reports
        /// anything. Absent in every other session.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        server: Option<SessionServer>,
    },
    /// A server is accepting connections at `url`.
    ServerReady { target: String, kind: ServerKind, url: String },
    /// A full-stack page reaches the dev stream at `url`, by `route`.
    /// Decided once the project's server first answers (it is asked
    /// whether it proxies the stream).
    StreamRoute { target: String, route: StreamRoute, url: String },
    /// The watcher is watching `roots`. `rewatch` is true when a save
    /// changed the dependency graph and the set was re-resolved.
    Watching { target: String, roots: Vec<String>, rewatch: bool },
    /// The watcher that announced [`DevEvent::Watching`] is taking saves.
    /// Between the two it prepares (the web loop scans the workspace for
    /// patchable crates, seconds on a large one), and a save made then is
    /// held until this, then reported as usual. A consumer waiting for a
    /// save to show up waits for this first. Not re-sent on a rewatch.
    WatcherReady { target: String },
    /// A rebuild was requested (the panel's `r`, or the session's control
    /// endpoint) and handed to the watchers in `targets`. `request` numbers
    /// requests within the session, from 1, and is what the control
    /// endpoint answers with: each target reports the work that applies
    /// it with [`DevEvent::RebuildTaken`].
    RebuildRequested { request: u64, targets: Vec<String> },
    /// `target`'s watcher took rebuild request `request` into the work it
    /// is starting: the episode this event is in is the one that applies
    /// it, and its outcome answers the request. Re-sent at each restart
    /// of superseded work. A target takes requests in the order they were
    /// made, so one that took a later request has applied this one.
    RebuildTaken { target: String, request: u64 },
    /// Files changed. Emitted once per coalesced save, before the
    /// decision.
    ChangeDetected {
        target: String,
        paths: Vec<String>,
        /// The packages those paths belong to, where known.
        crates: Vec<String>,
        /// Extra event batches folded into this save.
        folded: usize,
    },
    /// What the save needs.
    Decided { target: String, decision: Decision },
    /// Overlay patches were pushed to connected pages.
    OverlayPushed { target: String, sites: usize, ms: u64 },
    /// A hot patch was built and pushed.
    PatchBuilt {
        target: String,
        files: Vec<String>,
        crates: Vec<CrateTiming>,
        redirected: usize,
        /// Every step the patch took, in order: the same list its
        /// [`DevEvent::PatchStep`]s reported, summing to about `ms`.
        steps: Vec<Timing>,
        /// Crates of the plan the base never compiled.
        skipped: Vec<String>,
        /// Size of the served patch module.
        bytes: u64,
        ms: u64,
    },
    /// A body edit could not be patched; the watcher rebuilds instead.
    PatchFailed { target: String, files: Vec<String>, reason: String },
    /// One step of a hot patch ended (`decide`, `seed-wait`, `cargo`,
    /// `link`, `scan-wait`, …), reported as it ends. A patch that is
    /// superseded or fails says where its time went through these alone:
    /// only a built one has a [`DevEvent::PatchBuilt`] listing them.
    PatchStep { target: String, step: String, ms: u64 },
    /// Files changed again while a save's work was in flight, so that
    /// work is abandoned and its result never reaches a page: the watcher
    /// starts over on every file changed since, with a new
    /// [`DevEvent::ChangeDetected`]. A burst of saves thus ends in one
    /// applied result, built from the final contents.
    ///
    /// Ends the episode its `change_detected` opened — a superseded
    /// rebuild has no `build_finished`. `ms` is how long the work ran.
    /// Only saves within the first 3 s of a burst supersede; after that
    /// the work in flight is applied, so a steady stream of writes still
    /// gets built.
    Superseded { target: String, work: SupersededWork, ms: u64 },
    /// A build started. The cause is inlined: `"cause": "save",
    /// "folded": 0`.
    BuildStarted {
        target: String,
        #[serde(flatten)]
        cause: BuildCause,
    },
    /// `target` started a check ([`check`]): the session's build of what is
    /// on disk, with nothing applied. Not a build for any status view: no
    /// `build_started` opens an episode, and the page is not told.
    /// `tests` names the crate whose test harness it compiles, when it does.
    CheckStarted {
        target: String,
        request: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tests: Option<String>,
    },
    /// A check ended. The report is inlined.
    CheckFinished {
        target: String,
        #[serde(flatten)]
        report: CheckReport,
    },
    /// A build stage started (`cargo`, `wasm-bindgen`, `wasm-split`, …).
    StageStarted { target: String, stage: String },
    /// A build stage finished.
    StageFinished { target: String, stage: String, ms: u64 },
    /// Cargo finished compiling another unit. `compiled` counts distinct
    /// packages seen so far (fresh ones included); `total` is the size of
    /// the build's dependency closure from `cargo metadata`, when it has
    /// been resolved — see [`cargo`] for why not cargo's own unit count.
    CargoProgress {
        target: String,
        compiled: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        total: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        current: Option<String>,
    },
    /// Cargo finished compiling one unit it did not find fresh: a
    /// package's library, binary, proc macro or build script. Fresh units
    /// are not reported (they are counted in [`DevEvent::CargoProgress`]).
    ///
    /// `kind` is the unit's first cargo target kind (`lib`, `bin`,
    /// `proc-macro`, `custom-build`, …). `ms` is the time since cargo's
    /// `Compiling <package>` line, so a package's build script and its
    /// library share a start and the larger of the two is the package's
    /// wall time. Units run in parallel, so these do not add up to the
    /// build's time. `None` when cargo printed no `Compiling` line for it.
    UnitBuilt {
        target: String,
        package: String,
        version: String,
        kind: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ms: Option<u64>,
    },
    /// Why cargo decided a unit had to be recompiled, from its fingerprint
    /// log. Only emitted when rebuild explanation is on
    /// ([`process::set_explain_rebuilds`]); see [`cargo`] for the kinds.
    UnitDirty {
        target: String,
        package: String,
        version: String,
        /// The unit's cargo target name (`build-script-build` for a build
        /// script).
        unit: String,
        #[serde(flatten)]
        reason: DirtyReason,
    },
    /// rustc said something.
    Diagnostic { target: String, diagnostic: Diagnostic },
    /// The bundler's per-stage summary for one build.
    BuildTimed { target: String, stages: Vec<Timing>, total_ms: u64 },
    /// A build ended. The outcome is inlined: `"outcome": "failed",
    /// "error": "…"`.
    BuildFinished {
        target: String,
        #[serde(flatten)]
        outcome: BuildOutcome,
        ms: u64,
    },
    /// A page reported back — or, in runtime-server mode, the sidecar,
    /// which applies overlay and hot patches to its own mounted tree and
    /// reports the same facts a page would.
    PageAck { target: String, ack: PageAck },
    /// Runtime-server mode: the host applied a save to the sidecar.
    SidecarApplied {
        target: String,
        how: SidecarUpdate,
        ms: u64,
        /// Why a respawn was needed (`rebuild`, `force_respawn`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    /// The session's Robot relay started, or could not. Emitted once, by a
    /// `--local` session that hosts one.
    RobotRelay {
        #[serde(flatten)]
        state: RelayState,
    },
    /// The apps connected to the Robot relay changed. Carries the whole
    /// list, so the latest one is the present: empty when none is
    /// connected.
    RobotApps { apps: Vec<RobotApp> },
    /// A full-stack server stopped, or could not be started. The reason
    /// is inlined: `"reason": "port_in_use", "port": 8080`. `log_file` is
    /// where its full output is.
    ServerDown {
        target: String,
        #[serde(flatten)]
        down: ServerDown,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        log_file: Option<String>,
    },
    /// A full-stack server's `cargo run` is compiling after the server's
    /// own build finished. The loop builds the server first so that `cargo
    /// run` finds it fresh and only starts it; compiling there means cargo
    /// judged that build stale, and the server's start waits on a second
    /// build. Sent once per start, at the first `Compiling` line, and only
    /// when a build of the loop's preceded it (`--no-build` leaves the
    /// build to `cargo run`). `cause` says why, when the loop knows (a
    /// target dir on a filesystem that rounds file times cargo sets).
    /// Under the session's own runner the first such `cargo run` refuses
    /// to compile and the loop builds the server again instead (its
    /// `build_started` ends this); only the start after that compiles.
    ServerRecompiling {
        target: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cause: Option<String>,
    },
    /// Something went wrong that the loop survives.
    Warning { source: String, message: String },
    /// Something failed.
    Error { source: String, message: String },
    /// A dev-loop line with no typed event yet, printed as
    /// `[source] line`.
    Log { source: String, line: String },
    /// A line of subprocess output, printed verbatim (the full-stack
    /// server's with a `[server]` tag; see [`plain::render`]).
    ///
    /// `source` says what printed it:
    ///
    /// - `cargo` — a build's cargo (its `Compiling …` / `Finished …`
    ///   lines); `target` says whose build;
    /// - `server` ([`SERVER_OUTPUT_SOURCE`]) — the full-stack project's
    ///   own server PROCESS while it runs: its request logs, tracing,
    ///   panics, and the `cargo run` lines that start it. Not the dev
    ///   loop's: a view showing the loop's progress leaves these out
    ///   unless asked, and they are also written to the session's
    ///   `server.log` ([`SessionServer::log_file`]);
    /// - `wasm-bindgen`, `wasm-opt`, `premint-dump`, `hotpatch` — the web
    ///   bundler's steps;
    /// - `runtime-server-host` — runtime-server mode's host and sidecar;
    /// - `lint`, `dev` — the CLI's own advisory output.
    ///
    /// Consumers should treat an unknown source as the dev loop's.
    Output {
        source: String,
        line: String,
        /// The row the line belongs to, when it belongs to one: the
        /// build's target for `cargo`, [`SERVER_TARGET`] for `server`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target: Option<String>,
    },
    /// A step of a test run (`idealyst test`). The step's own name is
    /// inlined: `"type": "test", "event": "case_finished"`. See
    /// [`test_run`].
    Test {
        #[serde(flatten)]
        event: test_run::TestEvent,
    },
}

/// The event schema's major version, carried in every envelope as `v`.
///
/// The schema is a contract: within one major version changes are
/// ADDITIVE only — a new event type, a new optional field, a new enum
/// value a consumer can ignore. Renaming or removing a field, changing a
/// type, or giving an existing field a new meaning bumps this number.
/// Consumers should ignore event types and fields they do not know.
/// `idealyst dev --events-schema` prints the JSON Schema ([`json_schema`]).
pub const SCHEMA_VERSION: u32 = 1;

/// An event with its place in the session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Envelope {
    /// The schema's major version ([`SCHEMA_VERSION`]).
    pub v: u32,
    /// Session-relative sequence number, from 1, gap-free per reporter.
    pub seq: u64,
    /// Milliseconds since the reporter was created, from a monotonic
    /// clock.
    pub at_ms: u64,
    #[serde(flatten)]
    pub event: DevEvent,
}

/// Something that consumes events.
///
/// Called on whichever thread emitted the event, with the reporter's
/// fan-out lock held — so a sink sees events in sequence order, and must
/// not block for long.
pub trait Sink: Send + Sync {
    fn emit(&self, envelope: &Envelope);
}

struct Hub {
    origin: Instant,
    seq: AtomicU64,
    /// Held across assign-and-fan-out, so every sink receives events in
    /// `seq` order even when several threads emit at once.
    sinks: Mutex<Vec<Arc<dyn Sink>>>,
}

/// A cheap, cloneable handle every producer on the dev path emits
/// through. Clones share one sequence and one set of sinks.
#[derive(Clone)]
pub struct Reporter {
    hub: Arc<Hub>,
}

impl std::fmt::Debug for Reporter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let sinks = self.hub.sinks.lock().map(|s| s.len()).unwrap_or(0);
        write!(f, "Reporter({sinks} sink(s))")
    }
}

impl Default for Reporter {
    /// Plain lines on stderr: exactly what a producer printed before it
    /// took a reporter. A caller that never wires one up keeps the old
    /// behaviour.
    fn default() -> Self {
        Self::plain_stderr()
    }
}

impl Reporter {
    /// A reporter with no sinks. Events are numbered and dropped until a
    /// sink is added.
    pub fn new() -> Self {
        Self {
            hub: Arc::new(Hub {
                origin: Instant::now(),
                seq: AtomicU64::new(0),
                sinks: Mutex::new(Vec::new()),
            }),
        }
    }

    /// A reporter printing [`PlainLines`] to stderr.
    pub fn plain_stderr() -> Self {
        let r = Self::new();
        r.add_sink(Arc::new(PlainLines::stderr()));
        r
    }

    /// Add a sink. Events emitted from now on reach it.
    pub fn add_sink(&self, sink: Arc<dyn Sink>) {
        if let Ok(mut sinks) = self.hub.sinks.lock() {
            sinks.push(sink);
        }
    }

    /// Subscribe `sink` to every event emitted from now on — the hook
    /// for anything in-process that wants the session's events. The
    /// built-in sinks are ordinary subscribers too.
    pub fn subscribe(&self, sink: Box<dyn Sink>) {
        self.add_sink(Arc::from(sink));
    }

    /// Replace every sink. The CLI uses this when the interactive panel
    /// takes over the terminal: the plain stderr sink comes out, the
    /// panel's queue goes in, and every clone already handed out follows.
    pub fn set_sinks(&self, new: Vec<Arc<dyn Sink>>) {
        if let Ok(mut sinks) = self.hub.sinks.lock() {
            *sinks = new;
        }
    }

    /// Emit one event to every sink.
    pub fn emit(&self, event: DevEvent) {
        // A poisoned lock means a sink panicked mid-write. Keep
        // reporting through the others rather than going silent.
        let sinks = match self.hub.sinks.lock() {
            Ok(s) => s,
            Err(p) => p.into_inner(),
        };
        let envelope = Envelope {
            v: SCHEMA_VERSION,
            seq: self.hub.seq.fetch_add(1, Ordering::SeqCst) + 1,
            at_ms: self.hub.origin.elapsed().as_millis() as u64,
            event,
        };
        for sink in sinks.iter() {
            sink.emit(&envelope);
        }
    }

    /// `[source] line`, for a line that has no typed event yet.
    pub fn log(&self, source: impl Into<String>, line: impl Into<String>) {
        self.emit(DevEvent::Log { source: source.into(), line: line.into() });
    }

    /// A verbatim line of subprocess output.
    pub fn output(&self, source: impl Into<String>, line: impl Into<String>) {
        self.emit(DevEvent::Output { source: source.into(), line: line.into(), target: None });
    }

    /// A verbatim line of subprocess output that belongs to `target`'s
    /// row (see [`DevEvent::Output`]).
    pub fn target_output(
        &self,
        target: impl Into<String>,
        source: impl Into<String>,
        line: impl Into<String>,
    ) {
        self.emit(DevEvent::Output {
            source: source.into(),
            line: line.into(),
            target: Some(target.into()),
        });
    }

    pub fn warn(&self, source: impl Into<String>, message: impl Into<String>) {
        self.emit(DevEvent::Warning { source: source.into(), message: message.into() });
    }

    pub fn error(&self, source: impl Into<String>, message: impl Into<String>) {
        self.emit(DevEvent::Error { source: source.into(), message: message.into() });
    }
}

/// The JSON Schema every emitted object ([`Envelope`]) validates
/// against, with the schema version in `$id` and `x-schema-version`.
#[cfg(feature = "schema")]
pub fn json_schema() -> serde_json::Value {
    let mut schema = serde_json::to_value(schemars::schema_for!(Envelope))
        .expect("a derived schema serializes");
    if let Some(obj) = schema.as_object_mut() {
        obj.insert(
            "$id".into(),
            format!("https://idealyst.dev/schemas/dev-events/v{SCHEMA_VERSION}.json").into(),
        );
        obj.insert("title".into(), "idealyst dev event".into());
        obj.insert("x-schema-version".into(), SCHEMA_VERSION.into());
    }
    // `v` is not any integer: it is THIS major version. A consumer that
    // validates rejects a stream from an incompatible `idealyst dev`.
    if let Some(v) = schema.pointer_mut("/properties/v") {
        *v = serde_json::json!({
            "description": "The schema's major version.",
            "const": SCHEMA_VERSION,
            "type": "integer",
        });
    }
    schema
}

/// Whether a file name is an editor's or a tool's scratch file rather
/// than a file someone saved: a `.name.swp`, an `.!12345!name.rs` from
/// BSD `sed -i`, a `sedAaNZmz` from GNU `sed -i`, a `name.rs~` backup, an
/// emacs `#name#`, or the `name.rs.tmp.<pid>.<hex>` (or `name.tmp`) that a
/// write-then-rename save writes before renaming it over the original.
/// Watchers see those beside every save; a [`DevEvent::ChangeDetected`]
/// names the saved files without them.
///
/// A temp-and-rename save is how most tools (and every AI agent edit)
/// write a file, and the watcher can deliver the temp file's events in a
/// batch of their own, before the renamed file's. Such a batch names no
/// saved file at all, so it must not count as a save; the batch that
/// names the final path is the save.
pub fn is_scratch_file(name: &str) -> bool {
    name.starts_with('.')
        || name.starts_with('#')
        || name.ends_with('~')
        || name.ends_with(".tmp")
        || name.contains(".tmp.")
        || is_gnu_sed_temp(name)
}

/// GNU `sed -i` writes its output to `sedXXXXXX` (mkostemp: six
/// alphanumerics, no extension) in the edited file's directory, then
/// renames it over the original.
fn is_gnu_sed_temp(name: &str) -> bool {
    name.strip_prefix("sed")
        .is_some_and(|rest| rest.len() == 6 && rest.bytes().all(|b| b.is_ascii_alphanumeric()))
}

static GLOBAL: OnceLock<Reporter> = OnceLock::new();

/// Install the process-wide reporter. The first call wins; later calls
/// return `false` and change nothing. The CLI installs the session's
/// reporter here so code with no handle threaded to it (a log shim, a
/// leaf helper) still reaches the session's sinks.
pub fn install_global(reporter: Reporter) -> bool {
    GLOBAL.set(reporter).is_ok()
}

/// The process-wide reporter: the installed one, or plain stderr.
pub fn global() -> Reporter {
    GLOBAL.get_or_init(Reporter::plain_stderr).clone()
}

/// How much a [`PlainLines`] sink prints.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verbosity {
    /// Only events that correspond to a line the CLI printed before
    /// events existed, rendered as that line. The terminal default.
    Legacy,
    /// Also events that had no line (page acks, change detection, stage
    /// boundaries, cargo progress), each prefixed with its session time.
    /// The session log file.
    Verbose,
}

/// Renders each event as a plain text line. See [`plain::render`].
pub struct PlainLines<W: Write + Send> {
    out: Mutex<W>,
    verbosity: Verbosity,
}

impl PlainLines<std::io::Stderr> {
    pub fn stderr() -> Self {
        Self::new(std::io::stderr(), Verbosity::Legacy)
    }
}

impl<W: Write + Send> PlainLines<W> {
    pub fn new(out: W, verbosity: Verbosity) -> Self {
        Self { out: Mutex::new(out), verbosity }
    }

    /// Take the writer back (tests).
    pub fn into_inner(self) -> W {
        match self.out.into_inner() {
            Ok(w) => w,
            Err(p) => p.into_inner(),
        }
    }
}

impl<W: Write + Send> Sink for PlainLines<W> {
    fn emit(&self, envelope: &Envelope) {
        let text = match self.verbosity {
            Verbosity::Legacy => plain::render(&envelope.event),
            Verbosity::Verbose => plain::render_verbose(envelope),
        };
        let Some(text) = text else { return };
        if let Ok(mut out) = self.out.lock() {
            // Write errors are dropped: a closed stderr must not take the
            // dev loop down with it.
            let _ = writeln!(out, "{text}");
            let _ = out.flush();
        }
    }
}

/// One JSON object per event, one per line.
pub struct JsonLines<W: Write + Send> {
    out: Mutex<W>,
}

impl<W: Write + Send> JsonLines<W> {
    pub fn new(out: W) -> Self {
        Self { out: Mutex::new(out) }
    }
}

impl JsonLines<std::io::Stdout> {
    pub fn stdout() -> Self {
        Self::new(std::io::stdout())
    }
}

impl JsonLines<std::io::BufWriter<std::fs::File>> {
    /// Create (truncate) `path`, making its parent directory.
    pub fn file(path: &std::path::Path) -> std::io::Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        Ok(Self::new(std::io::BufWriter::new(std::fs::File::create(path)?)))
    }
}

impl<W: Write + Send> Sink for JsonLines<W> {
    fn emit(&self, envelope: &Envelope) {
        let Ok(line) = serde_json::to_string(envelope) else { return };
        if let Ok(mut out) = self.out.lock() {
            let _ = writeln!(out, "{line}");
            // Flushed per event: a tool tailing the file must see an
            // event when it happens, not when a buffer fills.
            let _ = out.flush();
        }
    }
}

/// Buffers events for a consumer that drains them itself — the panel,
/// which runs on its own frame clock, and tests.
#[derive(Clone, Default)]
pub struct Queue {
    inner: Arc<Mutex<VecDeque<Envelope>>>,
}

impl Queue {
    pub fn new() -> Self {
        Self::default()
    }

    /// Everything emitted since the last drain, oldest first.
    pub fn drain(&self) -> Vec<Envelope> {
        match self.inner.lock() {
            Ok(mut q) => q.drain(..).collect(),
            Err(_) => Vec::new(),
        }
    }

    pub fn len(&self) -> usize {
        self.inner.lock().map(|q| q.len()).unwrap_or(0)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl Sink for Queue {
    fn emit(&self, envelope: &Envelope) {
        if let Ok(mut q) = self.inner.lock() {
            q.push_back(envelope.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clones_share_one_sequence_and_one_set_of_sinks() {
        let r = Reporter::new();
        let q = Queue::new();
        r.add_sink(Arc::new(q.clone()));
        let r2 = r.clone();
        r.log("dev", "a");
        r2.log("dev", "b");
        let seqs: Vec<u64> = q.drain().iter().map(|e| e.seq).collect();
        assert_eq!(seqs, vec![1, 2]);
    }

    #[test]
    fn set_sinks_redirects_every_clone() {
        let r = Reporter::new();
        let first = Queue::new();
        r.add_sink(Arc::new(first.clone()));
        let handed_out = r.clone();
        let second = Queue::new();
        r.set_sinks(vec![Arc::new(second.clone())]);
        handed_out.log("dev", "after");
        assert!(first.is_empty());
        assert_eq!(second.len(), 1);
    }

    #[test]
    fn concurrent_emitters_deliver_in_sequence_order() {
        let r = Reporter::new();
        let q = Queue::new();
        r.add_sink(Arc::new(q.clone()));
        let threads: Vec<_> = (0..8)
            .map(|t| {
                let r = r.clone();
                std::thread::spawn(move || {
                    for i in 0..200 {
                        r.log("t", format!("{t}/{i}"));
                    }
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        let seqs: Vec<u64> = q.drain().iter().map(|e| e.seq).collect();
        assert_eq!(seqs.len(), 1600);
        assert!(seqs.windows(2).all(|w| w[1] == w[0] + 1), "a sink saw events out of order");
    }

    #[test]
    fn scratch_files_are_told_from_saved_ones() {
        for scratch in [
            ".app.rs.swp",
            ".!21378!app.rs",
            "app.rs~",
            "#app.rs#",
            // A temp-and-rename save (editor/agent writes) and GNU
            // `sed -i`.
            "skeleton.rs.tmp.20647.8b2d7e43908b",
            "skeleton.rs.tmp",
            "sedAaNZmz",
        ] {
            assert!(is_scratch_file(scratch), "{scratch}");
        }
        for saved in ["app.rs", "Cargo.toml", "lib.rs", "sed.rs", "sedation", "sedAaNZmz.rs", "tmp.rs"] {
            assert!(!is_scratch_file(saved), "{saved}");
        }
    }

    #[test]
    fn timestamps_never_go_backwards() {
        let r = Reporter::new();
        let q = Queue::new();
        r.add_sink(Arc::new(q.clone()));
        for _ in 0..50 {
            r.log("dev", "x");
        }
        let at: Vec<u64> = q.drain().iter().map(|e| e.at_ms).collect();
        assert!(at.windows(2).all(|w| w[1] >= w[0]));
    }
}
