//! WebSocket transport for the dev-side of the hot-reload protocol.
//!
//! **Session assignment is a server-side decision.** Clients never
//! name a session. The host is configured with a [`SessionMode`]:
//!
//! - [`SessionMode::PerClient`] (default): every connection gets a
//!   fresh server-minted id and its own isolated author runtime in
//!   the sidecar. Two phones connecting see independent scenes.
//! - [`SessionMode::Shared`]: every connection lands on the same
//!   well-known "shared" session. The legacy "one author, many synced
//!   devices" mode — flip the mode flag on the host (typically via
//!   `IDEALYST_AAS_MULTI_SESSION=0`) when you want all your devices
//!   to mirror each other.
//!
//! Clients still send a [`wire::ClientIdentity`] in their Hello so the
//! server's logs (and the future session-picker dev tool) can show
//! "iPhone 15 Pro Sim" rather than "ws://1.2.3.4:5678/anon".
//!
//! The host owns a per-session [`WireRecordingBackend`] *mirror* that
//! accumulates everything the sidecar emits for that session. New
//! clients catching up to an existing session get a snapshot off the
//! right mirror; live clients get incremental deltas keyed by per-client
//! cursors. A hot-patch rerender comes through as a
//! [`SidecarOut::SessionReset`] which clears the mirror and bumps its
//! epoch, forcing every client in that session to re-snapshot.
//!
//! **A PerClient session lives as long as its client.** No client can
//! attach to a minted session later (a reconnect, a browser reload
//! included, mints a new one), so once its client is gone the host
//! closes it: `CloseSession` to the sidecar, and the mirror and the
//! tracker entry dropped. The pinned sessions (`"shared"`, and
//! `"primary"` in single-process mode) stay for the next client.
//!
//! **Single-threaded poll loop.** The framework runtime is `Rc`-based
//! and the per-session mirrors are `!Send`, so the entire transport
//! lives on one thread that:
//!
//! 1. Accepts new TCP connections (non-blocking), and attaches the ones
//!    whose handshake has finished.
//! 2. Reads pending WebSocket frames from every connected client.
//! 3. Dispatches inbound app events through the sidecar — tagged with
//!    the client's session id.
//! 4. Drains sidecar→host frames (`Commands`, `SessionReset`,
//!    `SessionEnded`, …) and applies them to the right session mirror.
//! 5. Broadcasts any new commands per session to the clients attached
//!    to that session (each advances its own cursor independently).
//!
//! **No connection blocks the loop.** Each new connection runs its
//! WebSocket upgrade and waits for its client's [`AppToDev::Hello`] on a
//! handshake thread of its own, and hands the finished socket to the loop
//! over a channel. The loop shuts down any socket still in its handshake
//! [`HANDSHAKE_DEADLINE`] after accept, so a connection that sends nothing
//! (`nc host port`, Wi-Fi lost mid-handshake), never says Hello, or
//! trickles its bytes holds only its own thread, and only that long.
//! From attach on, the socket is non-blocking: a write the kernel cannot
//! take stays queued in tungstenite for the next tick's flush.
//!
//! Wire framing: each WebSocket message body is JSON-encoded
//! [`DevToApp`] (server → client) or [`AppToDev`] (client → server).

use std::collections::{HashMap, HashSet};
use std::io::ErrorKind;
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use tungstenite::{Message, WebSocket};
use runtime_shared::ColorScheme;
use wire::{AppToDev, ClientIdentity, DevToApp, WireColorScheme, WireTheme, PROTOCOL_VERSION};

/// How the host assigns sessions to incoming clients. Controls the
/// "per-device" vs "synced collaborative" behavior end-to-end.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum SessionMode {
    /// Default. Every connection gets a unique server-minted session
    /// id and its own isolated author runtime in the sidecar.
    PerClient,
    /// Legacy mode. Every connection attaches to one shared session
    /// (id: `"shared"`), so multiple devices drive the same scene.
    Shared,
}

impl Default for SessionMode {
    fn default() -> Self {
        Self::PerClient
    }
}

impl SessionMode {
    /// Parse from the `IDEALYST_AAS_MULTI_SESSION` env-var convention.
    /// `"0"` / `"false"` / `"no"` / `"off"` → `Shared`; anything else
    /// (including unset, empty, `"1"`) → `PerClient`.
    pub fn from_env() -> Self {
        match std::env::var("IDEALYST_AAS_MULTI_SESSION").ok().as_deref() {
            Some("0") | Some("false") | Some("no") | Some("off") | Some("FALSE") => {
                SessionMode::Shared
            }
            _ => SessionMode::PerClient,
        }
    }
}

fn wire_color_scheme_to_core(s: WireColorScheme) -> ColorScheme {
    match s {
        WireColorScheme::Light => ColorScheme::Light,
        WireColorScheme::Dark => ColorScheme::Dark,
        WireColorScheme::Auto => ColorScheme::Auto,
    }
}

use crate::WireRecordingBackend;

/// Tick between polls. Bounds the worst-case forwarding latency.
/// 20ms is well under human-perceptible delay for interaction
/// echo across clients while keeping CPU idle most of the time.
const TICK_INTERVAL: Duration = Duration::from_millis(20);

/// Total budget for a new connection's WebSocket upgrade and its
/// client's first [`AppToDev::Hello`], counted from accept; past it the
/// socket is shut down. A handshake holds only its own thread, so this is
/// sized for a device on a lossy network (a lost segment costs a 1 s
/// retransmit), not for loop latency.
const HANDSHAKE_DEADLINE: Duration = Duration::from_secs(5);

/// Handshakes in flight at once. A connection past it is closed on
/// accept, so a burst of sockets cannot start a thread each.
const MAX_PENDING_HANDSHAKES: usize = 32;

/// What a client's Hello carries: app name, color scheme, initial URL,
/// identity, viewport, and whether it applies native style states.
type HelloFields = (
    String,
    WireColorScheme,
    Option<String>,
    ClientIdentity,
    Option<wire::WireViewport>,
    bool,
);

/// Grace period before the host logs a one-time "no client connected;
/// robot bridge is session-gated" hint (sidecar mode only). Long enough
/// that a normal `--macos`/`--ios` client connect beats it, short enough
/// to surface the `--web` + server_bin "no live apps" topology quickly.
const NO_CLIENT_HINT_AFTER: Duration = Duration::from_secs(5);

/// One connected client. Holds the WebSocket plus the per-client
/// cursor into the session mirror's append-only log.
struct ClientConn {
    ws: WebSocket<TcpStream>,
    cursor: usize,
    /// Mirror scene epoch this client is in sync with. When the
    /// session's mirror resets (after a hot-patch rerender), its epoch
    /// moves forward; the next broadcast tick detects the mismatch and
    /// sends the client a fresh `snapshot()` instead of the
    /// delta-from-cursor — which would be meaningless across a log
    /// truncation.
    epoch: u64,
    /// Best-effort label for log lines.
    peer: String,
    /// Session id this client is attached to. Indexes into
    /// `SessionTable`.
    session: String,
}

/// Host-side per-session state. The mirror accumulates everything the
/// sidecar emits for this session; a fresh client connecting to the
/// session gets its current snapshot.
struct SessionState {
    mirror: WireRecordingBackend,
}

impl SessionState {
    fn new() -> Self {
        Self {
            mirror: WireRecordingBackend::new(),
        }
    }
}

/// Map of live sessions, keyed by id.
struct SessionTable {
    sessions: HashMap<String, SessionState>,
    /// Sessions the host closed whose `SessionEnded` has not come back:
    /// their late frames are expected, not "unknown session".
    closing: HashSet<String>,
    next_anonymous_seq: u64,
}

impl SessionTable {
    fn new() -> Self {
        Self {
            sessions: HashMap::new(),
            closing: HashSet::new(),
            next_anonymous_seq: 0,
        }
    }

    /// Mint a fresh server-side session id. The platform shows up in
    /// the id so logs and the future dev tool can tell sessions apart
    /// at a glance (e.g. `web_00000003`, `ios_00000001`). The numeric
    /// suffix is global, not per-platform, so collisions across kinds
    /// can't happen.
    fn mint_anonymous(&mut self, identity: &ClientIdentity) -> String {
        self.next_anonymous_seq += 1;
        let prefix = match identity.platform {
            wire::WirePlatform::Web => "web",
            wire::WirePlatform::Ios => "ios",
            wire::WirePlatform::Android => "android",
            wire::WirePlatform::MacOs => "macos",
            wire::WirePlatform::Linux => "linux",
            wire::WirePlatform::Windows => "windows",
            wire::WirePlatform::Other => "client",
        };
        format!("{}_{:08x}", prefix, self.next_anonymous_seq)
    }

    /// Look up `id`, creating a new entry under that id if absent.
    /// Returns `(state_ref, was_created)`. `was_created` tells the
    /// caller whether to send a `CreateSession` IPC frame to the
    /// sidecar.
    fn get_or_create(&mut self, id: &str) -> (&mut SessionState, bool) {
        let created = !self.sessions.contains_key(id);
        let state = self
            .sessions
            .entry(id.to_string())
            .or_insert_with(SessionState::new);
        (state, created)
    }

    fn get(&self, id: &str) -> Option<&SessionState> {
        self.sessions.get(id)
    }
}

/// Listen on `addr` and serve dev-mode hot-reload connections from
/// the supplied recorder. Blocks forever; returns only on a fatal
/// socket error.
///
/// Pass `addr` of `"0.0.0.0:0"` to let the OS assign a port (and
/// listen on every interface, so a phone on LAN can connect). The
/// caller is responsible for telling clients where the bound port
/// lives — the dev-server publishes it via the `port_mirror` arg /
/// `IDEALYST_RUNTIME_SERVER_PORT_FILE` env var, and the CLI bakes
/// `IDEALYST_DEV_ENDPOINT=ws://host:port` into the wrapper builds at
/// `idealyst dev` time.
///
/// `recorder` is retained as a "primary" mirror for single-process
/// (no-sidecar) mode — that's the only path that runs the user code
/// locally and emits commands directly into a host-owned recorder. In
/// sidecar mode the host's recorder is unused; per-session mirrors
/// take over.
pub fn serve(
    addr: impl ToSocketAddrs,
    recorder: WireRecordingBackend,
) -> std::io::Result<()> {
    serve_with_tick_and_port(addr, recorder, || {}, None, None, None)
}

/// Default `SessionMode` for the legacy wrappers (`serve`,
/// `serve_with_port_mirror`, `serve_with_tick`, `serve_with_sidecar`)
/// — those callers don't take a mode parameter; they get
/// `SessionMode::PerClient`. Use [`serve_with_sidecar_and_tracker`]
/// if you need to override.
const LEGACY_DEFAULT_MODE: SessionMode = SessionMode::PerClient;

/// Same as [`serve`] but writes the bound port into the supplied
/// `Arc<Mutex<Option<u16>>>` right after `TcpListener::bind`. Used by
/// the runtime-server host wrapper to thread the port through the rebuild
/// loop's `before_exec` hook — that way the next process image
/// rebinds the same port via `IDEALYST_RUNTIME_SERVER_BIND_PORT`, so any
/// `adb reverse` tunnels (and any hard-coded URLs) stay valid
/// across a hot reload.
pub fn serve_with_port_mirror(
    addr: impl ToSocketAddrs,
    recorder: WireRecordingBackend,
    port_mirror: std::sync::Arc<std::sync::Mutex<Option<u16>>>,
) -> std::io::Result<()> {
    serve_with_tick_and_port(addr, recorder, || {}, Some(port_mirror), None, None)
}

/// Same as [`serve_with_port_mirror`] but also forwards every
/// inbound `AppToDev` event to the sidecar held in `sidecar_slot`
/// — tagged with the connecting client's session id. Used by the
/// split-process runtime-server host where the user's reactive runtime lives
/// in the sidecar.
pub fn serve_with_sidecar(
    addr: impl ToSocketAddrs,
    recorder: WireRecordingBackend,
    port_mirror: std::sync::Arc<std::sync::Mutex<Option<u16>>>,
    sidecar_slot: crate::SidecarSlot,
) -> std::io::Result<()> {
    serve_with_tick_and_port(
        addr,
        recorder,
        || {},
        Some(port_mirror),
        Some(sidecar_slot),
        None,
    )
}

/// Same as [`serve_with_sidecar`] but threads a [`crate::SessionTracker`]
/// the serve loop maintains in lock-step with its own session table.
/// The respawn / watcher thread reads the tracker after spawning a
/// fresh sidecar so it can replay `CreateSession` for every live
/// session, restoring per-session runtimes that would otherwise be
/// stranded by the respawn.
///
/// `mode` chooses between per-client and shared session assignment —
/// see [`SessionMode`].
pub fn serve_with_sidecar_and_tracker(
    addr: impl ToSocketAddrs,
    recorder: WireRecordingBackend,
    port_mirror: std::sync::Arc<std::sync::Mutex<Option<u16>>>,
    sidecar_slot: crate::SidecarSlot,
    tracker: crate::SessionTracker,
    mode: SessionMode,
) -> std::io::Result<()> {
    serve_with_tick_and_port_and_mode(
        addr,
        recorder,
        || {},
        Some(port_mirror),
        Some(sidecar_slot),
        Some(tracker),
        mode,
    )
}

/// Like [`serve`] but runs `on_tick` once per loop iteration on the
/// server thread.
pub fn serve_with_tick<F>(
    addr: impl ToSocketAddrs,
    recorder: WireRecordingBackend,
    on_tick: F,
) -> std::io::Result<()>
where
    F: FnMut(),
{
    serve_with_tick_and_port(addr, recorder, on_tick, None, None, None)
}

/// Public entry. Forwards to [`serve_with_tick_and_port_and_mode`]
/// using the default [`SessionMode::PerClient`]. New code should
/// prefer the explicit-mode variant.
pub fn serve_with_tick_and_port<F>(
    addr: impl ToSocketAddrs,
    recorder: WireRecordingBackend,
    on_tick: F,
    port_mirror: Option<std::sync::Arc<std::sync::Mutex<Option<u16>>>>,
    sidecar_slot: Option<crate::SidecarSlot>,
    session_tracker: Option<crate::SessionTracker>,
) -> std::io::Result<()>
where
    F: FnMut(),
{
    serve_with_tick_and_port_and_mode(
        addr,
        recorder,
        on_tick,
        port_mirror,
        sidecar_slot,
        session_tracker,
        LEGACY_DEFAULT_MODE,
    )
}

/// Internal workhorse with explicit [`SessionMode`]. Everything else
/// (the no-mode public wrappers above) routes through here.
pub fn serve_with_tick_and_port_and_mode<F>(
    addr: impl ToSocketAddrs,
    recorder: WireRecordingBackend,
    mut on_tick: F,
    port_mirror: Option<std::sync::Arc<std::sync::Mutex<Option<u16>>>>,
    sidecar_slot: Option<crate::SidecarSlot>,
    session_tracker: Option<crate::SessionTracker>,
    mode: SessionMode,
) -> std::io::Result<()>
where
    F: FnMut(),
{
    let listener = TcpListener::bind(addr)?;
    listener.set_nonblocking(true)?;
    let bound = listener.local_addr().ok();
    if let Some(a) = bound {
        eprintln!("[dev-server] listening on ws://{}", a);
        if let Some(m) = &port_mirror {
            if let Ok(mut g) = m.lock() {
                *g = Some(a.port());
            }
        }
    }

    let mut clients: Vec<ClientConn> = Vec::new();
    let mut sessions = SessionTable::new();
    let mut handshakes = Handshakes::new();

    // Two pre-existing pinned sessions:
    //
    // - In single-process (no-sidecar) mode the host's recorder *is*
    //   the user runtime, so we register it under `"primary"` and pin
    //   every connecting client to it regardless of mode.
    // - In sidecar + `SessionMode::Shared` mode we register an empty
    //   `"shared"` mirror up front so every client lands on it. The
    //   sidecar gets one `CreateSession` for that id on the first
    //   client connect (same path as any other newly-created session).
    let single_process_mode = sidecar_slot.is_none();
    let pinned_session_id: Option<String> = if single_process_mode {
        sessions.sessions.insert(
            "primary".to_string(),
            SessionState {
                mirror: recorder.clone(),
            },
        );
        eprintln!(
            "[dev-server] single-process mode: primary session bound to host recorder ({} commands cached)",
            recorder.command_count(),
        );
        Some("primary".to_string())
    } else {
        match mode {
            SessionMode::PerClient => {
                eprintln!(
                    "[dev-server] sidecar mode: per-client sessions (each connection gets its own scene)"
                );
                None
            }
            SessionMode::Shared => {
                eprintln!(
                    "[dev-server] sidecar mode: shared session (every client drives the same scene)"
                );
                Some("shared".to_string())
            }
        }
    };

    // One-time hint when the host runs but no client ever attaches.
    // In sidecar mode the Robot bridge (and its `screenshot` verb) is
    // registered *per session*, on the session thread the sidecar spins
    // up only when a client connects (see `run_session_thread_newcore`). The
    // `idealyst dev --web` + `server_bin` topology serves a standalone
    // wasm bundle that runs the app *in the browser* — that browser is
    // not a runtime-server client, so the host never gets a session, the
    // bridge never registers, and robot tooling reports "no live apps
    // discovered." Surface that clearly instead of leaving the user to
    // guess. Single-process mode already has a robot-capable recorder, so
    // the hint only applies to the sidecar path.
    let started = std::time::Instant::now();
    let mut idle_hint_logged = false;
    let mut any_client_ever = false;

    loop {
        accept_new(&listener, &mut handshakes, clients.len());
        handshakes.expire(Instant::now());
        while let Ok(done) = handshakes.done_rx.try_recv() {
            attach(
                done,
                &mut clients,
                &mut sessions,
                sidecar_slot.as_ref(),
                single_process_mode,
                pinned_session_id.as_deref(),
                session_tracker.as_ref(),
            );
        }
        if !clients.is_empty() {
            any_client_ever = true;
        }
        if !single_process_mode
            && !any_client_ever
            && !idle_hint_logged
            && started.elapsed() >= NO_CLIENT_HINT_AFTER
        {
            idle_hint_logged = true;
            eprintln!(
                "[dev-server] no runtime-server client has connected after {}s. The Robot bridge \
                 (and the `screenshot` verb) attaches per session, only once a client connects — \
                 so robot tools will report \"no live apps discovered\" until then. If you ran \
                 `idealyst dev --web` with a server_bin, the app runs in the browser (not as a \
                 runtime-server client), so no session is created here. Use the native sidecar \
                 (`idealyst dev --macos`) for robot/screenshot tooling.",
                NO_CLIENT_HINT_AFTER.as_secs(),
            );
        }
        poll_reads(
            &mut clients,
            sidecar_slot.as_ref(),
            single_process_mode,
            &sessions,
            session_tracker.as_ref(),
        );
        drain_sidecar_inbound(
            &mut sessions,
            &mut clients,
            sidecar_slot.as_ref(),
            session_tracker.as_ref(),
        );
        broadcast_new_commands(&mut clients, &sessions);
        // Only PerClient sessions go: a pinned one waits for the next
        // client.
        if pinned_session_id.is_none() {
            close_abandoned_sessions(&mut sessions, &clients, sidecar_slot.as_ref(), session_tracker.as_ref());
        }
        on_tick();
        std::thread::sleep(TICK_INTERVAL);
    }
}

/// Close every session no client is attached to (see the module docs):
/// tell the sidecar, and forget the mirror and the tracker entry, so a
/// respawn does not re-create it. Covers every way a client goes: a
/// close or read error in `poll_reads`, a failed send in
/// `broadcast_new_commands`, a failed `Hello` reply in `attach`.
fn close_abandoned_sessions(
    sessions: &mut SessionTable,
    clients: &[ClientConn],
    sidecar_slot: Option<&crate::SidecarSlot>,
    tracker: Option<&crate::SessionTracker>,
) {
    let abandoned: Vec<String> = sessions
        .sessions
        .keys()
        .filter(|id| !clients.iter().any(|c| &c.session == *id))
        .cloned()
        .collect();
    for id in abandoned {
        eprintln!("[dev-server] session {id:?} has no client left; closing it");
        sessions.sessions.remove(&id);
        if let Some(t) = tracker {
            t.remove(&id);
        }
        close_in_sidecar(sidecar_slot, &id);
        sessions.closing.insert(id);
    }
}

/// [`crate::Sidecar::close_session`] on the current generation, if one
/// is up. With none (mid-respawn) there is nothing to tell: the tracker
/// entry is already gone, so the replay skips the session.
fn close_in_sidecar(sidecar_slot: Option<&crate::SidecarSlot>, session: &str) {
    let Some(slot) = sidecar_slot else { return };
    let Ok(guard) = slot.lock() else { return };
    if let Some(sidecar) = guard.as_ref() {
        sidecar.close_session(session);
    }
}

/// Pull any pending sidecar→host frames and route them through the
/// per-session mirrors. Runs on the same thread as the rest of the
/// serve loop because `WireRecordingBackend` is `!Send`.
fn drain_sidecar_inbound(
    sessions: &mut SessionTable,
    clients: &mut Vec<ClientConn>,
    sidecar_slot: Option<&crate::SidecarSlot>,
    tracker: Option<&crate::SessionTracker>,
) {
    let Some(slot) = sidecar_slot else { return };
    let Ok(guard) = slot.lock() else { return };
    let Some(sidecar) = guard.as_ref() else { return };
    for msg in sidecar.drain_inbound() {
        match msg {
            crate::SidecarOut::Hello { aslr_reference, app_reference } => {
                sidecar.set_aslr_reference(aslr_reference);
                sidecar.set_app_reference(app_reference);
            }
            crate::SidecarOut::Commands { session, cmds } => {
                if sessions.closing.contains(&session) {
                    // A late batch, or a respawned sidecar that
                    // replayed the session before the close: closed
                    // (again) on the generation that sent it.
                    sidecar.close_session(&session);
                    continue;
                }
                let Some(state) = sessions.sessions.get(&session) else {
                    eprintln!(
                        "[dev-server] sidecar Commands for unknown session {:?}; dropping {} cmds",
                        session,
                        cmds.len(),
                    );
                    continue;
                };
                for cmd in cmds {
                    state.mirror.push_external_command(cmd);
                }
            }
            crate::SidecarOut::SessionReady { session } => {
                if sessions.closing.contains(&session) {
                    sidecar.close_session(&session);
                    continue;
                }
                eprintln!("[dev-server] session ready: {}", session);
            }
            crate::SidecarOut::SessionReset { session } => {
                // The sidecar's session thread tore down + re-rendered
                // after a hot-patch. Drop our mirror's log + scene so
                // the next `Commands` batch lands on an empty mirror,
                // and bump the epoch so every attached client gets
                // re-snapshotted on the next broadcast tick.
                if let Some(state) = sessions.sessions.get(&session) {
                    state.mirror.reset_log_and_scene();
                } else {
                    eprintln!(
                        "[dev-server] SessionReset for unknown session {:?}; ignoring",
                        session
                    );
                }
            }
            crate::SidecarOut::SessionEnded { session } => {
                eprintln!("[dev-server] session ended: {}", session);
                sessions.closing.remove(&session);
                sessions.sessions.remove(&session);
                if let Some(t) = tracker {
                    t.remove(&session);
                }
                // Close every client that was attached to it. They'll
                // reconnect and (typically) land on a fresh session.
                clients.retain_mut(|c| {
                    if c.session == session {
                        let _ = c.ws.close(None);
                        false
                    } else {
                        true
                    }
                });
            }
            crate::SidecarOut::CaptureScreenshot { session, request_id } => {
                // The sidecar's `screenshot` verb wants a real-surface
                // capture. Forward it to every client on that session;
                // the first to reply (via `AppToDev::ScreenshotResult`)
                // wins the `request_id`. If none is attached, the verb
                // times out and falls back to the wgpu replay.
                let mut sent = false;
                for client in clients.iter_mut().filter(|c| c.session == session) {
                    if send(&mut client.ws, &DevToApp::CaptureScreenshot { request_id }).is_ok() {
                        sent = true;
                    }
                }
                if !sent {
                    eprintln!(
                        "[dev-server] CaptureScreenshot req {request_id}: no client attached to \
                         session {session:?}; verb will time out and fall back to replay"
                    );
                }
            }
            crate::SidecarOut::QueryDeviceFrame { session, request_id, node } => {
                // The `get_device_frame` Robot verb wants a node's physical
                // screen-pixel rect from the real client. Forward to every
                // client on that session; the first to reply (via
                // `AppToDev::DeviceFrameResult`) wins the `request_id`. No
                // client → the verb times out and reports "no frame".
                let mut sent = false;
                for client in clients.iter_mut().filter(|c| c.session == session) {
                    if send(
                        &mut client.ws,
                        &DevToApp::QueryDeviceFrame { request_id, node: wire::NodeId(node) },
                    )
                    .is_ok()
                    {
                        sent = true;
                    }
                }
                if !sent {
                    eprintln!(
                        "[dev-server] QueryDeviceFrame req {request_id}: no client attached to \
                         session {session:?}; verb will time out and report no frame"
                    );
                }
            }
        }
    }
}

/// Accept any pending connections without blocking, and start each one's
/// handshake on a thread of its own (see [`Handshakes`]).
fn accept_new(listener: &TcpListener, handshakes: &mut Handshakes, attached: usize) {
    loop {
        match listener.accept() {
            Ok((stream, peer)) => {
                eprintln!(
                    "[dev-server] client connected: {} ({} active)",
                    peer,
                    attached + handshakes.pending.len() + 1
                );
                handshakes.start(stream, peer);
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => return,
            Err(e) => {
                eprintln!("[dev-server] accept error: {}", e);
                return;
            }
        }
    }
}

/// The connections still in their handshake, each on its own thread
/// ([`handshake`]), and the channel the finished ones come back on.
struct Handshakes {
    pending: Vec<PendingHandshake>,
    done_tx: mpsc::Sender<Handshaken>,
    done_rx: mpsc::Receiver<Handshaken>,
}

/// One connection in its handshake, as the loop tracks it.
struct PendingHandshake {
    /// A second handle to the socket, to shut it down at the deadline.
    /// That ends any read or write the handshake thread is blocked in.
    socket: TcpStream,
    peer: SocketAddr,
    deadline: Instant,
    /// Set by whichever side settles the connection first: the thread
    /// (handing the socket over, or giving up) or the loop (shutting it
    /// down at the deadline). The other side then leaves it alone, so a
    /// socket handed over at the deadline is never shut down under its
    /// new owner.
    settled: Arc<AtomicBool>,
}

/// A connection whose upgrade and Hello finished on its handshake
/// thread, for the loop to attach.
struct Handshaken {
    ws: WebSocket<TcpStream>,
    peer: SocketAddr,
    hello: HelloFields,
}

impl Handshakes {
    fn new() -> Self {
        let (done_tx, done_rx) = mpsc::channel();
        Self { pending: Vec::new(), done_tx, done_rx }
    }

    /// Start `stream`'s handshake thread, or close it when
    /// [`MAX_PENDING_HANDSHAKES`] are already running.
    fn start(&mut self, stream: TcpStream, peer: SocketAddr) {
        if self.pending.len() >= MAX_PENDING_HANDSHAKES {
            eprintln!(
                "[dev-server] {} closed: {} handshakes already in flight",
                peer, MAX_PENDING_HANDSHAKES
            );
            return;
        }
        let socket = match stream.try_clone() {
            Ok(socket) => socket,
            Err(e) => {
                eprintln!("[dev-server] {} closed: {}", peer, e);
                return;
            }
        };
        let settled = Arc::new(AtomicBool::new(false));
        let thread_settled = Arc::clone(&settled);
        let done = self.done_tx.clone();
        let spawned = std::thread::Builder::new()
            .name("dev-server-handshake".into())
            .spawn(move || handshake(stream, peer, &thread_settled, &done));
        match spawned {
            Ok(_) => self.pending.push(PendingHandshake {
                socket,
                peer,
                deadline: Instant::now() + HANDSHAKE_DEADLINE,
                settled,
            }),
            Err(e) => eprintln!("[dev-server] {} closed: no handshake thread: {}", peer, e),
        }
    }

    /// Forget the settled handshakes, and shut down the ones still
    /// running past their deadline.
    fn expire(&mut self, now: Instant) {
        self.pending.retain(|p| {
            if p.settled.load(Ordering::Acquire) {
                return false;
            }
            if now < p.deadline {
                return true;
            }
            if settle(&p.settled) {
                eprintln!(
                    "[dev-server] {} no Hello within {:?}; dropping",
                    p.peer, HANDSHAKE_DEADLINE
                );
                let _ = p.socket.shutdown(Shutdown::Both);
            }
            false
        });
    }
}

/// Claim the right to settle a handshake: `true` for the first caller.
fn settle(settled: &AtomicBool) -> bool {
    settled
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_ok()
}

/// One connection's WebSocket upgrade and Hello, on its handshake
/// thread. Its reads block: the loop shuts the socket down at the
/// deadline, and the timeouts end the thread even if a shutdown never
/// reaches a blocked call.
fn handshake(
    stream: TcpStream,
    peer: SocketAddr,
    settled: &AtomicBool,
    done: &mpsc::Sender<Handshaken>,
) {
    // An accepted socket inherits the listener's non-blocking mode on
    // macOS and the BSDs.
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(HANDSHAKE_DEADLINE));
    let _ = stream.set_write_timeout(Some(HANDSHAKE_DEADLINE));
    let finished = tungstenite::accept(stream)
        .map_err(|e| e.to_string())
        .and_then(|mut ws| match read_hello(&mut ws) {
            Ok(hello) => Ok((ws, hello)),
            Err(e) => {
                let _ = ws.close(None);
                Err(format!("no Hello: {}", e))
            }
        });
    // Past the deadline the loop has settled it and shut the socket:
    // whatever this thread got, it drops.
    if !settle(settled) {
        return;
    }
    match finished {
        // A send fails only when the loop has exited; the socket closes
        // with the message.
        Ok((ws, hello)) => {
            let _ = done.send(Handshaken { ws, peer, hello });
        }
        Err(e) => eprintln!("[dev-server] {} handshake failed: {}; dropping", peer, e),
    }
}

/// Bind a client whose handshake finished to its session, send it the
/// server's Hello and the session's current scene, and start pumping it.
fn attach(
    done: Handshaken,
    clients: &mut Vec<ClientConn>,
    sessions: &mut SessionTable,
    sidecar_slot: Option<&crate::SidecarSlot>,
    single_process_mode: bool,
    pinned_session_id: Option<&str>,
    tracker: Option<&crate::SessionTracker>,
) {
    let Handshaken { mut ws, peer, hello } = done;
    // `initial_url` is forwarded: it is the ONLY
    // URL the sidecar ever sees. The app runs natively
    // there, so `window.location` does not exist and every
    // navigator would otherwise open on its configured
    // initial route — making every deep link render the
    // home screen while the address bar still says
    // `/projects/42`. See `SessionFacts::initial_url`.
    let (app_name, color_scheme, initial_url, identity, viewport, native_style_states) =
        hello;
    let label = identity
        .device_label
        .as_deref()
        .map(|s| s.to_string())
        .unwrap_or_else(|| format!("{:?}", identity.platform));
    eprintln!(
        "[dev-server] app hello: {} (platform={:?} label={:?})",
        app_name, identity.platform, label,
    );

    // Decide the session id. Server-only decision: either a
    // pinned id (single-process or Shared mode) or a fresh
    // server-minted id (PerClient mode).
    let session_id = match pinned_session_id {
        Some(id) => id.to_string(),
        None => sessions.mint_anonymous(&identity),
    };

    // Bring the session into existence on the host side.
    // In sidecar mode we also tell the sidecar to spin up
    // the matching author runtime thread.
    let was_created;
    {
        let (_state, created) = sessions.get_or_create(&session_id);
        was_created = created;
    }
    if was_created {
        eprintln!(
            "[dev-server] session {:?} created (peer={})",
            session_id, peer
        );
        if let Some(t) = tracker {
            t.insert(&session_id);
            // Stash the client's reported viewport so
            // `replay_sessions_to_sidecar` can re-emit it
            // when a sidecar respawn (hot-patch fallback)
            // forces session re-creation.
            t.set_viewport(&session_id, viewport);
            // Same reason, same path: a respawn re-creates
            // the session, and re-creating it on the app's
            // configured initial route rather than the one
            // the user is looking at would make every
            // hot-patch fallback a navigation.
            t.set_initial_url(&session_id, initial_url.clone());
            // Same reason again: a respawn that re-created
            // the session as the wrong platform would
            // change layout under the user.
            t.set_platform(&session_id, identity.platform);
            // And again: re-created on the event-driven path,
            // a browser session would lose every hover,
            // press and focus style.
            t.set_native_style_states(&session_id, native_style_states);
        }
        if !single_process_mode {
            if let Some(slot) = sidecar_slot {
                if let Ok(guard) = slot.lock() {
                    if let Some(sidecar) = guard.as_ref() {
                        // Route through ensure_session so the
                        // create is recorded on this sidecar
                        // generation; the event-forward path
                        // re-sends if this raced an empty slot.
                        sidecar.ensure_session(
                            &session_id,
                            crate::SessionFacts {
                                viewport,
                                initial_url: initial_url.clone(),
                                platform: identity.platform,
                                native_style_states,
                            },
                        );
                    }
                }
            }
        }
    } else {
        eprintln!(
            "[dev-server] session {:?} attaching peer {}",
            session_id, peer
        );
    }

    // Reflect the client's color scheme onto its session's
    // mirror so author code reading `color_scheme()` on the
    // sidecar's recorder side sees the right value. (In
    // sidecar mode this affects the mirror only — the
    // sidecar's per-session recorder is updated through the
    // forwarded ColorSchemeChanged event.)
    if let Some(state) = sessions.get(&session_id) {
        state.mirror.set_color_scheme(wire_color_scheme_to_core(color_scheme));
    }

    // The loop never blocks on a client: from here on the socket is
    // non-blocking, and a write the kernel cannot take whole stays
    // queued in tungstenite for the next tick's flush.
    let _ = ws.get_mut().set_nonblocking(true);
    let _ = ws.get_ref().set_read_timeout(None);
    let _ = ws.get_ref().set_write_timeout(None);
    if !committed(send_hello(&mut ws, &session_id)) {
        return;
    }

    // Snapshot the live scene as the client attaches, and capture the
    // cursor at the same instant.
    let (cursor_at_snapshot, snapshot, epoch_at_snapshot) = {
        let Some(state) = sessions.get(&session_id) else {
            eprintln!(
                "[dev-server] session {:?} disappeared between create and snapshot",
                session_id
            );
            return;
        };
        (
            state.mirror.command_count(),
            state.mirror.snapshot(),
            state.mirror.epoch(),
        )
    };
    if !snapshot.is_empty() {
        eprintln!(
            "[dev-server] catching up {} (session={}) with {} commands",
            peer,
            session_id,
            snapshot.len(),
        );
        if !committed(send(&mut ws, &DevToApp::Commands(snapshot))) {
            return;
        }
    }
    clients.push(ClientConn {
        ws,
        cursor: cursor_at_snapshot,
        epoch: epoch_at_snapshot,
        peer: peer.to_string(),
        session: session_id,
    });
}

/// Whether a send went out or is queued for the next tick's flush.
fn committed(sent: Result<(), TransportError>) -> bool {
    matches!(sent, Ok(()) | Err(TransportError::WouldBlockBuffered))
}

/// Wait for the first `AppToDev::Hello` frame on a socket that has just
/// upgraded, on its handshake thread. A ping is answered and the wait
/// goes on: the loop's deadline ends it.
fn read_hello(ws: &mut WebSocket<TcpStream>) -> Result<HelloFields, TransportError> {
    loop {
        match ws.read() {
            Ok(Message::Text(t)) => {
                let msg: AppToDev = serde_json::from_str(t.as_str())
                    .map_err(|e| TransportError::Decode(e.to_string()))?;
                return extract_hello(msg);
            }
            Ok(Message::Binary(b)) => {
                let msg: AppToDev = serde_json::from_slice(&b)
                    .map_err(|e| TransportError::Decode(e.to_string()))?;
                return extract_hello(msg);
            }
            Ok(Message::Ping(p)) => {
                let _ = ws.send(Message::Pong(p));
            }
            Ok(Message::Close(_)) => {
                return Err(TransportError::Decode("peer closed before Hello".into()));
            }
            Ok(_) => {}
            Err(tungstenite::Error::Io(e))
                if e.kind() == ErrorKind::WouldBlock
                    || e.kind() == ErrorKind::TimedOut =>
            {
                return Err(TransportError::Decode(
                    "no Hello within handshake deadline".into(),
                ));
            }
            Err(e) => return Err(TransportError::Tungstenite(e)),
        }
    }
}

fn extract_hello(msg: AppToDev) -> Result<HelloFields, TransportError> {
    match msg {
        AppToDev::Hello {
            app_name,
            color_scheme,
            initial_url,
            identity,
            viewport,
            native_style_states,
            ..
        } => Ok((app_name, color_scheme, initial_url, identity, viewport, native_style_states)),
        other => Err(TransportError::Decode(format!(
            "expected AppToDev::Hello, got {:?}",
            other
        ))),
    }
}

/// Drain any pending WebSocket frames from each connected client.
/// Disconnected / errored clients are removed.
fn poll_reads(
    clients: &mut Vec<ClientConn>,
    sidecar_slot: Option<&crate::SidecarSlot>,
    single_process_mode: bool,
    sessions: &SessionTable,
    tracker: Option<&crate::SessionTracker>,
) {
    let mut keep = Vec::with_capacity(clients.len());
    for mut client in clients.drain(..) {
        let mut alive = true;
        loop {
            match client.ws.read() {
                Ok(Message::Text(t)) => match serde_json::from_str::<AppToDev>(t.as_str()) {
                    Ok(msg) => handle_app_msg(
                        &client.session,
                        msg,
                        sidecar_slot,
                        single_process_mode,
                        sessions,
                        tracker,
                    ),
                    Err(e) => eprintln!("[dev-server] decode error: {}", e),
                },
                Ok(Message::Binary(b)) => match serde_json::from_slice::<AppToDev>(&b) {
                    Ok(msg) => handle_app_msg(
                        &client.session,
                        msg,
                        sidecar_slot,
                        single_process_mode,
                        sessions,
                        tracker,
                    ),
                    Err(e) => eprintln!("[dev-server] decode error: {}", e),
                },
                Ok(Message::Close(_)) => {
                    eprintln!("[dev-server] {} closed", client.peer);
                    alive = false;
                    break;
                }
                Ok(Message::Ping(p)) => {
                    let _ = client.ws.send(Message::Pong(p));
                }
                Ok(_) => {}
                Err(tungstenite::Error::Io(e)) if e.kind() == ErrorKind::WouldBlock => break,
                Err(tungstenite::Error::ConnectionClosed | tungstenite::Error::AlreadyClosed) => {
                    eprintln!("[dev-server] {} disconnected", client.peer);
                    alive = false;
                    break;
                }
                Err(e) => {
                    eprintln!("[dev-server] {} read error: {}", client.peer, e);
                    alive = false;
                    break;
                }
            }
        }
        if alive {
            keep.push(client);
        }
    }
    *clients = keep;
}

fn handle_app_msg(
    client_session: &str,
    msg: AppToDev,
    sidecar_slot: Option<&crate::SidecarSlot>,
    single_process_mode: bool,
    sessions: &SessionTable,
    tracker: Option<&crate::SessionTracker>,
) {
    // Hello can arrive again only if a client mis-uses the protocol;
    // log + drop.
    if matches!(msg, AppToDev::Hello { .. }) {
        eprintln!("[dev-server] late Hello on session {}; ignoring", client_session);
        return;
    }

    // A real-client screenshot reply is correlation data, not a session
    // event — forward it as a dedicated `SidecarIn::ScreenshotResult` so
    // the sidecar fulfills it on its reader thread (the session thread is
    // blocked in the `screenshot` verb). Routing it as a normal `Event`
    // would deadlock.
    if let AppToDev::ScreenshotResult { request_id, png, width, height, error } = &msg {
        if let Some(slot) = sidecar_slot {
            if let Ok(guard) = slot.lock() {
                if let Some(sidecar) = guard.as_ref() {
                    sidecar.send(crate::SidecarIn::ScreenshotResult {
                        request_id: *request_id,
                        png: png.clone(),
                        width: *width,
                        height: *height,
                        error: error.clone(),
                    });
                }
            }
        }
        return;
    }

    // A real-client `device_frame` reply is correlation data, not a
    // session event — forward as a dedicated `SidecarIn::DeviceFrameResult`
    // so the sidecar fulfills it on its reader thread (the session thread
    // is blocked in the `get_device_frame` verb). Same anti-deadlock
    // routing as `ScreenshotResult`.
    if let AppToDev::DeviceFrameResult { request_id, x, y, width, height, found, error } = &msg {
        if let Some(slot) = sidecar_slot {
            if let Ok(guard) = slot.lock() {
                if let Some(sidecar) = guard.as_ref() {
                    sidecar.send(crate::SidecarIn::DeviceFrameResult {
                        request_id: *request_id,
                        x: *x,
                        y: *y,
                        width: *width,
                        height: *height,
                        found: *found,
                        error: error.clone(),
                    });
                }
            }
        }
        return;
    }

    // Snapshot viewport from ViewportChanged so the SessionTracker
    // can replay it after a sidecar respawn. Forwarding the event
    // to the sidecar still happens below — this is a peek, not a
    // consume.
    if let AppToDev::ViewportChanged { width, height, .. } = &msg {
        if let Some(t) = tracker {
            t.set_viewport(client_session, Some(wire::WireViewport {
                width: *width,
                height: *height,
            }));
        }
    }

    if !single_process_mode {
        if let Some(slot) = sidecar_slot {
            if let Ok(guard) = slot.lock() {
                if let Some(sidecar) = guard.as_ref() {
                    // Lazily (re)create the session on the CURRENT
                    // sidecar generation before forwarding. A
                    // `CreateSession` can miss the live sidecar
                    // (connect-before-ready, or the serve loop
                    // outracing replay after a respawn), after which
                    // every event for this session was dropped forever
                    // at the sidecar's "Event for unknown session;
                    // dropping" guard — the symptom where sidebar taps
                    // over the wire silently did nothing. ensure_session
                    // sends CreateSession at most once per generation
                    // and the sidecar treats dups idempotently.
                    let facts = tracker
                        .map(|t| t.facts(client_session))
                        .unwrap_or_default();
                    sidecar.ensure_session(client_session, facts);
                    sidecar.send(crate::SidecarIn::Event {
                        session: client_session.to_string(),
                        event: msg,
                    });
                    return;
                }
            }
            // Sidecar slot exists but is empty (rebuild in flight).
            return;
        }
    }

    // No sidecar — single-process mode. Dispatch against the primary
    // mirror, which IS the host's live recorder.
    let Some(state) = sessions.get(client_session) else {
        eprintln!(
            "[dev-server] handle_app_msg: no session {:?}; dropping",
            client_session
        );
        return;
    };
    let recorder = &state.mirror;
    match msg {
        AppToDev::Hello { .. } => {} // handled above
        AppToDev::Event { handler, args } => {
            let _ = recorder.dispatch_event(handler, args);
        }
        AppToDev::StateChanged { node, bit, on } => {
            let _ = recorder.dispatch_state(node, bit, on);
        }
        AppToDev::ColorSchemeChanged { scheme } => {
            recorder.set_color_scheme(wire_color_scheme_to_core(scheme));
        }
        AppToDev::ScreenReleased { scope } => {
            recorder.handle_screen_released(scope.0);
        }
        AppToDev::NavigatorDepthChanged { .. } => {}
        AppToDev::ScrollViewScrolled { node, x, y } => {
            recorder.dispatch_scroll(node, x, y);
        }
        AppToDev::LaidOut { pass, frames } => {
            recorder.dispatch_laid_out(pass, frames);
        }
        msg @ (AppToDev::VirtualizerMountItem { .. }
        | AppToDev::VirtualizerReleaseItem { .. }
        | AppToDev::VirtualizerMeasuredSize { .. }
        | AppToDev::VirtualizerScrolled { .. }
        | AppToDev::VirtualizerStartReached { .. }
        | AppToDev::VirtualizerAtEnd { .. }) => {
            recorder.dispatch_virtualizer(&msg);
        }
        AppToDev::RequestFrame { .. } => {
            // Single-process mode has no sidecar to forward to and
            // no per-thread animation clock to drive — local-render
            // mode doesn't use the client-driven raf path. Drop
            // silently. (The sidecar branch above this fn forwards
            // RequestFrame through to the session thread.)
        }
        // Single-process mode: no sidecar session to relay the keyboard
        // to (the sidecar branch above forwards it).
        AppToDev::KeyboardChanged { .. } => {}
        // Same for user activity (the sidecar branch forwards it).
        AppToDev::UserActivity { .. } => {}
        // The host's recorder asked this question; answer it here.
        AppToDev::FontMetrics { id, metrics } => {
            recorder.dispatch_font_metrics(id, metrics);
        }
        // `AppToDev` is `#[non_exhaustive]`: a message newer than this
        // server has nothing to act on.
        _ => {}
        AppToDev::ViewportChanged { .. } => {
            // Single-process mode: the host process IS the renderer,
            // so the browser's resize events don't need to flow to
            // the sidecar (there isn't one). Drop silently. The
            // sidecar branch above forwards ViewportChanged through
            // to the session thread.
        }
        AppToDev::Error { message } => {
            eprintln!("[dev-server] app reported error: {}", message);
        }
        // Single-process mode has no real client capture path; the verb
        // falls back to the wgpu replay, so a result never arrives here.
        AppToDev::ScreenshotResult { .. } => {}
        // Single-process mode has no sidecar round-trip; `device_frame`
        // is answered by the local backend directly, so a wire reply
        // never arrives here.
        AppToDev::DeviceFrameResult { .. } => {}
    }
}

/// Ship every command appended to each session's mirror since each
/// client's cursor. Disconnected clients are pruned.
fn broadcast_new_commands(clients: &mut Vec<ClientConn>, sessions: &SessionTable) {
    let mut keep = Vec::with_capacity(clients.len());
    for mut client in clients.drain(..) {
        let Some(state) = sessions.get(&client.session) else {
            // Session vanished (probably SessionEnded). Drop the
            // client; SessionEnded already issued a close.
            eprintln!(
                "[dev-server] {} session {:?} gone; dropping client",
                client.peer, client.session
            );
            continue;
        };
        let mirror = &state.mirror;
        let new_count = mirror.command_count();
        let mirror_epoch = mirror.epoch();

        if client.epoch != mirror_epoch {
            // Scene reset (hot-patch). Send fresh snapshot.
            let snapshot = mirror.snapshot();
            eprintln!(
                "[dev-server] {} (session={}) epoch advanced ({} → {}); resnap {} cmds",
                client.peer,
                client.session,
                client.epoch,
                mirror_epoch,
                snapshot.len(),
            );
            match send(&mut client.ws, &DevToApp::Commands(snapshot)) {
                Ok(()) | Err(TransportError::WouldBlockBuffered) => {
                    // Either fully written, or buffered inside
                    // tungstenite — a future `flush()` (next tick)
                    // pushes the rest. Either way the message is
                    // committed; advance bookkeeping.
                    client.cursor = new_count;
                    client.epoch = mirror_epoch;
                }
                Err(e) => {
                    eprintln!("[dev-server] {} send failed: {} ; dropping", client.peer, e);
                    continue;
                }
            }
        } else if new_count > client.cursor {
            let cmds = mirror.commands_since(client.cursor);
            match send(&mut client.ws, &DevToApp::Commands(cmds)) {
                Ok(()) | Err(TransportError::WouldBlockBuffered) => {
                    client.cursor = new_count;
                }
                Err(e) => {
                    eprintln!("[dev-server] {} send failed: {} ; dropping", client.peer, e);
                    continue;
                }
            }
        } else {
            // No new data this tick. Try to push out anything
            // tungstenite has buffered from a prior WouldBlock —
            // otherwise it'd sit there indefinitely on a quiet
            // socket. WouldBlock from flush is benign.
            let _ = flush_best_effort(&mut client.ws);
        }
        keep.push(client);
    }
    *clients = keep;
}

fn send_hello<S>(ws: &mut WebSocket<S>, session: &str) -> Result<(), TransportError>
where
    S: std::io::Read + std::io::Write,
{
    let rebuilt_at_ms = std::env::var("IDEALYST_REBUILT_AT_MS")
        .ok()
        .and_then(|s| s.parse::<u64>().ok());
    let hello = DevToApp::Hello {
        protocol_version: PROTOCOL_VERSION,
        theme: WireTheme {
            name: "default".into(),
            color_scheme: WireColorScheme::Auto,
            tokens: Vec::new(),
        },
        rebuilt_at_ms,
        session: session.to_string(),
    };
    send(ws, &hello)
}

fn send<S>(ws: &mut WebSocket<S>, msg: &DevToApp) -> Result<(), TransportError>
where
    S: std::io::Read + std::io::Write,
{
    let bytes = serde_json::to_vec(msg).map_err(|e| TransportError::Encode(e.to_string()))?;
    match ws.send(Message::Binary(bytes.into())) {
        Ok(()) => Ok(()),
        // `send()` internally calls `write()` (buffers the frame
        // into tungstenite's outgoing queue) followed by `flush()`
        // (drains the queue onto the underlying socket). On a
        // non-blocking socket, flush returns WouldBlock when the
        // kernel send buffer can't take the whole frame in one go —
        // e.g. a big initial render of a complex scene. The frame is
        // safely buffered inside tungstenite; the next tick's
        // [`flush_best_effort`] drains it. Treat this as a deferred
        // success rather than a fatal send error.
        Err(tungstenite::Error::Io(e)) if e.kind() == ErrorKind::WouldBlock => {
            Err(TransportError::WouldBlockBuffered)
        }
        Err(e) => Err(TransportError::Tungstenite(e)),
    }
}

/// Drain any bytes tungstenite has buffered internally from a prior
/// WouldBlock send. WouldBlock from `flush` itself is benign — the
/// kernel still can't take more right now; we'll try again next tick.
/// Any non-WouldBlock error is propagated so the caller can decide
/// whether to drop the client.
fn flush_best_effort<S>(ws: &mut WebSocket<S>) -> Result<(), TransportError>
where
    S: std::io::Read + std::io::Write,
{
    match ws.flush() {
        Ok(()) => Ok(()),
        Err(tungstenite::Error::Io(e)) if e.kind() == ErrorKind::WouldBlock => Ok(()),
        Err(e) => Err(TransportError::Tungstenite(e)),
    }
}

/// Like [`serve`] but also drives a Robot bridge handle once per
/// tick. See module-level docs for caveats around Robot + multi-session.
#[cfg(feature = "robot")]
pub fn serve_with_robot_bridge(
    addr: impl ToSocketAddrs,
    recorder: WireRecordingBackend,
    bridge: runtime_shared::robot::bridge::BridgeHandle,
) -> std::io::Result<()> {
    serve_with_tick(addr, recorder, move || bridge.poll())
}

#[derive(Debug)]
pub enum TransportError {
    Io(std::io::Error),
    Handshake(tungstenite::handshake::HandshakeError<tungstenite::ServerHandshake<std::net::TcpStream, tungstenite::handshake::server::NoCallback>>),
    Tungstenite(tungstenite::Error),
    Encode(String),
    Decode(String),
    /// `send()` accepted the message into tungstenite's outgoing
    /// queue but the underlying non-blocking socket couldn't take it
    /// all this tick. Callers should treat this as a deferred
    /// success: advance bookkeeping (the message *is* committed) and
    /// let the next tick's `flush_best_effort` finish the I/O.
    WouldBlockBuffered,
}

impl From<std::io::Error> for TransportError {
    fn from(e: std::io::Error) -> Self {
        TransportError::Io(e)
    }
}

impl std::fmt::Display for TransportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TransportError::Io(e) => write!(f, "io: {}", e),
            TransportError::Handshake(_) => write!(f, "websocket handshake failed"),
            TransportError::Tungstenite(e) => write!(f, "websocket: {}", e),
            TransportError::Encode(s) => write!(f, "encode: {}", s),
            TransportError::Decode(s) => write!(f, "decode: {}", s),
            TransportError::WouldBlockBuffered => {
                write!(f, "send buffered (would block, will flush next tick)")
            }
        }
    }
}

impl std::error::Error for TransportError {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Sidecar, SessionTracker, SidecarIn};
    use std::sync::{Arc, Mutex};
    use wire::{EventArgs, HandlerId};

    /// Regression: an event for a session whose `CreateSession` never
    /// reached the live sidecar (connect-before-ready, or the serve
    /// loop outracing replay after a respawn) used to forward the
    /// `Event` straight through — and the sidecar dropped it at its
    /// "Event for unknown session; dropping" guard, forever. Sidebar
    /// taps over the wire silently did nothing. `handle_app_msg` now
    /// lazily `ensure_session`s first, so the create lands ahead of
    /// the event and the sidecar knows the session.
    #[test]
    fn event_for_uncreated_session_lazily_creates_before_forwarding() {
        let (sidecar, fake_in_rx, _fake_out_tx) = Sidecar::for_test_with_channels();
        let slot = Arc::new(Mutex::new(Some(sidecar)));

        // Host-side state exists for the session (it was accepted), but
        // the sidecar was NEVER told about it — exactly the race.
        let mut sessions = SessionTable::new();
        let _ = sessions.get_or_create("ios_00000001");
        let tracker = SessionTracker::new();
        tracker.insert("ios_00000001");

        handle_app_msg(
            "ios_00000001",
            AppToDev::Event { handler: HandlerId(7), args: EventArgs::Unit },
            Some(&slot),
            false,
            &sessions,
            Some(&tracker),
        );

        // The sidecar must see CreateSession FIRST, then the Event.
        let first = fake_in_rx.try_recv().expect("a frame was forwarded");
        assert!(
            matches!(&first, SidecarIn::CreateSession { session, .. } if session == "ios_00000001"),
            "expected CreateSession first, got {first:?}",
        );
        let second = fake_in_rx.try_recv().expect("the Event follows the create");
        assert!(
            matches!(&second, SidecarIn::Event { session, .. } if session == "ios_00000001"),
            "expected Event second, got {second:?}",
        );

        // A second event for the same session must NOT re-create it:
        // ensure_session dedups per sidecar generation.
        handle_app_msg(
            "ios_00000001",
            AppToDev::Event { handler: HandlerId(8), args: EventArgs::Unit },
            Some(&slot),
            false,
            &sessions,
            Some(&tracker),
        );
        let only = fake_in_rx.try_recv().expect("the second event forwards");
        assert!(
            matches!(&only, SidecarIn::Event { .. }),
            "second event must forward directly, got {only:?}",
        );
        assert!(
            fake_in_rx.try_recv().is_err(),
            "no extra CreateSession on an already-created session",
        );
    }
}
