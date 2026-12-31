//! Host↔sidecar IPC for the split-process runtime-server dev server.
//!
//! ## Architecture
//!
//! The user code runs in a *sidecar* child process. The parent ("host")
//! keeps the WS listeners, mDNS advertise, and the file watcher alive
//! across rebuilds; only the sidecar restarts. Clients never see a
//! socket close, so a reload costs roughly the build time — no
//! reconnect + full-snapshot replay per save, as a single process that
//! `execve`s itself would force.
//!
//! ## Wire format on the IPC
//!
//! Each direction is a stream of length-prefixed JSON frames:
//!
//!   ```text
//!   [u32 LE length][JSON-encoded SidecarOut | SidecarIn]
//!   ```
//!
//! JSON is used (not bincode/postcard) because the same enums are
//! re-serialized verbatim onto the client WebSockets, and the WS
//! transport is JSON. One canonical encoding keeps the host's command
//! mirroring trivially zero-cost: bytes off the sidecar pipe become
//! bytes on the client WS without re-encoding.
//!
//! ## Lifecycle
//!
//! `Sidecar::spawn` starts the child and two background threads:
//!
//! - **reader thread**: parses frames off the child's stdout and
//!   invokes `on_message` with each `SidecarOut`.
//! - **writer thread**: drains an outbound channel and writes
//!   `SidecarIn` frames to the child's stdin.
//!
//! `Sidecar::send` is non-blocking; if the writer thread has died
//! (sidecar exited) the send silently drops. `Sidecar::kill` sends
//! SIGKILL and joins the threads. `Sidecar::restart` is the rebuild
//! entry point — kill + spawn under the same handle.

use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command as ProcCommand, Stdio};
use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use wire::{AppToDev, Command};

/// Frames going *from* the sidecar *to* the host. The sidecar runs
/// the user's reactive runtime and emits these whenever the session
/// produces new wire commands — either at startup (initial snapshot)
/// or in response to an inbound `Event`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", content = "payload")]
pub enum SidecarOut {
    /// First frame the sidecar sends after spawn. Reports the
    /// sidecar's `dlsym("main")` runtime address so the host's
    /// hot-patch builder knows the ASLR slide. Sent before any
    /// session-scoped frame so the host always has a valid value
    /// cached before any file-change-triggered patch build kicks off.
    Hello {
        /// Result of `dlsym(RTLD_DEFAULT, "main")` inside the
        /// freshly-spawned sidecar process.
        aslr_reference: u64,
        /// Runtime address of the user crate's app ROOT fn — the
        /// `fn() -> Element` this sidecar was handed.
        ///
        /// The root is ordinary user code, not a `#[component]`, so it
        /// has no `__*_hot_impl` symbol for the jump-table generator to
        /// pair by name. Reporting its ADDRESS lets the host find the
        /// symbol anyway: subtract the ASLR slide to get the link-time
        /// address, then look that up in the sidecar's symbol table.
        /// Without it, an app whose whole tree lives in `app()` — the
        /// scaffold's own shape — would get nothing from a patch.
        ///
        /// `0` when unknown (an older sidecar, or a boot path that
        /// does not go through `run_newcore`).
        #[serde(default)]
        app_reference: u64,
    },
    /// A batch of newly-produced wire commands for `session`. The host
    /// looks up that session's mirror recorder, appends each command
    /// via `push_external_command`, and broadcasts to connected
    /// clients attached to *that session only*.
    ///
    /// The session id always corresponds to a prior
    /// [`SidecarIn::CreateSession`] from the host. If the sidecar
    /// emits a `Commands` for an id the host never created, the host
    /// drops the batch and logs (likely a race during teardown).
    Commands {
        session: String,
        cmds: Vec<Command>,
    },
    /// Sidecar acknowledges that the session thread has spawned and
    /// finished its initial render. Mostly diagnostic — the host
    /// doesn't block on it.
    SessionReady { session: String },
    /// The session's scene was torn down (typically after a hot-patch
    /// rerender). Host drops the matching mirror's command log + scene
    /// before applying the following `Commands` frame, and broadcasts
    /// a fresh snapshot to every attached client. Always paired with a
    /// `Commands` frame holding the post-rerender state — emitted
    /// strictly *before* those commands so the host knows the next
    /// batch isn't a delta on the old log.
    SessionReset { session: String },
    /// Sidecar reports a session thread has exited (panic / orderly
    /// shutdown). Host removes the session's mirror and disconnects
    /// the clients attached to it (they'll typically reconnect and
    /// land on a fresh session).
    SessionEnded { session: String },
    /// The `screenshot` Robot verb wants a **real client** capture. The
    /// host forwards this to `session`'s connected client(s) as a
    /// `wire::DevToApp::CaptureScreenshot { request_id }`; the client's
    /// `wire::AppToDev::ScreenshotResult` comes back as a
    /// [`SidecarIn::ScreenshotResult`] carrying the same `request_id`.
    CaptureScreenshot { session: String, request_id: u64 },
    /// The `get_device_frame` Robot verb wants a node's physical
    /// screen-pixel rect from the **real client**. The host forwards
    /// this to `session`'s client as a
    /// `wire::DevToApp::QueryDeviceFrame { request_id, node }`; the
    /// client's `wire::AppToDev::DeviceFrameResult` comes back as a
    /// [`SidecarIn::DeviceFrameResult`] carrying the same `request_id`.
    QueryDeviceFrame {
        session: String,
        request_id: u64,
        node: u64,
    },
}

/// Frames going *from* the host *to* the sidecar. Carries the
/// per-session lifecycle plus the legacy event/patch payloads.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", content = "payload")]
pub enum SidecarIn {
    /// Tell the sidecar to spin up a new author runtime thread under
    /// `session`. The sidecar spawns a thread, runs `render(app())`
    /// against a per-session `WireRecordingBackend`, and starts
    /// streaming back [`SidecarOut::Commands`] tagged with this
    /// session id. If the sidecar already has a thread under the
    /// same id it drops the message — host-side dedup is the
    /// authoritative gate so this is just a safety net.
    ///
    /// `viewport` carries the client's initial size, extracted from
    /// the client's `AppToDev::Hello`. It's bundled here (rather
    /// than sent as a separate `ViewportChanged` event afterwards)
    /// so the session thread can apply it BEFORE `mount(app)` runs
    /// — that way the user's `app()` (and any `effect!` it
    /// schedules with viewport-dependent math) sees the right size
    /// from frame zero. `None` means the client didn't report one;
    /// the recorder's `frame()` falls back to `None` and author
    /// code uses its hardcoded default.
    CreateSession {
        session: String,
        #[serde(default)]
        viewport: Option<wire::WireViewport>,
        /// The browser's address bar at connect (`AppToDev::Hello`'s
        /// `initial_url`), or `None` for a client that has no URL.
        ///
        /// Bundled into session creation for the same reason `viewport`
        /// is: the author's navigators read it during the FIRST mount,
        /// and a value that arrives afterwards has already missed the
        /// only question it answers. The session thread parks it in
        /// `runtime_shared`'s headless initial-path slot — a
        /// thread-local, and the sidecar runs one thread per session,
        /// so two browser tabs on two deep links cannot see each
        /// other's.
        #[serde(default)]
        initial_url: Option<String>,
        /// What the client is (`AppToDev::Hello`'s
        /// `identity.platform`). See `SessionFacts::platform`.
        #[serde(default)]
        platform: wire::WirePlatform,
        /// Whether the client switches style states itself
        /// (`AppToDev::Hello`'s `native_style_states`). See
        /// `SessionFacts::native_style_states`.
        #[serde(default)]
        native_style_states: bool,
    },
    /// Tell the sidecar to shut down the named session's thread. The
    /// thread drops its `Owner` (firing teardown effects) and exits.
    /// The sidecar emits [`SidecarOut::SessionEnded`] once the thread
    /// is joined.
    CloseSession { session: String },
    /// Forward a client→app event to the named session's thread. The
    /// session thread dispatches through its local
    /// `WireRecordingBackend::dispatch_event` (or the equivalent for
    /// `ScreenReleased`, etc.). Events for an unknown session are
    /// dropped + logged.
    Event {
        session: String,
        event: AppToDev,
    },
    /// Install a hot-patch jump table. The host built this from a
    /// freshly-linked patch dylib; the sidecar dlopens it via
    /// `dev_hot::apply_patch` and any subsequent component
    /// dispatch lands in the patched body. The dylib is loaded once
    /// process-wide; every running session thread is then told to
    /// tear down its `Owner` and re-render so it picks up the new
    /// component bodies. JumpTable's PathBuf must be readable from
    /// the sidecar's filesystem (typically somewhere under
    /// `target/idealyst/.../patches/`).
    ApplyPatch {
        /// Serialized as JSON so the IPC frame stays a single
        /// `serde_json::to_vec` round-trip. The sidecar parses
        /// this back into `subsecond_types::JumpTable` and feeds
        /// it to `dev_hot::apply_patch`.
        table_json: String,
    },
    /// Apply a dev-time **overlay patch** to every live session.
    ///
    /// The host decided that a save needs no rebuild (see
    /// `dev_reload::overlay_decide`) and is asking the running app to
    /// take the edit directly. The sidecar routes it to each session
    /// thread, which applies it to that session's own `SceneSession`:
    /// staged for future builds of the site, AND applied live to what is
    /// mounted.
    ///
    /// The resulting backend calls go through that session's recorder,
    /// so they reach attached clients as ordinary
    /// [`SidecarOut::Commands`] and update the recorder's scene mirror —
    /// which is what makes a client connecting a second later snapshot
    /// the PATCHED tree. Forwarding the patch to the clients instead
    /// would do neither: they replay commands and do not run the app.
    ///
    /// Carried as JSON for the same reason `ApplyPatch` carries its
    /// table that way — one `serde_json` round-trip per frame, and the
    /// payload's shape stays owned by the crate that defines it.
    OverlayPatch {
        /// `wire::WireOverlayPatch`, serialized.
        patch_json: String,
    },
    /// A client's reply to [`SidecarOut::CaptureScreenshot`]. The host
    /// received `wire::AppToDev::ScreenshotResult` from the client and
    /// forwards it here so the blocked `screenshot` Robot verb (waiting
    /// on `request_id` in the process-global pending map) wakes with the
    /// PNG. Handled on the sidecar's main stdin-reader thread — NOT
    /// routed to the (blocked) session thread — so there's no deadlock.
    ScreenshotResult {
        request_id: u64,
        png: Option<Vec<u8>>,
        width: u32,
        height: u32,
        error: Option<String>,
    },
    /// A client's reply to [`SidecarOut::QueryDeviceFrame`]. The host
    /// received `wire::AppToDev::DeviceFrameResult` and forwards it here
    /// so the blocked `get_device_frame` Robot verb (waiting on
    /// `request_id`) wakes with the rect. Handled on the sidecar's
    /// stdin-reader thread — NOT the (blocked) session thread.
    DeviceFrameResult {
        request_id: u64,
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        found: bool,
        error: Option<String>,
    },
}

/// A resolved real-client screenshot: `Ok((png, width, height))` or an
/// error string (unsupported client, no host root, timeout).
type ShotResult = Result<(Vec<u8>, u32, u32), String>;

/// Process-global correlation map for in-flight real-client screenshot
/// requests. The `screenshot` Robot verb (running on a session thread)
/// inserts a `request_id → Sender` and blocks on the paired `Receiver`;
/// the sidecar's stdin-reader thread fulfills it when the matching
/// [`SidecarIn::ScreenshotResult`] arrives. Process-global (not
/// per-session) because the reader thread isn't session-scoped and
/// `request_id`s are unique across the process.
static SHOT_PENDING: std::sync::OnceLock<Mutex<std::collections::HashMap<u64, mpsc::Sender<ShotResult>>>> =
    std::sync::OnceLock::new();
static SHOT_NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

fn shot_pending() -> &'static Mutex<std::collections::HashMap<u64, mpsc::Sender<ShotResult>>> {
    SHOT_PENDING.get_or_init(|| Mutex::new(std::collections::HashMap::new()))
}

/// Allocate a `request_id` and register a one-shot sink for its result.
fn register_shot_request() -> (u64, mpsc::Receiver<ShotResult>) {
    let id = SHOT_NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let (tx, rx) = mpsc::channel();
    shot_pending().lock().expect("shot pending poisoned").insert(id, tx);
    (id, rx)
}

/// Drop a pending request without delivering (timeout cleanup).
fn cancel_shot_request(id: u64) {
    let _ = shot_pending().lock().expect("shot pending poisoned").remove(&id);
}

/// Deliver a client's screenshot reply to the blocked verb, if still
/// waiting. Called from the stdin-reader thread.
fn fulfill_shot_request(id: u64, result: ShotResult) {
    if let Some(tx) = shot_pending().lock().expect("shot pending poisoned").remove(&id) {
        let _ = tx.send(result);
    }
}

/// A resolved real-client `device_frame`: `Some(rect)` when the node is
/// laid out and the backend reports a physical-pixel rect; `None` when
/// it doesn't (not laid out, backend returns `None`, unknown node, or a
/// transport timeout). Robot collapses all "no frame" cases to `None`.
type FrameResult = Option<runtime_shared::primitives::portal::ViewportRect>;

/// Correlation map for in-flight `device_frame` queries — the
/// `device_frame` analog of [`SHOT_PENDING`]. Same threading rules: the
/// `get_device_frame` verb (session thread) registers + blocks; the
/// stdin-reader thread fulfills on [`SidecarIn::DeviceFrameResult`].
static FRAME_PENDING: std::sync::OnceLock<Mutex<std::collections::HashMap<u64, mpsc::Sender<FrameResult>>>> =
    std::sync::OnceLock::new();
static FRAME_NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

fn frame_pending() -> &'static Mutex<std::collections::HashMap<u64, mpsc::Sender<FrameResult>>> {
    FRAME_PENDING.get_or_init(|| Mutex::new(std::collections::HashMap::new()))
}

fn register_frame_request() -> (u64, mpsc::Receiver<FrameResult>) {
    let id = FRAME_NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let (tx, rx) = mpsc::channel();
    frame_pending().lock().expect("frame pending poisoned").insert(id, tx);
    (id, rx)
}

fn cancel_frame_request(id: u64) {
    let _ = frame_pending().lock().expect("frame pending poisoned").remove(&id);
}

/// Deliver a client's `device_frame` reply to the blocked verb. Called
/// from the stdin-reader thread on [`SidecarIn::DeviceFrameResult`].
fn fulfill_frame_request(id: u64, result: FrameResult) {
    if let Some(tx) = frame_pending().lock().expect("frame pending poisoned").remove(&id) {
        let _ = tx.send(result);
    }
}

thread_local! {
    /// The current session thread's IPC sink — the shared stdout writer
    /// and this session's id — so a `device_frame` call made on
    /// the session thread can issue a [`SidecarOut::QueryDeviceFrame`]
    /// and block for the reply. Set once at the top of
    /// `run_session_thread_newcore`; `None` on any non-session thread (where
    /// `device_frame` then has no client to ask and returns `None`).
    static SESSION_SINK: std::cell::RefCell<Option<(Arc<Mutex<FrameOut>>, String)>> =
        const { std::cell::RefCell::new(None) };
}

/// Record the session thread's IPC sink so `device_frame_over_wire` can
/// reach the client. Called at session-thread startup.
fn set_session_sink(out: Arc<Mutex<FrameOut>>, session: String) {
    SESSION_SINK.with(|s| *s.borrow_mut() = Some((out, session)));
}

/// Ask the connected client for `node_id`'s physical screen-pixel rect,
/// blocking (with timeout) for the reply. Returns `None` when there's no
/// session sink (not a wire session), no client replies in time, or the
/// client reports the node has no device frame. Mirrors
/// [`capture_via_client`]'s round-trip. Called by
/// `WireRecordingBackend::device_frame` on the session thread.
pub(crate) fn device_frame_over_wire(node_id: u64) -> FrameResult {
    // Clone the sink out of the thread-local BEFORE the blocking round
    // trip so we don't hold the RefCell borrow across `recv_timeout`.
    let sink = SESSION_SINK.with(|s| s.borrow().clone());
    let (out, session) = sink?;
    let (request_id, rx) = register_frame_request();
    {
        let mut o = match out.lock() {
            Ok(o) => o,
            Err(_) => {
                cancel_frame_request(request_id);
                return None;
            }
        };
        if write_frame(
            &mut *o,
            &SidecarOut::QueryDeviceFrame {
                session: session.clone(),
                request_id,
                node: node_id,
            },
        )
        .is_err()
        {
            cancel_frame_request(request_id);
            return None;
        }
        let _ = o.flush();
    }
    // 2s is plenty for a `getLocationOnScreen`-class call; bounds the
    // Robot verb so "no capable client connected" can't hang the bridge.
    match rx.recv_timeout(std::time::Duration::from_secs(2)) {
        Ok(result) => result,
        Err(_) => {
            cancel_frame_request(request_id);
            None
        }
    }
}

/// Request a real-client capture and block (with timeout) for the reply.
/// Writes a [`SidecarOut::CaptureScreenshot`] to the host, which forwards
/// it to the session's client; the client's reply arrives as a
/// [`SidecarIn::ScreenshotResult`] on the stdin-reader thread and
/// fulfills this request's one-shot. The 4s bound covers "no capable
/// client connected" without hanging the Robot bridge connection.
#[cfg(feature = "screenshot")]
fn capture_via_client(out: &Arc<Mutex<FrameOut>>, session: &str) -> ShotResult {
    let (request_id, rx) = register_shot_request();
    {
        let mut o = out.lock().map_err(|_| "frame channel lock poisoned".to_string())?;
        write_frame(
            &mut *o,
            &SidecarOut::CaptureScreenshot {
                session: session.to_string(),
                request_id,
            },
        )
        .map_err(|e| e.to_string())?;
        let _ = o.flush();
    }
    match rx.recv_timeout(std::time::Duration::from_secs(4)) {
        Ok(result) => result,
        Err(_) => {
            cancel_shot_request(request_id);
            Err("timed out waiting for client reply (no capable client connected?)".into())
        }
    }
}

/// Encode a captured PNG as the Robot verb's `ok` payload —
/// `{png_base64, width, height}` — matching the replay verb's contract
/// so callers don't care which path produced the image.
#[cfg(feature = "screenshot")]
fn screenshot_json(png: &[u8], width: u32, height: u32) -> Result<String, String> {
    use base64::Engine as _;
    let b64 = base64::engine::general_purpose::STANDARD.encode(png);
    serde_json::to_string(&serde_json::json!({
        "png_base64": b64,
        "width": width,
        "height": height,
    }))
    .map_err(|e| format!("screenshot response encode failed: {e}"))
}

/// Handle to a running sidecar. Owns the child process, the writer
/// channel, and the join handles for the I/O threads.
///
/// Inbound `SidecarOut` frames are buffered on the held `inbound_rx`
/// channel. The owner is expected to drain that channel from a thread
/// that owns the `WireRecordingBackend` (which is `!Send` due to its
/// `Rc<RefCell<…>>` storage) and forward the commands via
/// `WireRecordingBackend::push_external_command`. The split-process
/// server's main tick loop does exactly that.
pub struct Sidecar {
    /// `None` for test sidecars constructed via
    /// [`Self::for_test_with_channels`] — these don't own a real
    /// subprocess, just a pair of mpsc channels the test drives
    /// directly. The Drop / kill path branches on this.
    child: Option<Child>,
    /// Outbound channel: host pushes `SidecarIn`, writer thread
    /// drains it onto the child's stdin. Held as `Option` so
    /// [`Self::kill`] can `take()` and drop it — the writer thread
    /// blocks on `recv()` and only exits once every `Sender` to the
    /// channel is gone, so dropping this before `join()` is what
    /// lets `kill()` actually return.
    outbound_tx: Option<mpsc::Sender<SidecarIn>>,
    /// Inbound channel: reader thread pushes `SidecarOut` frames,
    /// owning thread drains via [`Self::drain_inbound`].
    inbound_rx: Mutex<mpsc::Receiver<SidecarOut>>,
    /// Sidecar's runtime `dlsym("main")` address. Populated when
    /// the host drains a [`SidecarOut::Hello`] frame; the
    /// hot-patch builder reads it to compute the ASLR slide for
    /// each patch. Zero until the first Hello arrives.
    aslr_reference: AtomicU64,
    /// Runtime address of the user crate's app root fn, from the same
    /// `Hello` frame. Zero until it arrives, or when the sidecar could
    /// not report one. See [`SidecarOut::Hello::app_reference`].
    app_reference: AtomicU64,
    /// Session ids for which this `Sidecar` instance has already been
    /// sent a `CreateSession`. Scopes "has the sidecar been told about
    /// this session" to the CURRENT sidecar generation: a respawn
    /// replaces the whole `Sidecar` (and this set resets to empty), so
    /// `replay_sessions_to_sidecar` re-creates every live session on
    /// the fresh process. `ensure_session` consults + populates this
    /// so a `CreateSession` that raced the live sidecar (connect-
    /// before-ready, or respawn) is re-sent before the session's first
    /// event is forwarded — closing the "Event for unknown session;
    /// dropping" black hole where dropped taps never reached the app.
    created_sessions: Mutex<HashSet<String>>,
    reader_thread: Option<JoinHandle<()>>,
    writer_thread: Option<JoinHandle<()>>,
}

impl Sidecar {
    /// Spawn the sidecar binary and wire up I/O threads. Frames the
    /// child emits arrive on the internal inbound channel — the
    /// caller pumps them out via [`Self::drain_inbound`] on the
    /// thread that owns the recorder.
    pub fn spawn(program: &std::path::Path) -> std::io::Result<Self> {
        let mut child = ProcCommand::new(program)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()?;
        let stdin = child.stdin.take().expect("sidecar stdin captured");
        let stdout = child.stdout.take().expect("sidecar stdout captured");

        let (outbound_tx, outbound_rx) = mpsc::channel::<SidecarIn>();
        let (inbound_tx, inbound_rx) = mpsc::channel::<SidecarOut>();

        let reader_thread = spawn_reader_thread(stdout, inbound_tx);
        let writer_thread = spawn_writer_thread(stdin, outbound_rx);

        Ok(Self {
            child: Some(child),
            outbound_tx: Some(outbound_tx),
            inbound_rx: Mutex::new(inbound_rx),
            aslr_reference: AtomicU64::new(0),
            app_reference: AtomicU64::new(0),
            created_sessions: Mutex::new(HashSet::new()),
            reader_thread: Some(reader_thread),
            writer_thread: Some(writer_thread),
        })
    }

    /// Test-only constructor: build a `Sidecar` whose IPC is plain
    /// mpsc channels instead of a real child process's stdin/stdout.
    /// The returned `(sidecar, fake_in_rx, fake_out_tx)` lets a test
    /// drive both directions:
    ///
    /// - `fake_in_rx` receives every `SidecarIn` the host sends.
    /// - `fake_out_tx` is what the test uses to emit `SidecarOut`
    ///   frames *as if* they came from the real sidecar.
    ///
    /// Used in dev-server integration tests to verify per-session
    /// routing without compiling and spawning the generated sidecar
    /// binary.
    #[doc(hidden)]
    pub fn for_test_with_channels() -> (
        Self,
        mpsc::Receiver<SidecarIn>,
        mpsc::Sender<SidecarOut>,
    ) {
        let (outbound_tx, fake_in_rx) = mpsc::channel::<SidecarIn>();
        let (fake_out_tx, inbound_rx) = mpsc::channel::<SidecarOut>();
        let sidecar = Self {
            child: None,
            outbound_tx: Some(outbound_tx),
            inbound_rx: Mutex::new(inbound_rx),
            aslr_reference: AtomicU64::new(0),
            app_reference: AtomicU64::new(0),
            created_sessions: Mutex::new(HashSet::new()),
            reader_thread: None,
            writer_thread: None,
        };
        (sidecar, fake_in_rx, fake_out_tx)
    }

    /// Cached ASLR reference reported by the sidecar's `Hello`
    /// frame. Returns 0 until the sidecar has sent its first
    /// frame; callers should treat 0 as "not yet ready".
    pub fn aslr_reference(&self) -> u64 {
        self.aslr_reference.load(Ordering::Relaxed)
    }

    /// Update the cached ASLR reference. Called from the host's
    /// inbound drain loop when a `Hello` frame arrives.
    pub fn set_aslr_reference(&self, addr: u64) {
        self.aslr_reference.store(addr, Ordering::Relaxed);
    }

    /// Cached app-root address reported by the sidecar's `Hello`.
    /// Zero when unknown — the patch builder then simply omits the
    /// root's jump-table entry.
    pub fn app_reference(&self) -> u64 {
        self.app_reference.load(Ordering::Relaxed)
    }

    /// Setter twin of [`Self::set_aslr_reference`].
    pub fn set_app_reference(&self, addr: u64) {
        self.app_reference.store(addr, Ordering::Relaxed);
    }

    /// Queue an outbound frame. Returns immediately; delivery is best
    /// effort. If the sidecar has exited and the writer thread is
    /// gone, the send is dropped silently — the next rebuild will
    /// spawn a fresh sidecar and the event would have been stale
    /// anyway.
    pub fn send(&self, msg: SidecarIn) {
        if let Some(tx) = self.outbound_tx.as_ref() {
            let _ = tx.send(msg);
        }
    }

    /// Ensure the sidecar's CURRENT generation knows about `session`,
    /// sending `CreateSession` exactly once per `Sidecar` instance.
    ///
    /// Every event-forwarding path calls this before forwarding, and
    /// every explicit create/replay routes through it too. Without
    /// this, a `CreateSession` that missed the live sidecar — the slot
    /// was empty mid-spawn at connect time, or the serve loop outran
    /// `replay_sessions_to_sidecar` after a respawn — left the session
    /// permanently unknown to the sidecar, so every subsequent event
    /// was dropped at the "Event for unknown session; dropping" guard
    /// (taps over the wire silently died). Re-sending is safe: the
    /// sidecar treats a duplicate `CreateSession` for an existing id
    /// idempotently. A respawn builds a fresh `Sidecar` with an empty
    /// set, so the next `ensure_session`/replay re-creates the session
    /// on the new process generation.
    pub fn ensure_session(&self, session: &str, facts: SessionFacts) {
        {
            let Ok(mut created) = self.created_sessions.lock() else {
                return;
            };
            // `insert` returns false when the id was already present —
            // already created on this generation, nothing to do.
            if !created.insert(session.to_string()) {
                return;
            }
        }
        self.send(SidecarIn::CreateSession {
            session: session.to_string(),
            viewport: facts.viewport,
            initial_url: facts.initial_url,
            platform: facts.platform,
            native_style_states: facts.native_style_states,
        });
    }


    /// Tell the sidecar's CURRENT generation to close `session`: its
    /// thread drops the session's World and mounted tree, and the sidecar
    /// answers [`SidecarOut::SessionEnded`]. Sent at most once per
    /// generation, and only if this generation created the session: the
    /// host may ask again for every late frame of a closing session, and
    /// only a respawned generation that re-created it from a stale replay
    /// still needs the message.
    pub fn close_session(&self, session: &str) {
        let Ok(mut created) = self.created_sessions.lock() else {
            return;
        };
        if created.remove(session) {
            drop(created);
            self.send(SidecarIn::CloseSession {
                session: session.to_string(),
            });
        }
    }

    /// Pull every `SidecarOut` frame that's arrived since the last
    /// call. Non-blocking; returns an empty vec if nothing is
    /// pending.
    pub fn drain_inbound(&self) -> Vec<SidecarOut> {
        let mut out = Vec::new();
        if let Ok(rx) = self.inbound_rx.lock() {
            while let Ok(msg) = rx.try_recv() {
                out.push(msg);
            }
        }
        out
    }

    /// Kill the child process. Joins the I/O threads (they exit
    /// once their respective pipe ends close + the outbound channel
    /// senders drop). Safe to call once.
    pub fn kill(&mut self) {
        // `kill` is idempotent on the child handle but errors if the
        // process already exited — ignore that case. Test-mode
        // sidecars have no child, so skip the signal.
        if let Some(child) = self.child.as_mut() {
            let _ = child.kill();
            let _ = child.wait();
        }
        // Drop the outbound `Sender` *before* joining the writer
        // thread: the writer thread is parked in `recv()`, and the
        // mpsc receiver only returns `Err` (i.e. the recv loop
        // exits) once every `Sender` to the channel is dropped.
        // Without this drop, `kill()` blocks the watcher thread
        // forever on `writer_thread.join()`. The reader thread is
        // not symmetrically affected — it parks in `read_frame` and
        // unblocks as soon as the child's stdout closes from the
        // SIGKILL above.
        self.outbound_tx.take();
        if let Some(t) = self.reader_thread.take() {
            let _ = t.join();
        }
        if let Some(t) = self.writer_thread.take() {
            let _ = t.join();
        }
    }

    /// Best-effort: synchronously dispatch every pending outbound
    /// `SidecarIn` to whichever channel the writer thread is draining
    /// onto, used in tests to wait for a `send()` to be visible on the
    /// fake receiver before asserting on it. For real sidecars this is
    /// a no-op (the writer thread does the work).
    #[cfg(test)]
    pub fn flush_for_test(&self) {
        // mpsc sends are already synchronous to the bounded queue; the
        // test side reads off the fake receiver directly. No work
        // needed — this is here as a hook in case we move to a buffered
        // transport later.
    }
}

impl Drop for Sidecar {
    fn drop(&mut self) {
        self.kill();
    }
}

/// A shared `Sidecar` slot. Holds the current sidecar (if any) behind
/// a `Mutex` so the rebuild thread and the event-forwarding path can
/// share access. `None` while a swap is in progress or before the
/// first spawn.
pub type SidecarSlot = Arc<Mutex<Option<Sidecar>>>;

/// Send + Sync mirror of the live session-id set. The serve loop
/// (single-threaded, owns the per-session
/// `WireRecordingBackend` mirrors) inserts when a client attaches and
/// removes on `SessionEnded`. The watcher/respawn thread reads this
/// after spawning a fresh sidecar so it can replay `CreateSession`
/// for every active session — keeping the new sidecar in sync with
/// what the host believes is live.
///
/// Without this, a hot-patch fallback that takes the respawn ladder
/// would leave every existing session orphaned on the host (mirror
/// alive, but no author runtime emitting commands).
#[derive(Clone, Default)]
pub struct SessionTracker {
    /// `String → last-known viewport`. The viewport is updated
    /// whenever the host sees an `AppToDev::Hello` or `ViewportChanged`
    /// for that session; `replay_sessions_to_sidecar` reads it so a
    /// hot-patch respawn replays `CreateSession { viewport }` with
    /// the correct size, instead of falling back to None and making
    /// the next raf tick anchor at the welcome's hardcoded 393×800.
    inner: Arc<Mutex<std::collections::HashMap<String, SessionFacts>>>,
}

/// What the host remembers about one client, so a replayed
/// `CreateSession` reconstructs the session the client actually had.
///
/// Everything here is reported by the client on `Hello` and consumed by
/// the author's code during the FIRST mount — which is why it travels
/// with session creation rather than arriving after it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SessionFacts {
    /// Last size the client reported. A respawn that replayed `None`
    /// here made the next raf tick anchor at the hardcoded 393×800.
    pub viewport: Option<wire::WireViewport>,
    /// The browser's address bar at connect, path-only
    /// (`window.location.pathname`). `None` for a client with no URL —
    /// every native shell.
    ///
    /// Kept across a respawn so a hot-patch fallback re-mounts the
    /// session on the screen the user deep-linked to, rather than
    /// dropping it back to the app's configured initial route.
    pub initial_url: Option<String>,
    /// What the CLIENT is. The app runs natively in the sidecar but is
    /// drawing this platform's screen, and `platform()` branches have
    /// to answer for the viewer's machine, not ours.
    pub platform: wire::WirePlatform,
    /// Whether the client's backend switches interaction states,
    /// breakpoints and container queries itself (a browser's CSS). The
    /// session's recorder reports the same from
    /// `StyleOps::handles_states_natively`, so the style engine takes
    /// the path it takes for that backend under `--local`.
    pub native_style_states: bool,
}

impl SessionFacts {
    /// Facts for a client that reported only a viewport.
    pub fn viewport_only(viewport: Option<wire::WireViewport>) -> Self {
        Self { viewport, ..Self::default() }
    }
}

impl SessionTracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert(&self, id: &str) {
        if let Ok(mut g) = self.inner.lock() {
            g.entry(id.to_string()).or_default();
        }
    }

    pub fn remove(&self, id: &str) {
        if let Ok(mut g) = self.inner.lock() {
            g.remove(id);
        }
    }

    /// Record / update the last-known viewport for `id`. Idempotent
    /// when called repeatedly with the same value.
    pub fn set_viewport(&self, id: &str, viewport: Option<wire::WireViewport>) {
        if let Ok(mut g) = self.inner.lock() {
            g.entry(id.to_string()).or_default().viewport = viewport;
        }
    }

    /// Record the URL the client connected on. Set once, from `Hello`;
    /// the sidecar has no live URL to update it from (see
    /// `docs/hot-reload.md`, wire-mode navigation).
    pub fn set_initial_url(&self, id: &str, url: Option<String>) {
        if let Ok(mut g) = self.inner.lock() {
            g.entry(id.to_string()).or_default().initial_url = url;
        }
    }

    /// Record what the client is. Same replay reasoning as the URL: a
    /// respawn re-creates the session, and re-creating it as the wrong
    /// platform changes layout.
    pub fn set_platform(&self, id: &str, platform: wire::WirePlatform) {
        if let Ok(mut g) = self.inner.lock() {
            g.entry(id.to_string()).or_default().platform = platform;
        }
    }

    /// Record whether the client handles style states natively. Same
    /// replay reasoning as the platform.
    pub fn set_native_style_states(&self, id: &str, native: bool) {
        if let Ok(mut g) = self.inner.lock() {
            g.entry(id.to_string()).or_default().native_style_states = native;
        }
    }

    /// Last-known facts for `id`, flattening "session not tracked" and
    /// "tracked but unknown" to the same defaults. Used by the lazy
    /// `ensure_session` event-forward path so a re-sent `CreateSession`
    /// carries what the client last reported.
    pub fn facts(&self, id: &str) -> SessionFacts {
        self.inner
            .lock()
            .ok()
            .and_then(|g| g.get(id).cloned())
            .unwrap_or_default()
    }

    /// Snapshot of the current session set. Used after sidecar respawn
    /// to replay `CreateSession` for each known session.
    pub fn snapshot(&self) -> Vec<(String, SessionFacts)> {
        self.inner
            .lock()
            .map(|g| g.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
            .unwrap_or_default()
    }
}

// ---------------------------------------------------------------------------
// I/O threads
// ---------------------------------------------------------------------------

fn spawn_reader_thread(
    mut stdout: ChildStdout,
    inbound_tx: mpsc::Sender<SidecarOut>,
) -> JoinHandle<()> {
    std::thread::spawn(move || loop {
        let frame = match read_frame::<SidecarOut, _>(&mut stdout) {
            Ok(f) => f,
            Err(e) if is_eof(&e) => {
                eprintln!("[host] sidecar stdout closed");
                break;
            }
            Err(e) => {
                eprintln!("[host] sidecar frame read error: {e}");
                break;
            }
        };
        if inbound_tx.send(frame).is_err() {
            // Receiver dropped — host is tearing the sidecar down.
            break;
        }
    })
}

fn spawn_writer_thread(
    mut stdin: ChildStdin,
    outbound_rx: mpsc::Receiver<SidecarIn>,
) -> JoinHandle<()> {
    std::thread::spawn(move || {
        while let Ok(msg) = outbound_rx.recv() {
            if let Err(e) = write_frame(&mut stdin, &msg) {
                eprintln!("[host] sidecar frame write error: {e}");
                break;
            }
        }
    })
}

// ---------------------------------------------------------------------------
// Frame I/O — re-exported so the sidecar's generated main can use the
// same helpers for the other end of the pipe.
// ---------------------------------------------------------------------------

/// The longest frame [`read_frame`] accepts. Real frames (a session's
/// full command snapshot, a screenshot's PNG) stay far below it; text
/// that is not a frame does not: the first four bytes of a printed line
/// read as a length of hundreds of megabytes or more.
pub const MAX_FRAME_LEN: usize = 256 << 20;

/// Read one length-prefixed JSON frame. Returns `Err(UnexpectedEof)`
/// when the peer closes the pipe cleanly between frames — callers
/// detect that via [`is_eof`] and treat it as a clean exit — and
/// `Err(InvalidData)` for a length over [`MAX_FRAME_LEN`], without
/// allocating it.
pub fn read_frame<T, R>(reader: &mut R) -> std::io::Result<T>
where
    T: serde::de::DeserializeOwned,
    R: Read,
{
    let mut len_bytes = [0u8; 4];
    reader.read_exact(&mut len_bytes)?;
    let len = u32::from_le_bytes(len_bytes) as usize;
    if len > MAX_FRAME_LEN {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!(
                "a frame of {len} bytes is over the {MAX_FRAME_LEN}-byte cap, so the stream is out of step: \
                 something other than the frame writer wrote to the sidecar's stdout (it starts {:?})",
                String::from_utf8_lossy(&len_bytes),
            ),
        ));
    }
    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf)?;
    serde_json::from_slice(&buf).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
}

/// Write one length-prefixed JSON frame, length and body in one write.
pub fn write_frame<T, W>(writer: &mut W, value: &T) -> std::io::Result<()>
where
    T: serde::Serialize,
    W: Write,
{
    // The length goes in front of the body it measures, so the body is
    // serialized after four placeholder bytes.
    let mut frame = vec![0u8; 4];
    serde_json::to_writer(&mut frame, value)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let len = u32::try_from(frame.len() - 4).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    frame[..4].copy_from_slice(&len.to_le_bytes());
    writer.write_all(&frame)?;
    writer.flush()?;
    Ok(())
}

/// The sidecar's frame channel: the pipe the host reads frames from,
/// which is fd 1 when the process starts. It moves to a private
/// descriptor (close-on-exec), and fd 1 is pointed at stderr, so a
/// `println!` from the app or a dependency lands in the log instead of in
/// the frame stream, where the host would read it as a frame length. Call
/// once, before anything could print; [`run_newcore`] does, first thing.
#[cfg(all(unix, feature = "runtime-server"))]
pub fn take_frame_channel() -> std::io::Result<FrameOut> {
    use std::os::fd::FromRawFd;
    // Anything already buffered for fd 1 is not a frame: send it on now,
    // before fd 1 changes, rather than into the log later.
    let _ = std::io::stdout().flush();
    // SAFETY: plain descriptor calls on fds 1 and 2, which every process
    // starts with. The new descriptor is ours alone, so the `File` that
    // owns it closes it once.
    unsafe {
        let frames = libc::fcntl(libc::STDOUT_FILENO, libc::F_DUPFD_CLOEXEC, 3);
        if frames < 0 {
            return Err(std::io::Error::last_os_error());
        }
        if libc::dup2(libc::STDERR_FILENO, libc::STDOUT_FILENO) < 0 {
            let e = std::io::Error::last_os_error();
            libc::close(frames);
            return Err(e);
        }
        Ok(std::fs::File::from_raw_fd(frames))
    }
}

/// Where the sidecar writes its frames: the descriptor
/// [`take_frame_channel`] took.
pub type FrameOut = std::fs::File;

/// Returns true when the error indicates the peer closed the pipe
/// without sending a partial frame. Used by I/O loops to distinguish
/// "clean exit" from "transport-level failure".
pub fn is_eof(e: &std::io::Error) -> bool {
    matches!(
        e.kind(),
        std::io::ErrorKind::UnexpectedEof | std::io::ErrorKind::BrokenPipe
    )
}

// ---------------------------------------------------------------------------
// In-process sidecar runtime
// ---------------------------------------------------------------------------
//
// Compiled into the runtime-server *sidecar* binary — the worker that statically
// links the user's crate and runs N independent author runtimes
// (one per dev-host session) on dedicated threads. The generated sidecar
// wrapper is a one-liner —
// `fn main() { run_newcore(my_crate::app, my_crate::register_scene_extensions) }` —
// so changes to the `SidecarIn`/`SidecarOut` shape stop at this crate's
// boundary instead of breaking projects whose generated wrapper predates them.

// `mod runtime` itself is `runtime-server`-gated (the recorder-only
// consumer — mock-backend's harness — uses `newcore::SceneSession`
// directly and never links the sidecar loop).
#[cfg(feature = "runtime-server")]
pub use runtime::run_newcore;

#[cfg(feature = "runtime-server")]
mod runtime {
    use super::{is_eof, read_frame, write_frame, FrameOut, SidecarIn, SidecarOut};
    // Screenshot-request correlation helpers live in the parent module
    // (process-global state shared with the stdin reader). `fulfill` is
    // used unconditionally by the `ScreenshotResult` arm; the capture +
    // encode helpers only exist under the `screenshot` feature.
    use super::fulfill_shot_request;
    // Device-frame request correlation + session-sink registration also
    // live in the parent module (process-global state shared with the
    // stdin reader): the `DeviceFrameResult` arm fulfills a blocked
    // `device_frame` verb, and `run_session_thread_newcore` records the sink so
    // `device_frame_over_wire` can reach the client. Both are
    // unconditional in this module (not screenshot-gated).
    use super::{fulfill_frame_request, set_session_sink};
    #[cfg(feature = "screenshot")]
    use super::{capture_via_client, screenshot_json};
    use crate::WireRecordingBackend;

    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::io::{stdin, BufReader, Write};
    use std::rc::Rc;
    use std::sync::mpsc;
    use std::sync::{Arc, Mutex};
    use std::thread::JoinHandle;

    /// Per-session control message dispatched from the sidecar's
    /// main thread into the session's owned thread. Each thread
    /// blocks on `recv()`; the main thread routes by session id.
    enum SessionMsg {
        /// Forward an app→dev event into this session's recorder.
        Event(wire::AppToDev),
        /// Hot-patch has been applied process-wide. Tear down this
        /// session's `Owner`, reset its scene log, and re-render to
        /// pick up patched component bodies.
        Rerender,
        /// Apply an overlay patch to this session's mounted scene. See
        /// [`SidecarIn::OverlayPatch`].
        OverlayPatch(String),
        /// Graceful shutdown — the host has closed the session. The
        /// thread drops its `Owner` (firing any teardown effects)
        /// and exits.
        Shutdown,
    }

    /// Decode an overlay patch and apply it to a session's mounted
    /// scene.
    ///
    /// Both halves: staged so every future build of the site carries the
    /// edit (a state-driven rebuild must not revert it), and applied
    /// live to what is mounted. `SceneSession::apply_overlay_patch` does
    /// both; this is the decode and the reporting around it.
    ///
    /// Nothing here panics. A malformed patch is a dev-loop event, and
    /// the app it would take down is the one the author is looking at.
    #[cfg(feature = "ui-overlay")]
    fn apply_overlay_patch_json(
        scene_session: &RefCell<Option<crate::newcore::SceneSession>>,
        patch_json: &str,
    ) {
        let patch: wire::WireOverlayPatch = match serde_json::from_str(patch_json) {
            Ok(p) => p,
            Err(e) => {
                eprintln!("[runtime-server-app] bad overlay patch: {e}");
                return;
            }
        };
        let edits = patch.to_edits();
        let mut slot = scene_session.borrow_mut();
        let Some(session) = slot.as_mut() else {
            eprintln!("[runtime-server-app] overlay patch with no mounted scene; dropping");
            return;
        };
        let outcome = session.apply_overlay_patch(patch.site, &edits);
        let reporter = dev_events::global();
        reporter.log(
            "runtime-server-app",
            format!(
                "overlay patch: {} applied, {} waiting for the next render",
                outcome.applied, outcome.refused
            ),
        );
        // The same fact a page acks in `--local` mode: the save landed.
        reporter.emit(dev_events::DevEvent::PageAck {
            target: crate::EVENTS_TARGET.into(),
            ack: dev_events::PageAck::Overlay {
                applied: Some(outcome.applied as u64),
                refused: Some(outcome.refused as u64),
            },
        });
    }

    /// Without the feature there is no applier compiled in, and no tags
    /// to address either — a patch cannot be honoured, so it is
    /// reported and dropped rather than silently ignored.
    #[cfg(not(feature = "ui-overlay"))]
    fn apply_overlay_patch_json(
        _scene_session: &RefCell<Option<crate::newcore::SceneSession>>,
        _patch_json: &str,
    ) {
        eprintln!(
            "[runtime-server-app] overlay patch ignored: this sidecar was built without \
             `ui-overlay`, so its `ui!` sites carry no tags to address"
        );
    }

    struct SessionHandle {
        tx: mpsc::Sender<SessionMsg>,
        join: JoinHandle<()>,
    }

    /// Entry point for the runtime-server sidecar process.
    ///
    /// Blocks until the host closes the stdin pipe (typically when the
    /// host process exits or SIGKILLs the sidecar). Spawns and joins
    /// one author-runtime thread per `SidecarIn::CreateSession` frame.
    /// Each session mounts the user's scene tree through
    /// [`crate::newcore::SceneSession`] (per-session `World` +
    /// `runtime_vocabulary::register_builtins` + `realize`).
    ///
    /// `app` is the user crate's root constructor — passed as a function
    /// pointer so it is `Send + Sync + Copy + 'static` without any
    /// user-side adaptation.
    ///
    /// `register` is the scene-registry seam: the app's one hook,
    /// `register_scene_extensions`, instantiated at the recorder's
    /// registry by the fn-pointer coercion. The generated sidecar wrapper
    /// passes a legacy `register_scene_extensions_recorder` instead while
    /// an app still exports one.
    ///
    /// Hot-patch note: the sidecar wrapper is built with
    /// `runtime-core/hot-reload`, so every `#[component]` in the graph
    /// dispatches through the subsecond jump table and an `ApplyPatch`
    /// frame really does rebind the patched bodies. Each live session
    /// is then told to re-run (`SessionMsg::Rerender`).
    pub fn run_newcore(
        app: fn() -> crate::newcore::SceneElement,
        register: fn(&mut crate::newcore::SceneRegistry),
    ) -> std::io::Result<()> {
        // `app` is a fn POINTER, so its runtime address is exactly the
        // key a jump-table entry for the root would use — report it on
        // `Hello` so the host can pair the symbol. See
        // `SidecarOut::Hello::app_reference`.
        let app_reference = app as *const () as u64;
        run_loop(app_reference, move |session, rx, out, facts| {
            run_session_thread_newcore(session, rx, out, app, register, facts)
        })
    }

    /// The host-IPC loop behind [`run_newcore`]: crash handler, scheduler
    /// install, ASLR hello, session routing, patch fan-out, screenshot /
    /// device-frame correlation. The session-thread body arrives as a
    /// closure.
    fn run_loop<F>(app_reference: u64, session_body: F) -> std::io::Result<()>
    where
        F: Fn(
                String,
                mpsc::Receiver<SessionMsg>,
                Arc<Mutex<FrameOut>>,
                crate::SessionFacts,
            ) + Send
            + Sync
            + Clone
            + 'static,
    {
        // The frame pipe leaves fd 1 before anything can print into it.
        let frames = super::take_frame_channel()?;

        // Save-path facts (a patch applied, and how much) are events for
        // the `idealyst dev` session two processes up; stderr is inherited
        // through the host, whose pipe the CLI reads.
        dev_events::install_global(dev_events::child::reporter_from_env());
        // Install a SIGSEGV/SIGBUS handler so silent dylib-call
        // crashes (from a hot-patched function jumping to a bad
        // address) print the faulting address before the process
        // dies. Without this the runtime-server log just stops mid-flow and
        // the user can't tell what blew up.
        crate::crash_handler::install();

        // The sidecar's process-wide boot installs: the
        // `runtime_shared::scheduling::Scheduler` impl AND the monotonic
        // clock. Both are required for animation, and each one missing
        // produces the same silent symptom — raf-driven math that never
        // moves:
        //
        //   * no scheduler → `raf_loop` returns an inert handle, so the
        //     closure never runs at all;
        //   * no clock → `now_micros()` reads 0 forever, so the closure
        //     runs but every tick resolves against t=0 and re-emits an
        //     identical value. The wire still floods with SetAnimated*
        //     commands while the screen sits frozen and tweens stay
        //     pinned at their start value (welcome's planets never fade
        //     in past opacity 0; its sun never pulses).
        //
        // Kept as one call so the pair cannot drift apart —
        // `scheduler::install_boot` is what the regression test pins.
        // Process-global; session threads stash their own closures in
        // thread-locals.
        crate::scheduler::install_boot();

        // Report our `main` runtime address before anything else. The
        // host uses this to compute the ASLR slide for the symbol-
        // table diff in hot-patch builds. Doing it first keeps the
        // host's hot-patch builder usable from the very first
        // file-change event.
        let main_addr: u64 = unsafe {
            libc::dlsym(libc::RTLD_DEFAULT, b"main\0".as_ptr() as *const _) as u64
        };

        // The frame channel is shared across all session threads. A
        // `Mutex` is the simplest way to serialize length-prefixed
        // JSON frames without a dedicated writer thread — frame
        // writes are infrequent (per-event or per-tick) so contention
        // is minimal.
        let out = Arc::new(Mutex::new(frames));

        {
            let mut o = out.lock().expect("frame channel lock");
            write_frame(
                &mut *o,
                &SidecarOut::Hello {
                    aslr_reference: main_addr,
                    app_reference,
                },
            )?;
            let _ = o.flush();
        }

        let mut sessions: HashMap<String, SessionHandle> = HashMap::new();

        let mut input = BufReader::new(stdin());
        loop {
            let msg: SidecarIn = match read_frame(&mut input) {
                Ok(f) => f,
                Err(e) if is_eof(&e) => {
                    eprintln!("[runtime-server-app] host pipe closed; exiting");
                    break;
                }
                Err(e) => {
                    eprintln!("[runtime-server-app] frame read error: {e} — exiting");
                    return Err(e);
                }
            };

            match msg {
                SidecarIn::CreateSession {
                    session,
                    viewport,
                    initial_url,
                    platform,
                    native_style_states,
                } => {
                    let facts =
                        crate::SessionFacts { viewport, initial_url, platform, native_style_states };
                    if sessions.contains_key(&session) {
                        eprintln!(
                            "[runtime-server-app] CreateSession({session}): already exists; ignoring"
                        );
                        continue;
                    }
                    let (tx, rx) = mpsc::channel::<SessionMsg>();
                    let out_clone = out.clone();
                    let session_for_thread = session.clone();
                    // 16 MB stack. The default 2 MB is too small for
                    // hot-patched welcome: the patched component bodies
                    // include large compiler-generated stack frames
                    // (welcome's `vignette` alone allocates ~38 KB),
                    // and `mount` → `app()` → component-via-subsecond-
                    // dispatch chains nest deep enough that the
                    // default stack overflows on the first re-render
                    // after a patch lands. Symptom is a SIGBUS at
                    // the *first instruction* of a small leaf
                    // function (typically `Cloned::next_unchecked`'s
                    // `stp x29, x30, [sp, #-0x10]!`) with sp pointing
                    // outside the mapped stack region — classic
                    // stack-overflow signature on macOS aarch64.
                    let body = session_body.clone();
                    let join = std::thread::Builder::new()
                        .name(format!("aas-session-{session}"))
                        .stack_size(16 * 1024 * 1024)
                        .spawn(move || {
                            body(session_for_thread, rx, out_clone, facts);
                        })
                        .expect("spawn session thread");
                    sessions.insert(session.clone(), SessionHandle { tx, join });
                    let mut o = out.lock().expect("frame channel lock");
                    write_frame(
                        &mut *o,
                        &SidecarOut::SessionReady {
                            session: session.clone(),
                        },
                    )?;
                    let _ = o.flush();
                }
                SidecarIn::CloseSession { session } => {
                    let Some(handle) = sessions.remove(&session) else {
                        eprintln!("[runtime-server-app] CloseSession({session}): no such session");
                        continue;
                    };
                    let _ = handle.tx.send(SessionMsg::Shutdown);
                    drop(handle.tx);
                    if let Err(e) = handle.join.join() {
                        eprintln!("[runtime-server-app] session thread panicked: {:?}", e);
                    }
                    let mut o = out.lock().expect("frame channel lock");
                    write_frame(&mut *o, &SidecarOut::SessionEnded { session })?;
                    let _ = o.flush();
                }
                SidecarIn::Event { session, event } => {
                    let Some(handle) = sessions.get(&session) else {
                        eprintln!(
                            "[runtime-server-app] Event for unknown session {session:?}; dropping"
                        );
                        continue;
                    };
                    if handle.tx.send(SessionMsg::Event(event)).is_err() {
                        eprintln!(
                            "[runtime-server-app] session {session:?} channel closed; pruning"
                        );
                        sessions.remove(&session);
                    }
                }
                SidecarIn::OverlayPatch { patch_json } => {
                    // Every live session: the patch is a property of the
                    // SOURCE, so every session built from that source
                    // wants it. A session whose channel has closed is
                    // pruned on the next pass, same as an Event.
                    for (session, handle) in sessions.iter() {
                        if handle
                            .tx
                            .send(SessionMsg::OverlayPatch(patch_json.clone()))
                            .is_err()
                        {
                            eprintln!(
                                "[runtime-server-app] session {session:?} channel closed; \
                                 overlay patch dropped"
                            );
                        }
                    }
                }
                SidecarIn::ApplyPatch { table_json } => {
                    match serde_json::from_str::<subsecond_types::JumpTable>(&table_json) {
                        Ok(table) => {
                            let entries = table.map.len();
                            eprintln!(
                                "[runtime-server-app] applying patch ({entries} jump-table entries)",
                            );
                            match unsafe { dev_hot::apply_patch(table) } {
                                Ok(()) => {
                                    if sessions.is_empty() {
                                        // No clients connected → the patch is loaded
                                        // into the sidecar's address space but no
                                        // session thread will exercise the new code.
                                        // Visible symptom: the user's browser tab
                                        // (if any) keeps showing the OLD code's
                                        // output because there's nothing to drive a
                                        // re-render. Most common cause: the browser
                                        // tab is from a previous `idealyst dev --aas`
                                        // and never reconnected to this sidecar —
                                        // refreshing it should mint a new session
                                        // and pick up the patch immediately.
                                        eprintln!(
                                            "[runtime-server-app] patch applied but NO CLIENTS connected — \
                                             refresh your browser tab (Cmd+Shift+R) to mint a \
                                             new session and see the patched code"
                                        );
                                    } else {
                                        eprintln!(
                                            "[runtime-server-app] patch applied; notifying {} session(s) to re-render",
                                            sessions.len(),
                                        );
                                    }
                                    dev_events::global().emit(dev_events::DevEvent::PageAck {
                                        target: crate::EVENTS_TARGET.into(),
                                        ack: dev_events::PageAck::HotPatch {
                                            redirected: Some(entries as u64),
                                            carried: None,
                                        },
                                    });
                                    for (id, handle) in &sessions {
                                        if handle.tx.send(SessionMsg::Rerender).is_err() {
                                            eprintln!(
                                                "[runtime-server-app] session {id} unreachable during rerender fan-out"
                                            );
                                        }
                                    }
                                }
                                Err(e) => {
                                    eprintln!("[runtime-server-app] apply_patch failed: {e:?}");
                                }
                            }
                        }
                        Err(e) => {
                            eprintln!("[runtime-server-app] failed to parse JumpTable JSON: {e}");
                        }
                    }
                }
                SidecarIn::ScreenshotResult {
                    request_id,
                    png,
                    width,
                    height,
                    error,
                } => {
                    // Fulfilled HERE on the stdin-reader thread — NOT
                    // routed to the (blocked) session thread — so the
                    // `screenshot` verb waiting on `request_id` wakes
                    // without deadlocking.
                    let result = match (png, error) {
                        (Some(bytes), _) => Ok((bytes, width, height)),
                        (None, Some(e)) => Err(e),
                        (None, None) => Err("client returned neither PNG nor error".to_string()),
                    };
                    fulfill_shot_request(request_id, result);
                }
                SidecarIn::DeviceFrameResult {
                    request_id,
                    x,
                    y,
                    width,
                    height,
                    found,
                    error,
                } => {
                    // Fulfilled on the stdin-reader thread (the session
                    // thread is blocked in `device_frame_over_wire`). A
                    // `found` rect resolves to `Some`; anything else (not
                    // laid out, unknown node, error) collapses to `None`.
                    if let Some(e) = &error {
                        eprintln!("[runtime-server-app] device_frame query {request_id} failed: {e}");
                    }
                    let rect = found.then_some(
                        runtime_shared::primitives::portal::ViewportRect { x, y, width, height },
                    );
                    fulfill_frame_request(request_id, rect);
                }
            }
        }

        // Best-effort shutdown of any sessions still running when the
        // host closes its pipe.
        for (_, handle) in sessions.drain() {
            let _ = handle.tx.send(SessionMsg::Shutdown);
            drop(handle.tx);
            let _ = handle.join.join();
        }

        Ok(())
    }

    /// Push a viewport size into the reactive graph AND the shared
    /// slot the next mount seeds from.
    ///
    /// Two destinations because they answer different questions:
    /// `set_viewport_size` is what a fresh `ViewportCtx` seeds from (so
    /// a hot-patch re-mount classifies the right breakpoint), and
    /// `viewport_ctx().set` is what wakes the CURRENT world's
    /// subscribers. Staged through the signal handle, so it is safe to
    /// call from the session thread's dispatch.
    fn publish_viewport(width: f32, height: f32) {
        let size = runtime_shared::ViewportSize::new(width, height);
        runtime_shared::set_viewport_size(size);
        runtime_vocabulary::viewport::viewport_ctx().set(size);
    }

    /// The client's display scale into this session's thread-local and
    /// world viewport ctx, as [`publish_viewport`] does for the size. The
    /// image source picker reads it (`runtime_vocabulary::viewport`,
    /// "Display scale"). Nonsense values are ignored by both writes.
    fn publish_display_scale(scale: f32) {
        runtime_shared::set_display_scale(scale);
        runtime_vocabulary::viewport::viewport_ctx().set_scale(scale);
    }

    /// Session worker. Owns a `WireRecordingBackend` plus a
    /// [`crate::newcore::SceneSession`] (per-session `World` + realized
    /// scene).
    ///
    /// - **Mount**: `SceneSession::mount` (world + `register_builtins`
    ///   + `realize` + `finish` + first flush), wrapped in
    ///   `dev_hot::with_retry` — subsecond's catch-unwind boundary for a
    ///   stale `HotFnPanic` raised by a nested dispatch. (Subsecond 0.7
    ///   never raises one, so the wrapper is a direct call today. It is
    ///   here because the mount is the OUTERMOST frame that runs user
    ///   component bodies — if a future subsecond reinstates the panic,
    ///   this is the frame that has to catch it, and without it a stale
    ///   call unwinds through the session thread and the UI silently
    ///   freezes.)
    /// - **Event commit**: world signals have no ambient flush driver
    ///   on this thread, so every dispatched message is followed by
    ///   `session.flush()` BEFORE the command drain — that's what
    ///   makes an event's effects emit their wire deltas into this
    ///   drain instead of the next one.
    /// - **Rerender**: drop the session (cleanups fire against the
    ///   live world), reset the recorder log/scene, remount fresh —
    ///   IN PROCESS. This is what turns an applied jump table into
    ///   pixels: a patched body only runs the next time the component
    ///   is built, and nothing re-builds a mounted tree on its own.
    ///   No rebuild, no relink, no respawn, no client reconnect: the
    ///   WebSocket and the session id both survive, and the client sees
    ///   the new tree as ordinary wire commands. Signal values carry
    ///   across via `runtime_world::hot_state` (harvest → seed). Realize
    ///   doesn't set ambient identities, so remounts mint fresh node ids
    ///   and clients rebuild from the epoch-bumped snapshot (see the
    ///   `crate::newcore` module docs).
    fn run_session_thread_newcore(
        session: String,
        rx: mpsc::Receiver<SessionMsg>,
        out: Arc<Mutex<FrameOut>>,
        app: fn() -> crate::newcore::SceneElement,
        register: fn(&mut crate::newcore::SceneRegistry),
        facts: crate::SessionFacts,
    ) {
        let crate::SessionFacts {
            viewport: initial_viewport,
            initial_url,
            platform,
            native_style_states,
        } = facts;
        // Thread-level installs: IPC sink for
        // device-frame round-trips, the Tokio-backed async executor,
        // and the session viewport (read by `RecordingViewOps::frame`).
        set_session_sink(out.clone(), session.clone());
        // Before ANY mount: this session thread paints for `platform`,
        // and author code reads that during the first build.
        crate::set_session_platform(crate::platform_from_wire(platform));
        // Same: the style engine asks `handles_states_natively` per node
        // as it attaches styles, from the first build on.
        crate::set_session_native_style_states(native_style_states);
        let recorder = WireRecordingBackend::new();
        crate::async_executor::install();
        if let Some(v) = initial_viewport {
            crate::set_session_viewport(v.width, v.height);
        }

        // `with_retry` is subsecond's catch-unwind boundary; see this
        // fn's doc comment for why the mount walk is the frame that
        // owns it.
        // The app ROOT goes through the jump table too, not just the
        // `#[component]`s below it. `app` is a fn pointer, so
        // `dev_hot::call` takes subsecond's fn-POINTER path and looks
        // its runtime address up in the table — the entry the host
        // builds from the address this sidecar reported on `Hello`.
        // Without this hop, an app whose tree lives directly in
        // `app()` would patch nothing.
        let mount = || {
            // The URL this client connected on, parked where the
            // navigator handlers look for it.
            //
            // `resolve_initial` consults, in order: this slot, the
            // host's live `UrlSyncService`, then the author's configured
            // initial route. Running natively the sidecar has NO live
            // URL — `window.location` is a browser thing and nothing
            // installs a `UrlSyncService` here — so without this every
            // navigator opens on its configured route and a deep link
            // renders the home screen while the address bar still says
            // where the user actually went.
            //
            // The slot is a THREAD-LOCAL and the sidecar runs one
            // thread per session, so two tabs on two deep links cannot
            // see each other's. Re-applied on every mount, not just the
            // first: a hot-patch re-run that skipped it would drop the
            // session back to the configured route, turning every save
            // into a navigation.
            runtime_shared::primitives::navigator::set_initial_path(initial_url.clone());
            // Open the kernel's build window for the duration of the
            // mount walk. Everything `signal()`-shaped created inside it
            // is recorded by position, which is what a later patch's
            // `harvest` reads. Closed immediately after: creations from
            // event handlers and from reactive regions that mount later
            // are deliberately not preserved (see
            // `runtime_world::hot_state`).
            #[cfg(feature = "hot-reload")]
            runtime_world::hot_state::arm();
            let session = dev_hot::with_retry(|| {
                crate::newcore::SceneSession::mount(
                    &recorder,
                    |r| register(r),
                    || dev_hot::call(app, ()),
                )
            });
            #[cfg(feature = "hot-reload")]
            runtime_world::hot_state::disarm();
            session
        };
        // `Rc<RefCell<Option<...>>>` (not a plain local) so the Robot
        // driver-env closures installed below can reach the CURRENT
        // session across Rerender remounts.
        let scene_session: Rc<RefCell<Option<crate::newcore::SceneSession>>> =
            Rc::new(RefCell::new(None));
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(mount)) {
            Ok(s) => *scene_session.borrow_mut() = Some(s),
            Err(e) => {
                let msg = panic_payload_to_string(&e);
                eprintln!("[runtime-server-app] {session}: PANIC during scene mount: {msg}");
                return;
            }
        };

        // -------------------------------------------------------------
        // Robot bridge + MCP catalog for the scene session: the scene
        // mount neither starts the bridge nor fills its registry, so the
        // session thread wires them explicitly — driver env + verb router
        // (see `newcore::install_robot_env`), then the bridge TRANSPORT:
        // relay dial-out when the dev tooling injected
        // `IDEALYST_ROBOT_RELAY_URL`, else a self-hosted TCP listener +
        // `~/.idealyst/apps` registration. The poll timer rides the
        // sidecar scheduler, driven by client `RequestFrame`s like every
        // other scheduled task.
        {
            crate::newcore::install_robot_env(&scene_session);
            if let Some(url) = runtime_shared::robot::bridge::relay_url_from_env() {
                runtime_shared::robot::bridge::start_relay_client(url);
            } else {
                runtime_shared::robot::bridge::start_auto_polling(
                    runtime_shared::robot::bridge::DEFAULT_PORT,
                );
            }
        }

        // Headless `screenshot` Robot verb, rendered from the recorder's
        // scene snapshot.
        #[cfg(feature = "screenshot")]
        {
            let snap_recorder = recorder.clone();
            let size = initial_viewport
                .map(|v| (v.width.round() as u32, v.height.round() as u32))
                .unwrap_or((393, 800));
            let out_for_shot = out.clone();
            let session_for_shot = session.clone();
            runtime_shared::robot::bridge::register_command("screenshot", move |args| {
                let source = args.get("source").and_then(|v| v.as_str()).unwrap_or("auto");
                if source == "client" || source == "auto" {
                    match capture_via_client(&out_for_shot, &session_for_shot) {
                        Ok((png, w, h)) => return screenshot_json(&png, w, h),
                        Err(e) => {
                            if source == "client" {
                                return Err(format!("real-client capture failed: {e}"));
                            }
                            eprintln!(
                                "[runtime-server-app] screenshot: client capture unavailable \
                                 ({e}); falling back to wgpu replay"
                            );
                        }
                    }
                }
                let w = args.get("width").and_then(|v| v.as_u64()).unwrap_or(size.0 as u64) as u32;
                let h = args.get("height").and_then(|v| v.as_u64()).unwrap_or(size.1 as u64) as u32;
                let commands = snap_recorder.snapshot();
                let png = headless_screenshot::screenshot_commands(w, h, commands)?;
                screenshot_json(&png, w, h)
            });
        }

        let mut cursor = recorder.command_count();
        let initial = recorder.snapshot();
        if !initial.is_empty() {
            if let Ok(mut o) = out.lock() {
                let _ = write_frame(
                    &mut *o,
                    &SidecarOut::Commands { session: session.clone(), cmds: initial },
                );
                let _ = o.flush();
            }
        }

        while let Ok(msg) = rx.recv() {
            match msg {
                SessionMsg::Event(app_to_dev) => {
                    dispatch_app_to_dev(&recorder, app_to_dev);
                    // Commit: run the effects the dispatched event's
                    // signal writes scheduled, so their wire deltas are
                    // in the drain below.
                    if let Some(s) = scene_session.borrow().as_ref() {
                        s.flush();
                    }
                }
                SessionMsg::OverlayPatch(patch_json) => {
                    apply_overlay_patch_json(&scene_session, &patch_json);
                }
                SessionMsg::Rerender => {
                    // A jump table was applied; the patched bodies are
                    // live but nothing has called them. Re-realize this
                    // session's tree against the current process image:
                    // fresh scene, fresh snapshot, same socket and same
                    // session id.
                    //
                    // Harvest FIRST, then drop. The values are moved out
                    // of the dying world's arena, so the order is not a
                    // preference: after the drop there is nothing left
                    // to take. `seed` then hands each one to the
                    // matching `signal()` call in the run below, so a
                    // counter, a text field or a navigator's position
                    // comes back where the author left it.
                    #[cfg(feature = "hot-reload")]
                    let carried = {
                        let state = runtime_world::hot_state::harvest();
                        eprintln!(
                            "[runtime-server-app] {session}: carrying {} signal value(s) \
                             across the patch",
                            state.len(),
                        );
                        state
                    };
                    let drop_result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(
                        || drop(scene_session.borrow_mut().take()),
                    ));
                    if let Err(e) = drop_result {
                        let msg = panic_payload_to_string(&e);
                        eprintln!(
                            "[runtime-server-app] {session}: PANIC during scene-session drop: {msg}"
                        );
                        return;
                    }
                    recorder.reset_log_and_scene();
                    #[cfg(feature = "hot-reload")]
                    runtime_world::hot_state::seed(carried);
                    // Staged overlay edits describe the pre-patch source;
                    // re-applied by `tag` they would override the patch.
                    // See `overlay::unstage_all`.
                    #[cfg(feature = "ui-overlay")]
                    runtime_vocabulary::overlay::unstage_all();
                    let remount =
                        std::panic::catch_unwind(std::panic::AssertUnwindSafe(mount));
                    match remount {
                        Ok(s) => *scene_session.borrow_mut() = Some(s),
                        Err(e) => {
                            let msg = panic_payload_to_string(&e);
                            eprintln!(
                                "[runtime-server-app] {session}: PANIC during scene remount: {msg}"
                            );
                            return;
                        }
                    };
                    cursor = 0;
                    if let Ok(mut o) = out.lock() {
                        let _ = write_frame(
                            &mut *o,
                            &SidecarOut::SessionReset { session: session.clone() },
                        );
                        let _ = o.flush();
                    }
                }
                SessionMsg::Shutdown => {
                    eprintln!("[runtime-server-app] session {session} shutting down");
                    runtime_shared::robot::bridge::clear_verb_router();
                    runtime_vocabulary::robot::clear_driver_env();
                    drop(scene_session.borrow_mut().take());
                    return;
                }
            }

            let count_now = recorder.command_count();
            if count_now > cursor {
                let new_cmds = recorder.commands_since(cursor);
                cursor = count_now;
                if let Ok(mut o) = out.lock() {
                    let _ = write_frame(
                        &mut *o,
                        &SidecarOut::Commands { session: session.clone(), cmds: new_cmds },
                    );
                    let _ = o.flush();
                }
            }
        }
        runtime_shared::robot::bridge::clear_verb_router();
        runtime_vocabulary::robot::clear_driver_env();
        drop(scene_session.borrow_mut().take());
    }

    /// Mirror of the legacy `handle_app_msg` in
    /// `dev-server::transport`. The split moves this logic into the
    /// sidecar because the recorder here is the one with registered
    /// handler closures — the host's recorder is purely a transport
    /// mirror.
    /// Extract a printable message from a `catch_unwind` payload.
    /// Most Rust panics carry a `&'static str` or `String`; anything
    /// else gets a generic placeholder.
    fn panic_payload_to_string(e: &Box<dyn std::any::Any + Send>) -> String {
        if let Some(s) = e.downcast_ref::<&'static str>() {
            (*s).to_string()
        } else if let Some(s) = e.downcast_ref::<String>() {
            s.clone()
        } else {
            "<non-string panic payload>".to_string()
        }
    }

    fn dispatch_app_to_dev(recorder: &WireRecordingBackend, msg: wire::AppToDev) {
        use wire::AppToDev::*;
        match msg {
            Hello { viewport, display_scale, .. } => {
                if let Some(scale) = display_scale {
                    publish_display_scale(scale);
                }
                // Capture the client's initial viewport so the first
                // raf tick's planet-orbit math sees the right size.
                // Without this, welcome's `page_ref.with(|h| h.frame())`
                // returns None and the orbits anchor at the
                // hardcoded 393×800 fallback.
                if let Some(v) = viewport {
                    crate::set_session_viewport(v.width, v.height);
                    publish_viewport(v.width, v.height);
                }
            }
            ViewportChanged { width, height, display_scale } => {
                // The client's scale, for picking `srcset` candidates on
                // its behalf (a native client doesn't pick itself).
                if let Some(scale) = display_scale {
                    publish_display_scale(scale);
                }
                crate::set_session_viewport(width, height);
                // …and into the REACTIVE graph, so a resize re-fires
                // breakpoint-dependent author code. Without this the
                // app kept whatever breakpoint it mounted at forever,
                // where the same app on web reflows.
                publish_viewport(width, height);
            }
            KeyboardChanged { height, duration_ms, easing } => {
                // The client already laid out against the keyboard; this
                // feeds author `keyboard_inset()` on the session's world
                // (committed by the post-dispatch flush, like a resize).
                runtime_vocabulary::keyboard::push(super::keyboard_inset_from_wire(
                    height,
                    duration_ms,
                    easing,
                ));
            }
            FontMetrics { id, metrics } => {
                // The client's answer to a `QueryFontMetrics`: into the
                // session's `font_metrics` signals (committed by the
                // post-dispatch flush, like `KeyboardChanged`).
                recorder.dispatch_font_metrics(id, metrics);
            }
            UserActivity { .. } => {
                // The device already throttled; tick the session's
                // `user_activity()` once per relayed message (committed by
                // the post-dispatch flush, like `KeyboardChanged`).
                runtime_shared::user_activity::report_relayed();
            }
            Event { handler, args } => {
                let _ = recorder.dispatch_event(handler, args);
            }
            StateChanged { node, bit, on } => {
                let _ = recorder.dispatch_state(node, bit, on);
            }
            ColorSchemeChanged { scheme: _ } => {}
            ScreenReleased { scope } => {
                recorder.handle_screen_released(scope.0);
            }
            NavigatorDepthChanged { .. } => {}
            ScrollViewScrolled { node, x, y } => {
                recorder.dispatch_scroll(node, x, y);
            }
            LaidOut { pass, frames } => {
                recorder.dispatch_laid_out(pass, frames);
            }
            msg @ (VirtualizerMountItem { .. }
            | VirtualizerReleaseItem { .. }
            | VirtualizerMeasuredSize { .. }
            | VirtualizerScrolled { .. }
            | VirtualizerStartReached { .. }
            | VirtualizerAtEnd { .. }) => {
                recorder.dispatch_virtualizer(&msg);
            }
            RequestFrame { dt_ms } => {
                // Client-driven animation tick. Convert ms → Duration
                // and ask the recorder to advance its thread-local
                // animation clock. Any registered `AnimatedValue`
                // tick closures fire and produce `SetAnimated*`
                // commands on the recorder, which flush back to the
                // client via the session's normal command-drain at
                // the end of this iteration.
                //
                // Wrap in `catch_unwind` because a patched raf closure
                // (welcome's `coordinator::use_welcome` is the canonical
                // example) can carry a stale `HotFnPanic` from a child
                // `subsecond::call` against a pre-patch symbol. Without
                // the catch, the panic unwinds the whole session
                // thread, channel closes, host can't recover the
                // session — see subsecond's docs: "stale call sites
                // emit a safe panic that is automatically caught and
                // retried by the next call instance up the callstack."
                // We're that "next call up" here.
                let dt = std::time::Duration::from_millis(dt_ms as u64);
                if let Err(e) = std::panic::catch_unwind(
                    std::panic::AssertUnwindSafe(|| {
                        dev_hot::with_retry(|| recorder.tick_animations(dt))
                    }),
                ) {
                    let msg = panic_payload_to_string(&e);
                    eprintln!(
                        "[runtime-server-app] tick_animations panicked: {msg} — likely a stale \
                         hot-patch call site that didn't get caught by the inner \
                         `with_retry`; will retry on next RequestFrame"
                    );
                }
            }
            Error { message } => {
                eprintln!("[runtime-server-app] client reported error: {message}");
            }
            // Correlation data, not a session event — the host forwards
            // it as a dedicated `SidecarIn::ScreenshotResult` and never
            // routes it here. Present only for match exhaustiveness.
            ScreenshotResult { .. } => {}
            // Likewise: `device_frame` replies are fulfilled on the
            // reader thread, never routed to the (blocked) session thread.
            DeviceFrameResult { .. } => {}
            // `AppToDev` is `#[non_exhaustive]`: a message newer than this
            // server has nothing to act on.
            _ => {}
        }
    }
}

/// Rebuild the author-facing keyboard inset from an
/// `AppToDev::KeyboardChanged` (curve as cubic-bezier control points).
pub(crate) fn keyboard_inset_from_wire(
    height: f32,
    duration_ms: u32,
    [x1, y1, x2, y2]: [f32; 4],
) -> runtime_shared::KeyboardInset {
    runtime_shared::KeyboardInset::new(
        height,
        runtime_shared::Transition::new(
            duration_ms,
            runtime_shared::Easing::CubicBezier(x1, y1, x2, y2),
        ),
    )
}

#[cfg(test)]
mod keyboard_relay_tests {
    use super::*;

    /// Regression: under runtime-server dev, author code runs HERE, not on
    /// the device. The device lays out against the keyboard locally, but
    /// unless the inset crosses the wire, author `keyboard_inset()` stays
    /// `HIDDEN` forever (it worked under `--local` only). The message must
    /// survive the JSON codec and land in the session's keyboard ctx with
    /// the device's height and timing.
    #[test]
    fn regression_keyboard_inset_reaches_sidecar_author_code() {
        std::thread::spawn(|| {
            let msg = wire::AppToDev::KeyboardChanged {
                height: 335.0,
                duration_ms: 383,
                easing: runtime_shared::keyboard::IOS_KEYBOARD_EASING.control_points(),
            };
            let json = serde_json::to_vec(&msg).unwrap();
            let back: wire::AppToDev = serde_json::from_slice(&json).unwrap();
            let wire::AppToDev::KeyboardChanged { height, duration_ms, easing } = back else {
                panic!("wrong message after round trip: {back:?}");
            };

            let world = runtime_world::World::new();
            let kb = world.enter(runtime_vocabulary::keyboard::keyboard_inset);
            runtime_vocabulary::keyboard::push(keyboard_inset_from_wire(height, duration_ms, easing));
            world.flush();
            let got = world.enter(|| kb.get());
            assert_eq!(got.height, 335.0);
            assert_eq!(got.transition.duration_ms, 383);
            assert_eq!(
                got.transition.easing.control_points(),
                runtime_shared::keyboard::IOS_KEYBOARD_EASING.control_points()
            );
        })
        .join()
        .expect("keyboard relay reaches author code");
    }
}

#[cfg(test)]
mod user_activity_relay_tests {
    use super::*;

    /// Regression: under runtime-server dev the device's activity source
    /// ticks the DEVICE substrate, but author `user_activity()` runs here.
    /// Without the relay a kiosk idle clock in the sidecar ran down while
    /// the person was touching the device. The message must survive the
    /// JSON codec and tick the session's signal once per message.
    #[test]
    fn regression_device_activity_reaches_sidecar_author_code() {
        std::thread::spawn(|| {
            runtime_shared::user_activity::reset_for_tests();
            let msg = wire::AppToDev::UserActivity { count: 41 };
            let json = serde_json::to_vec(&msg).unwrap();
            let back: wire::AppToDev = serde_json::from_slice(&json).unwrap();
            assert!(matches!(back, wire::AppToDev::UserActivity { count: 41 }), "{back:?}");

            let world = runtime_world::World::new();
            let activity = world.enter(runtime_vocabulary::user_activity::user_activity);
            runtime_shared::user_activity::report_relayed();
            world.flush();
            assert_eq!(world.enter(|| activity.get()), 1);
        })
        .join()
        .expect("activity relay reaches author code");
    }
}

#[cfg(test)]
mod session_facts_tests {
    use super::*;

    /// The sidecar runs the app NATIVELY, where `window.location` does
    /// not exist and nothing installs a `UrlSyncService` — so the URL
    /// the browser connected on is the only one it will ever see.
    /// Dropping it renders every deep link at the app's configured
    /// initial route while the address bar says where the user went.
    ///
    /// Carried on `CreateSession` rather than sent afterwards for the
    /// same reason `viewport` is: the author's navigators read it
    /// during the FIRST mount, and a value arriving later has already
    /// missed the only question it answers.
    #[test]
    fn regression_create_session_carries_the_url_the_client_connected_on() {
        let frame = SidecarIn::CreateSession {
            session: "web_00000001".into(),
            viewport: None,
            initial_url: Some("/projects/42".into()),
            platform: wire::WirePlatform::Web,
            native_style_states: true,
        };
        let json = serde_json::to_string(&frame).unwrap();
        let back: SidecarIn = serde_json::from_str(&json).unwrap();
        match back {
            SidecarIn::CreateSession { initial_url, .. } => {
                assert_eq!(initial_url.as_deref(), Some("/projects/42"));
            }
            other => panic!("wrong frame: {other:?}"),
        }
    }

    /// A sidecar built before the field existed must still decode a
    /// frame that carries it, and vice versa — the host and the sidecar
    /// are separate binaries and a dev session can outlive a rebuild of
    /// only one of them.
    #[test]
    fn a_create_session_without_a_url_still_decodes() {
        let json = r#"{"kind":"CreateSession","payload":{"session":"web_1","viewport":null}}"#;
        let back: SidecarIn = serde_json::from_str(json).unwrap();
        match back {
            SidecarIn::CreateSession { initial_url, .. } => assert!(initial_url.is_none()),
            other => panic!("wrong frame: {other:?}"),
        }
    }

    /// A respawn re-creates every live session. Replaying it on the
    /// app's configured route rather than the one the user is looking
    /// at would turn every hot-patch fallback into a navigation, so the
    /// tracker keeps both facts per session — and keeps them APART, so
    /// two tabs on two deep links cannot inherit each other's.
    #[test]
    fn the_tracker_keeps_each_sessions_url_for_the_respawn_replay() {
        let tracker = SessionTracker::new();
        tracker.insert("web_1");
        tracker.insert("web_2");
        tracker.set_initial_url("web_1", Some("/projects/42".into()));
        tracker.set_initial_url("web_2", Some("/crew".into()));
        tracker.set_viewport(
            "web_1",
            Some(wire::WireViewport { width: 800.0, height: 600.0 }),
        );

        assert_eq!(tracker.facts("web_1").initial_url.as_deref(), Some("/projects/42"));
        assert_eq!(tracker.facts("web_2").initial_url.as_deref(), Some("/crew"));
        // Setting one fact must not clear the other.
        assert!(tracker.facts("web_1").viewport.is_some());
        assert!(tracker.facts("web_2").viewport.is_none());

        let mut snap = tracker.snapshot();
        snap.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(snap.len(), 2);
        assert_eq!(snap[0].1.initial_url.as_deref(), Some("/projects/42"));
    }

    /// The app runs natively in the sidecar but PAINTS a browser, so
    /// `platform()` has to answer for the viewer's machine. Left at the
    /// trait default (`Custom("")`), every `is_apple()` / `is_mobile()`
    /// / `is_tv()` predicate answers `false` and an author's platform
    /// branch silently takes the wrong arm — and
    /// `StackRetention::PlatformDefault` resolves to `Retain` instead
    /// of the `Rebuild` the same app gets on web, which changes what a
    /// back navigation does.
    #[test]
    fn regression_a_sessions_platform_is_the_clients_not_the_sidecars() {
        use runtime_shared::host::Platform as P;
        assert_eq!(crate::platform_from_wire(wire::WirePlatform::Web), P::Web);
        assert_eq!(crate::platform_from_wire(wire::WirePlatform::Ios), P::Ios);
        assert_eq!(crate::platform_from_wire(wire::WirePlatform::Android), P::Android);
        assert_eq!(crate::platform_from_wire(wire::WirePlatform::MacOs), P::MacOs);
        // A client that predates the field, or one we do not know, is
        // still drawing something; `Web` is the answer that keeps
        // layout sane and is what every such client actually was.
        assert_eq!(crate::platform_from_wire(wire::WirePlatform::Other), P::Web);
    }

    /// Before any Hello the slot is empty, and the fallback must not be
    /// `Custom("")` — that is the value whose predicates all answer
    /// `false`.
    #[test]
    fn an_unset_session_platform_falls_back_to_web_not_to_nothing() {
        assert_eq!(crate::session_platform(), runtime_shared::host::Platform::Web);
    }

    /// The tracker carries it for the respawn replay, apart per
    /// session, like the viewport and the URL beside it.
    /// A browser session that a sidecar respawn re-creates must come back
    /// on the declarative style path, or every hover / press / focus style
    /// disappears after the first hot-patch fallback.
    #[test]
    fn create_session_carries_native_style_states_through_a_respawn() {
        let tracker = SessionTracker::new();
        tracker.set_native_style_states("web_1", true);
        assert!(tracker.facts("web_1").native_style_states);
        assert!(!tracker.facts("ios_1").native_style_states);

        let frame = SidecarIn::CreateSession {
            session: "web_1".into(),
            viewport: None,
            initial_url: None,
            platform: wire::WirePlatform::Web,
            native_style_states: true,
        };
        let back: SidecarIn =
            serde_json::from_str(&serde_json::to_string(&frame).unwrap()).unwrap();
        assert!(matches!(back, SidecarIn::CreateSession { native_style_states: true, .. }));
    }

    #[test]
    fn the_tracker_keeps_each_sessions_platform() {
        let tracker = SessionTracker::new();
        tracker.set_platform("web_1", wire::WirePlatform::Web);
        tracker.set_platform("ios_1", wire::WirePlatform::Ios);
        assert_eq!(tracker.facts("web_1").platform, wire::WirePlatform::Web);
        assert_eq!(tracker.facts("ios_1").platform, wire::WirePlatform::Ios);
    }

    /// An untracked session flattens to defaults rather than panicking:
    /// the event-forward path calls this for ids it may not have seen.
    #[test]
    fn facts_for_an_unknown_session_are_defaults() {
        let tracker = SessionTracker::new();
        assert_eq!(tracker.facts("nobody"), SessionFacts::default());
    }
}
