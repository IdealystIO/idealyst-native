//! Robot bridge **relay**.
//!
//! A browser tab can't bind a TCP listener, so a web app can't host the Robot
//! bridge the way a native app does. The relay inverts the direction: the app
//! **dials out** to the relay over a WebSocket, and the relay exposes the
//! ordinary newline-delimited-JSON **TCP bridge** that the MCP server (and the
//! arena's evaluator) already know how to discover and drive. Mechanism
//! diverges (dial vs listen), behavior converges — the MCP side is identical to
//! a native app.
//!
//! ## The universal registry
//!
//! Nothing here is web-specific. An app announces its identity on connect (a
//! `hello` frame), and the relay keeps an app table. A native app configured
//! with `IDEALYST_ROBOT_RELAY_URL` dials out the same way, speaking the same
//! WS protocol into the same registry — no second transport.
//!
//! ## Protocol
//!
//! App side (WebSocket, text frames):
//! ```text
//! app → relay   {"hello":{"platform":"web","label":"Chrome 131","nonce":"…"}}    (once, on connect)
//! relay → app   {"id":7,"cmd":"find_element","args":{…}}                          (a forwarded request)
//! app → relay   {"id":7,"ok":{…}}  |  {"id":7,"err":"…"}                          (its response)
//! app → relay   {"event":"changed","rev":42}                                      (a push, when subscribed)
//! app → relay   {"event":"visibility","visible":false}                            (a push, when it changes)
//! ```
//!
//! `hello` fields are all optional: `platform` (`web`, `macos`, `ios`, …),
//! `label` (what tells two apps of one platform apart — a browser's name and
//! version), `nonce` (a web page's pairing token, see [`cdp`]), and the older
//! `name` / `project_root`, which the relay ignores (its [`Identity`] comes
//! from the dev session).
//!
//! ## Who may dial in
//!
//! The relay trusts what reaches its loopback listeners, as it trusts any
//! process on the machine. A web page can't be trusted that way, yet the
//! developer's browser connects wherever a page tells it to. So:
//!
//! - The TCP side closes a connection at its first line that isn't JSON,
//!   unanswered. A page's `fetch` to the port arrives as an HTTP request
//!   line and headers before its body: skipping them would run the body as
//!   a verb (`load_url`, `set_cookie`, `runner_control` and every app verb).
//! - The app side takes a WebSocket that carries no `Origin` (a native
//!   app's client; browsers always send one), or one from a page whose
//!   origin is loopback (`localhost`, `*.localhost`, `127.0.0.0/8`,
//!   `[::1]`), or whose host is the IP literal the page dialed (a phone on
//!   the LAN through `/__idealyst/relay`, which splices the page's own
//!   `Origin` and `Host`), or an origin listed in [`ALLOWED_ORIGINS_ENV`].
//!   Any other is closed with code 1008 and [`REFUSED_REASON`] before it is
//!   an app, so it never becomes the default app or sees a request: another
//!   site's page, and a DNS name that resolves to this machine (DNS
//!   rebinding), whose `Origin` and `Host` agree. A dev setup served from a
//!   DNS name (Codespaces' `*.app.github.dev`, a tunnel, an `/etc/hosts`
//!   alias) lists its origins there.
//!
//! ## `screenshot`
//!
//! The relay forwards `screenshot` like any verb, except for a web app it
//! can capture itself. Its `source` argument picks how:
//!
//! - `cdp`: the relay captures the driven tab over the Chrome DevTools
//!   Protocol ([`cdp`]) — exact pixels, no user action, but only for a tab
//!   in a browser the dev session launched (the headless web client).
//! - `tab` / `dom`: forwarded to the page, which captures from the tab's
//!   screen-share stream (once the user shared it) or by copying its DOM
//!   into an SVG.
//! - `auto` (or none): `cdp` when the tab is reachable, else forwarded.
//!
//! Every web response names the `source` that produced it. Any other
//! `source` (a native app's, a runtime-server session's `client` /
//! `replay`) is forwarded untouched.
//!
//! ## `load_url` and cookies
//!
//! `load_url`, `set_cookie`, `get_cookies` and `clear_cookies` are served
//! by the relay too, never forwarded: they act around the app — boot a
//! fresh instance at a URL, reach the browser's cookie jar — which the app
//! cannot do to itself. See [`browser`].
//!
//! ## Several apps
//!
//! Every open connection is tracked ([`RelayHandle::apps`],
//! [`RelayConfig::on_apps`]). A TCP connection's requests go to its
//! DEFAULT app: the newest, until it disconnects, then the newest still
//! connected. Two tabs of one page are both listed; the one opened last is
//! the default.
//!
//! A connection can drive another app instead: `apps` (served by the
//! relay) lists them with ids, and `select_app {app}` pins this
//! connection to one (`{app: null}` unpins). A pinned app that disconnects
//! fails that connection's requests, naming it; its in-flight requests are
//! failed without touching other apps'. `open_page {url, isolated?}`
//! opens another tab of a web app over CDP ([`browser::open_page`]), in a
//! fresh browser context by default; that page joins as a SECONDARY app,
//! never the default, so the connection driving the first tab keeps it.
//! `changed` pushes still come from the default app only.
//! `expect_secondary` (`{cancel: true}` to take it back) marks the next
//! app to connect as secondary without opening it, for a page another
//! driver opens (the test runner, on Firefox or WebKit).
//!
//! MCP side (TCP, newline-delimited JSON): the existing protocol, unchanged.
//! The relay multiplexes: it rewrites each forwarded request's `id` to a private
//! monotonic id, routes the matching response back to the originating TCP
//! connection, and fans `changed` pushes out to every subscribed TCP client.
//! A request may carry `"timeout_ms"` beside `id`/`cmd`/`args`: how long the
//! relay waits for the app's answer (default 5 s). When it gives up it
//! answers `{"id":…,"err":"app response timed out: …"}` — the relay is up,
//! the app is not answering — so a client can tell that from its own read
//! timing out (the relay itself unreachable or stuck). With no app connected
//! the error is `no app connected to the relay`.

use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tungstenite::Message;

pub mod browser;
pub mod cdp;
pub mod runner;

pub use browser::Relaunch;

/// How long a TCP-side request waits for an app to be connected before failing.
const APP_WAIT: Duration = Duration::from_secs(3);
/// How long to wait for the app's response to a forwarded request, unless
/// the request's envelope carries its own `timeout_ms` (see [`forward`]).
const RESPONSE_TIMEOUT: Duration = Duration::from_secs(5);
/// The longest `timeout_ms` a request may ask for.
const MAX_RESPONSE_TIMEOUT: Duration = Duration::from_secs(600);
/// How long a `screenshot` with source `auto` gives the CDP capture before
/// falling back to the app's own.
const AUTO_CDP_WAIT: Duration = Duration::from_secs(3);

/// The environment variable listing, comma-separated, the page origins
/// (`scheme://host[:port]`) the relay takes an app from beyond loopback
/// and LAN addresses (see "Who may dial in"). Read when the relay starts.
pub const ALLOWED_ORIGINS_ENV: &str = "IDEALYST_ROBOT_ALLOWED_ORIGINS";

/// The close reason a refused page gets; its robot status line shows it.
/// A close frame's reason fits in 123 bytes.
pub const REFUSED_REASON: &str = "origin not allowed: add it to IDEALYST_ROBOT_ALLOWED_ORIGINS";

/// How long a refused page has to answer the relay's close before its
/// socket is cut.
const REFUSED_CLOSE_WAIT: Duration = Duration::from_secs(1);

/// Identity used for the `~/.idealyst/apps` registration the MCP server
/// discovers. For web the sidecar knows these (it scaffolded/served the app),
/// so they come from config rather than relying on in-browser identity.
#[derive(Clone, Debug)]
pub struct Identity {
    pub name: String,
    pub bundle_id: Option<String>,
    pub project_root: Option<String>,
}

/// One app connected to the relay, as [`RelayHandle::apps`] and the
/// [`RelayConfig::on_apps`] observer see it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppInfo {
    /// The connection's id: unique for the relay's lifetime, so an app
    /// that redials is a new id.
    pub id: u64,
    /// From the app's `hello`; `None` until it has said one.
    pub platform: Option<String>,
    /// From the app's `hello` (`label`), when it sends one: what tells two
    /// apps of one platform apart, like a browser's name and version.
    pub label: Option<String>,
    /// Whether requests are routed to it — the app that connected last.
    pub active: bool,
}

/// Called with every connected app each time the set changes (an app
/// connects, says `hello`, or disconnects). Calls are serialized and in
/// order, so the latest call is the present; the observer must not call
/// back into the relay.
#[derive(Clone)]
pub struct OnApps(pub Arc<dyn Fn(&[AppInfo]) + Send + Sync>);

impl std::fmt::Debug for OnApps {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("OnApps(..)")
    }
}

#[derive(Clone, Debug)]
pub struct RelayConfig {
    /// WebSocket port the app dials. 0 = ephemeral.
    pub ws_port: u16,
    /// TCP port the MCP server connects to. 0 = ephemeral.
    pub tcp_port: u16,
    /// The interface the TCP bridge listens on. Loopback by default; a
    /// dev session in a container whose bridge port is forwarded to the
    /// host binds every interface, since the forward arrives on the
    /// container's own address, not its loopback. The WebSocket side
    /// always stays on loopback: a page reaches it through its own
    /// origin (`/__idealyst/relay`), never directly.
    pub tcp_host: IpAddr,
    /// Write a `~/.idealyst/apps/<name>-<pid>.json` registration so existing
    /// discovery finds the relayed app with no MCP-side changes.
    pub register: bool,
    pub identity: Option<Identity>,
    /// Where `screenshot` PNGs are saved (the host can write; the app can't).
    /// `None` → `~/.idealyst/screenshots`. The CLI passes a project-local dir.
    pub screenshot_dir: Option<PathBuf>,
    /// Also write the registration here (`<project>/.idealyst/robot.json`),
    /// removed with the relay. `~/.idealyst/apps` is invisible from outside
    /// a container, but the project directory is shared with the host, so
    /// an MCP server running on the host finds a container's relay through
    /// this file — once its port is pinned and forwarded.
    pub project_registration: Option<PathBuf>,
    /// Told whenever the connected apps change.
    pub on_apps: Option<OnApps>,
    /// The directory whose subdirectories are the Chromium profiles this
    /// dev session launched with `--remote-debugging-port` (the CLI passes
    /// `<project>/.idealyst`). `screenshot` with `source` `cdp` / `auto`
    /// searches their browsers for the driven tab. `None` disables it.
    /// Once the test runner names the page's browser context
    /// (`runner_control {devtools}`), the relay searches that context
    /// instead, with or without this directory.
    pub cdp_profiles_dir: Option<PathBuf>,
    /// The session is an `idealyst test` run's, which drives its app alone:
    /// the registrations say so (`"under_test": true`), and discovery that
    /// picks an app for a caller who did not name one (`robot_test::discover`,
    /// a bare `cargo test` of the suite) skips it. A second client driving
    /// the same app interleaves its steps with the suite's — its
    /// `set_count(0)` lands between the suite's tap and its assertion.
    pub under_test: bool,
    /// How `load_url` boots a native app at a URL: the dev session that
    /// launched it relaunches it with the deep link ([`browser`]). `None`:
    /// `load_url` on a native app reports it unsupported. A web app needs
    /// none — its tab is navigated over CDP.
    pub relaunch: Option<Relaunch>,
}

impl Default for RelayConfig {
    fn default() -> Self {
        Self {
            ws_port: 0,
            tcp_port: 0,
            tcp_host: IpAddr::V4(Ipv4Addr::LOCALHOST),
            register: true,
            identity: None,
            screenshot_dir: None,
            project_registration: None,
            on_apps: None,
            cdp_profiles_dir: None,
            under_test: false,
            relaunch: None,
        }
    }
}

struct Inner {
    /// [`ALLOWED_ORIGINS_ENV`], normalized ([`allowed_origins_from`]).
    allowed_origins: Vec<String>,
    /// Outbound channel to the currently-connected app (None when no app is
    /// connected). Cloned by TCP sessions to send forwarded requests.
    app_outbound: Mutex<Option<Sender<String>>>,
    /// Which app session owns `app_outbound` (written under its lock). An
    /// app that redials — the web client reconnects after a dropped socket,
    /// e.g. a same-origin proxy that went away with a restarting app server
    /// — gets a new session while the old one may still be noticing its
    /// socket died; the old one must not clear the new one's channel.
    app_session: AtomicU64,
    /// Forwarded-request id → the app session it went to, and its response
    /// sink. The session lets an app's disconnect fail only its own requests.
    pending: Mutex<HashMap<u64, (u64, Sender<Value>)>>,
    /// Pages `open_page` launched that have not dialed in yet: the next
    /// that many connections join as secondary apps, reached only by a
    /// connection that selects them, instead of becoming the default.
    secondary_expected: AtomicU64,
    /// TCP connections that issued `subscribe`, to fan pushes out to.
    subscribers: Mutex<Vec<Arc<Mutex<TcpStream>>>>,
    next_id: AtomicU64,
    /// Whether we've already told the app to start pushing.
    app_subscribed: AtomicBool,
    /// Filename prefix for saved screenshots (the app's identity name).
    app_label: String,
    /// Where screenshot PNGs are written. `None` disables saving (no HOME and
    /// no configured dir).
    screenshot_dir: Option<PathBuf>,
    /// The `~/.idealyst/apps/<name>-<pid>.json` we wrote at start (if any). The
    /// relay writes it *before* the app dials, so it can't yet know the app's
    /// platform; on the `hello` frame we patch this file with the reported
    /// platform so the MCP server can tell e.g. web from macОS for parity work.
    reg_path: Mutex<Option<PathBuf>>,
    /// Every open app connection, oldest first, with the channel that
    /// reaches it. Requests go to one of them (`app_session`): the newest,
    /// until it disconnects — then the newest that is left. An older one
    /// stays listed until its socket closes, because it IS still connected:
    /// a second browser tab, or a tab whose replacement dialed before it
    /// noticed its own socket die.
    apps: Mutex<Vec<(AppInfo, Sender<String>)>>,
    on_apps: Option<OnApps>,
    /// Each web app session's pairing nonce, from its `hello`.
    nonces: Mutex<HashMap<u64, String>>,
    /// App sessions that said they went to the background (a `visibility`
    /// push), so a request that times out on one names why: a phone
    /// suspends a backgrounded app, which then answers nothing.
    backgrounded: Mutex<std::collections::HashSet<u64>>,
    /// See [`RelayConfig::cdp_profiles_dir`].
    cdp_profiles_dir: Option<PathBuf>,
    /// See [`RelayConfig::relaunch`].
    relaunch: Option<Relaunch>,
    /// The `idealyst test` runner's control socket, once it said
    /// `runner_control` ([`runner`]).
    runner: Mutex<Option<runner::RunnerControl>>,
    /// DevTools sessions held on the tabs the relay resized itself.
    held: cdp::HeldSessions,
}

impl Inner {
    /// Where to look for the driven tab over DevTools ([`cdp::Reach`]): the
    /// browser context the test runner named, else every browser profiled
    /// in [`RelayConfig::cdp_profiles_dir`]. `None`: this relay has no
    /// DevTools access.
    fn cdp_reach(&self) -> Option<Vec<cdp::Reach>> {
        if let Some(reach) = self.runner.lock().unwrap().as_ref().and_then(|rc| rc.devtools.clone()) {
            return Some(vec![reach]);
        }
        self.cdp_profiles_dir.as_deref().map(cdp::profile_reach)
    }

    /// Add a browser context the relay made (an isolated `open_page`) to
    /// the runner-named reach, so its tab is found. A dev session's reach
    /// is every page of its browsers already.
    fn add_cdp_context(&self, context: String) {
        if let Some(contexts) =
            self.runner.lock().unwrap().as_mut().and_then(|rc| rc.devtools.as_mut()).and_then(|d| d.contexts.as_mut())
        {
            contexts.push(context);
        }
    }

    /// Change the app list under its lock and tell the observer while
    /// still holding it, so two connections changing at once reach the
    /// observer in the order they happened.
    fn update_apps(&self, change: impl FnOnce(&mut Vec<(AppInfo, Sender<String>)>)) {
        let mut apps = self.apps.lock().unwrap();
        change(&mut apps);
        let active = self.app_session.load(Ordering::SeqCst);
        for (app, _) in apps.iter_mut() {
            app.active = app.id == active;
        }
        if let Some(OnApps(f)) = &self.on_apps {
            let list: Vec<AppInfo> = apps.iter().map(|(a, _)| a.clone()).collect();
            f(&list);
        }
    }

    /// Fail the requests in flight to `session` now, rather than at their
    /// timeout: dropping their sinks answers the waiting TCP sessions.
    fn fail_pending_of(&self, session: u64) {
        self.pending.lock().unwrap().retain(|_, (s, _)| *s != session);
    }

    /// Install `tx` as the connected app's channel, for a new session.
    fn set_app(&self, session: u64, tx: Sender<String>) {
        // A page `open_page` launched: listed and selectable, but the default
        // stays where it was, so a test's main connection keeps its app.
        if self
            .secondary_expected
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
            .is_ok()
        {
            self.update_apps(|apps| {
                apps.push((AppInfo { id: session, platform: None, label: None, active: false }, tx))
            });
            return;
        }
        // Lock order: `app_outbound`, then `apps` (inside `update_apps`).
        let mut out = self.app_outbound.lock().unwrap();
        let previous = self.app_session.swap(session, Ordering::SeqCst);
        *out = Some(tx.clone());
        self.update_apps(|apps| {
            apps.push((AppInfo { id: session, platform: None, label: None, active: true }, tx))
        });
        drop(out);
        // Requests forwarded to the previous default will not be answered by
        // this one: fail them now rather than at their timeout. A connection
        // that selected another app keeps its requests.
        self.fail_pending_of(previous);
        // The new app has not been told to push yet.
        self.app_subscribed.store(false, Ordering::SeqCst);
    }

    /// Forget a closed session. When it was the one requests went to, they
    /// go to the newest app still connected, if any — returns whether that
    /// happened, so the caller re-subscribes it for existing subscribers.
    fn clear_app(&self, session: u64) -> bool {
        let mut out = self.app_outbound.lock().unwrap();
        let was_routed = self.app_session.load(Ordering::SeqCst) == session;
        let mut next = None;
        self.nonces.lock().unwrap().remove(&session);
        self.backgrounded.lock().unwrap().remove(&session);
        self.update_apps(|apps| {
            apps.retain(|(a, _)| a.id != session);
            if was_routed {
                next = apps.last().map(|(a, tx)| (a.id, tx.clone()));
                // Before `update_apps` recomputes `active` from it.
                self.app_session.store(next.as_ref().map_or(0, |(id, _)| *id), Ordering::SeqCst);
            }
        });
        // Its requests will not be answered.
        self.fail_pending_of(session);
        if !was_routed {
            return false;
        }
        let rerouted = next.is_some();
        *out = next.map(|(_, tx)| tx);
        drop(out);
        self.app_subscribed.store(false, Ordering::SeqCst);
        rerouted
    }
}

pub struct RelayHandle {
    pub ws_addr: SocketAddr,
    pub tcp_addr: SocketAddr,
    reg_path: Option<PathBuf>,
    project_reg_path: Option<PathBuf>,
    registration_errors: Vec<String>,
    inner: Arc<Inner>,
}

impl RelayHandle {
    /// The registration files this relay wrote (`~/.idealyst/apps/…`,
    /// the project's `robot.json`). They are removed when the handle
    /// drops; a process that exits without dropping it (a signal handler
    /// calling `process::exit`) removes them itself.
    pub fn registration_files(&self) -> Vec<PathBuf> {
        self.reg_path.iter().chain(&self.project_reg_path).cloned().collect()
    }

    /// Registrations the config asked for that could not be written, one
    /// message each, naming the path. The relay still serves, but a
    /// registration that isn't on disk is an app no MCP server will find,
    /// so the caller must surface these rather than advertise discovery.
    pub fn registration_errors(&self) -> &[String] {
        &self.registration_errors
    }

    /// The apps connected right now, oldest first.
    pub fn apps(&self) -> Vec<AppInfo> {
        self.inner.apps.lock().unwrap().iter().map(|(a, _)| a.clone()).collect()
    }

    /// The app's id in discovery: its registration's file stem
    /// (`<name>-<pid>`), which the Inspector attaches by. `None` when the
    /// relay didn't register.
    pub fn app_id(&self) -> Option<String> {
        self.reg_path.as_ref()?.file_stem()?.to_str().map(str::to_string)
    }
}

impl Drop for RelayHandle {
    fn drop(&mut self) {
        for p in self.reg_path.iter().chain(&self.project_reg_path) {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// Start the relay. Binds both listeners synchronously (so the addresses are
/// known on return) and spawns the accept loops in the background.
pub fn start(config: RelayConfig) -> anyhow::Result<RelayHandle> {
    let ws_listener = TcpListener::bind(("127.0.0.1", config.ws_port))?;
    let tcp_listener = TcpListener::bind((config.tcp_host, config.tcp_port))?;
    let ws_addr = ws_listener.local_addr()?;
    let tcp_addr = tcp_listener.local_addr()?;

    let app_label = config
        .identity
        .as_ref()
        .map(|id| id.name.replace(['.', ' ', '/'], "-"))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "app".to_string());

    let inner = Arc::new(Inner {
        allowed_origins: allowed_origins_from(std::env::var(ALLOWED_ORIGINS_ENV).ok().as_deref()),
        app_outbound: Mutex::new(None),
        app_session: AtomicU64::new(0),
        pending: Mutex::new(HashMap::new()),
        secondary_expected: AtomicU64::new(0),
        subscribers: Mutex::new(Vec::new()),
        next_id: AtomicU64::new(1),
        app_subscribed: AtomicBool::new(false),
        app_label,
        // CLI-provided dir wins; otherwise the global default.
        screenshot_dir: config.screenshot_dir.clone().or_else(default_screenshots_dir),
        reg_path: Mutex::new(None),
        apps: Mutex::new(Vec::new()),
        on_apps: config.on_apps.clone(),
        nonces: Mutex::new(HashMap::new()),
        backgrounded: Mutex::new(std::collections::HashSet::new()),
        cdp_profiles_dir: config.cdp_profiles_dir.clone(),
        relaunch: config.relaunch.clone(),
        runner: Mutex::new(None),
        held: cdp::HeldSessions::default(),
    });

    // App side: accept WS dial-ins.
    {
        let inner = inner.clone();
        std::thread::spawn(move || {
            for stream in ws_listener.incoming().flatten() {
                let inner = inner.clone();
                std::thread::spawn(move || app_connection(stream, &inner));
            }
        });
    }

    // MCP side: accept TCP bridge clients.
    {
        let inner = inner.clone();
        std::thread::spawn(move || {
            for stream in tcp_listener.incoming().flatten() {
                let inner = inner.clone();
                std::thread::spawn(move || tcp_session(stream, &inner));
            }
        });
    }

    let mut registration_errors = Vec::new();
    let reg_path = match (config.register, &config.identity) {
        (true, Some(id)) => match home_apps_dir() {
            Some(dir) => write_registration(&dir, tcp_addr.port(), id, config.under_test)
                .map_err(|e| registration_errors.push(format!("{e:#}")))
                .ok(),
            None => {
                registration_errors.push("no HOME, so no ~/.idealyst/apps registration".to_string());
                None
            }
        },
        _ => None,
    };
    // Remember it so the `hello` handler can patch in the app's platform once
    // it dials (we wrote the file before knowing which platform connects).
    *inner.reg_path.lock().unwrap() = reg_path.clone();

    let project_reg_path = match (&config.project_registration, &config.identity) {
        (Some(path), Some(id)) => write_project_registration(path, tcp_addr.port(), id, config.under_test)
            .map_err(|e| registration_errors.push(format!("{e:#}")))
            .ok(),
        _ => None,
    };

    Ok(RelayHandle {
        ws_addr,
        tcp_addr,
        reg_path,
        project_reg_path,
        registration_errors,
        inner,
    })
}

/// One app connection's socket as one of its two WebSocket halves sees it:
/// reads go to the socket, writes go through the lock both halves share.
///
/// The connection is driven by two threads so that neither waits on the
/// other: the session thread blocks reading the app's frames, and a writer
/// thread blocks on the queue of forwarded requests and sends each the
/// moment it is queued. Not one thread alternating a timed read with
/// draining the queue: a request queued during the read waits out the
/// read's timeout, a fixed delay on every call. Each half is its own tungstenite
/// `WebSocket` over this stream. tungstenite hands `write` whole frames
/// (it formats a frame into its buffer, then writes the buffer), and
/// `write` writes the whole buffer under the lock, so the writer's
/// requests and the reader's own control replies (a pong, the close
/// handshake) never interleave on the wire.
struct AppStream {
    read: TcpStream,
    write: Arc<Mutex<TcpStream>>,
}

impl std::io::Read for AppStream {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        std::io::Read::read(&mut self.read, buf)
    }
}

impl Write for AppStream {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.write.lock().unwrap_or_else(|p| p.into_inner()).write_all(buf)?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.write.lock().unwrap_or_else(|p| p.into_inner()).flush()
    }
}

/// Accept one app's WebSocket and serve it until it closes.
fn app_connection(stream: TcpStream, inner: &Arc<Inner>) {
    let halves = (|| Some((stream.try_clone().ok()?, stream.try_clone().ok()?)))();
    let Some((reader_read, writer_read)) = halves else { return };
    let shared = Arc::new(Mutex::new(stream));
    // The handshake runs on the reading half. The app sends nothing before
    // the relay's `101` reply, so no frame bytes sit in its buffer that the
    // writing half would need.
    let reading = AppStream { read: reader_read, write: shared.clone() };
    let mut admitted = false;
    // The error type is tungstenite's `Callback`'s; the gate never returns it.
    #[allow(clippy::result_large_err)]
    let gate = |req: &tungstenite::handshake::server::Request, resp: tungstenite::handshake::server::Response| {
        let header = |name: &str| req.headers().get(name).and_then(|v| v.to_str().ok());
        admitted = may_dial(header("origin"), header("host"), &inner.allowed_origins);
        Ok::<_, tungstenite::handshake::server::ErrorResponse>(resp)
    };
    let Ok(mut ws) = tungstenite::accept_hdr(reading, gate) else { return };
    if !admitted {
        refuse(&mut ws);
        return;
    }
    let writing = tungstenite::WebSocket::from_raw_socket(
        AppStream { read: writer_read, write: shared },
        tungstenite::protocol::Role::Server,
        None,
    );
    app_session(ws, writing, inner);
}

/// Close a page the relay refused (see "Who may dial in") with code 1008
/// and [`REFUSED_REASON`]: accepted first, as a browser shows a page the
/// reason of a close but never the status of a refused handshake. It is
/// never an app: no request reaches it and nothing it sends is read as a
/// reply.
fn refuse(ws: &mut tungstenite::WebSocket<AppStream>) {
    use tungstenite::protocol::frame::coding::CloseCode;
    let _ = ws.get_ref().read.set_read_timeout(Some(REFUSED_CLOSE_WAIT));
    let frame = tungstenite::protocol::CloseFrame { code: CloseCode::Policy, reason: REFUSED_REASON.into() };
    let _ = ws.close(Some(frame));
    // Wait for the page's answering close, so the frame isn't lost to a
    // reset; a page that keeps sending is cut off at the deadline.
    let deadline = Instant::now() + REFUSED_CLOSE_WAIT;
    while Instant::now() < deadline && ws.read().is_ok() {}
    let _ = ws.get_ref().read.shutdown(std::net::Shutdown::Both);
}

/// Whether a WebSocket handshake may join as an app, from its `Origin` and
/// `Host` headers and the allowed origins (see "Who may dial in").
fn may_dial(origin: Option<&str>, host: Option<&str>, allowed: &[String]) -> bool {
    // Browsers send `Origin` on every WebSocket handshake; a native app's
    // client sends none.
    let Some(origin) = origin else { return true };
    let origin = origin.trim().trim_end_matches('/').to_ascii_lowercase();
    if allowed.contains(&origin) {
        return true;
    }
    // `null` (a sandboxed frame, a `file:` page) has no host.
    let Some(page) = origin.split_once("://").and_then(|(_, rest)| authority_host(rest)) else {
        return false;
    };
    if page == "localhost" || page.ends_with(".localhost") {
        return true;
    }
    // A DNS name could resolve anywhere: only an allowed one is taken.
    let Ok(ip) = page.parse::<IpAddr>() else { return false };
    ip.is_loopback() || host.and_then(authority_host).and_then(|h| h.parse::<IpAddr>().ok()) == Some(ip)
}

/// The host of `host[:port]` (an `Origin`'s or `Host`'s), lowercased, an
/// IPv6 literal without its brackets. `None` when empty.
fn authority_host(authority: &str) -> Option<String> {
    let authority = authority.split('/').next().unwrap_or("").trim().to_ascii_lowercase();
    let host = match authority.strip_prefix('[') {
        Some(rest) => rest.split_once(']')?.0.to_string(),
        None => match authority.rsplit_once(':') {
            Some((h, port)) if port.chars().all(|c| c.is_ascii_digit()) => h.to_string(),
            _ => authority,
        },
    };
    (!host.is_empty()).then_some(host)
}

/// [`ALLOWED_ORIGINS_ENV`]'s value as the origins it lists, normalized as
/// [`may_dial`] compares them: trimmed, lowercased, no trailing `/`.
fn allowed_origins_from(value: Option<&str>) -> Vec<String> {
    value
        .unwrap_or("")
        .split(',')
        .map(|o| o.trim().trim_end_matches('/').to_ascii_lowercase())
        .filter(|o| !o.is_empty())
        .collect()
}

/// Drive one app's WebSocket connection: forwarded requests go out on
/// `writing` from a thread of their own as they are queued; the app's
/// responses and pushes are read from `ws` and routed back.
fn app_session(
    mut ws: tungstenite::WebSocket<AppStream>,
    mut writing: tungstenite::WebSocket<AppStream>,
    inner: &Arc<Inner>,
) {
    let (out_tx, out_rx) = channel::<String>();
    static NEXT_SESSION: AtomicU64 = AtomicU64::new(1);
    let session = NEXT_SESSION.fetch_add(1, Ordering::SeqCst);

    // Ends when every sender is gone (the session closed and the requests
    // in flight let go of theirs) or the socket fails; a failed socket is
    // shut down so the reading half sees it too.
    std::thread::spawn(move || {
        for frame in out_rx {
            if writing.send(Message::Text(frame.into())).is_err() {
                let _ = writing.get_ref().read.shutdown(std::net::Shutdown::Both);
                return;
            }
        }
    });

    inner.set_app(session, out_tx);
    // A redialing app inherits the subscribers its predecessor had: tell it
    // to push, or they would go quiet.
    if !inner.subscribers.lock().unwrap().is_empty() {
        ensure_app_subscribed(inner);
    }

    loop {
        match ws.read() {
            Ok(Message::Text(t)) => route_from_app(t.as_str(), inner, session),
            Ok(Message::Binary(b)) => {
                if let Ok(s) = std::str::from_utf8(&b) {
                    route_from_app(s, inner, session);
                }
            }
            Ok(Message::Close(_)) => break,
            Ok(_) => {} // ping/pong/frame
            Err(_) => break,
        }
    }
    close_session(inner, session);
    // Requests queued after this fail at the socket, not by hanging.
    let _ = ws.get_ref().read.shutdown(std::net::Shutdown::Both);
}

/// An app's socket closed. If requests now go to an older connection,
/// that one has never been told to push: tell it, when anyone listens.
fn close_session(inner: &Arc<Inner>, session: u64) {
    if inner.clear_app(session) && !inner.subscribers.lock().unwrap().is_empty() {
        ensure_app_subscribed(inner);
    }
}

/// Route a frame the app sent us: a response to a forwarded request, a push, or
/// the one-time `hello`.
fn route_from_app(text: &str, inner: &Arc<Inner>, session: u64) {
    let Ok(v) = serde_json::from_str::<Value>(text) else {
        return;
    };
    if let Some(hello) = v.get("hello") {
        let field = |k: &str| {
            hello.get(k).and_then(|p| p.as_str()).filter(|s| !s.is_empty()).map(str::to_string)
        };
        let (platform, label) = (field("platform"), field("label"));
        if let Some(nonce) = field("nonce") {
            inner.nonces.lock().unwrap().insert(session, nonce);
        }
        inner.update_apps(|apps| {
            if let Some((app, _)) = apps.iter_mut().find(|(a, _)| a.id == session) {
                app.platform = platform;
                app.label = label;
            }
        });
        // Patch the platform the app just reported into our registration file,
        // so the MCP server can target e.g. web vs macOS distinctly for parity
        // work. We wrote the file before the app dialed, so it had no platform.
        if let Some(platform) = hello.get("platform").and_then(|p| p.as_str()) {
            patch_registration_platform(inner, platform);
        }
        return;
    }
    if let Some(id) = v.get("id").and_then(|i| i.as_u64()) {
        if let Some((_, sink)) = inner.pending.lock().unwrap().remove(&id) {
            let _ = sink.send(v);
        }
        return;
    }
    if v.get("event").and_then(|e| e.as_str()) == Some("visibility") {
        let mut hidden = inner.backgrounded.lock().unwrap();
        if v.get("visible").and_then(|b| b.as_bool()).unwrap_or(true) {
            hidden.remove(&session);
        } else {
            hidden.insert(session);
        }
        return;
    }
    if v.get("event").and_then(|e| e.as_str()) == Some("changed") {
        let mut line = text.to_string();
        line.push('\n');
        let mut subs = inner.subscribers.lock().unwrap();
        subs.retain(|w| w.lock().map(|mut s| s.write_all(line.as_bytes()).is_ok()).unwrap_or(false));
    }
}

/// Serve one MCP/TCP bridge client.
fn tcp_session(stream: TcpStream, inner: &Arc<Inner>) {
    let writer = match stream.try_clone() {
        Ok(w) => Arc::new(Mutex::new(w)),
        Err(_) => return,
    };
    let reader = BufReader::new(stream);
    // The app this connection drives (`select_app`), `None` for the
    // default: the newest app that was not opened by `open_page`.
    let mut pinned: Option<u64> = None;
    for line in reader.lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        // Not JSON: a browser's HTTP request (see "Who may dial in").
        // Shut down, as a subscriber list may hold the writer.
        let Ok(req) = serde_json::from_str::<Value>(&line) else {
            let _ = writer.lock().unwrap_or_else(|p| p.into_inner()).shutdown(std::net::Shutdown::Both);
            break;
        };
        let id = req.get("id").cloned().unwrap_or(json!(0));
        let cmd = req.get("cmd").and_then(|c| c.as_str()).unwrap_or("").to_string();
        let args = req.get("args").cloned().unwrap_or(json!({}));

        if cmd == "subscribe" {
            inner.subscribers.lock().unwrap().push(writer.clone());
            ensure_app_subscribed(inner);
            write_json(&writer, &json!({ "id": id, "ok": "subscribed" }));
            continue;
        }

        let wait = response_wait(&req);
        let result = if cmd == "apps" {
            Ok(json!({ "ok": apps_json(inner, pinned) }))
        } else if cmd == "select_app" {
            select_app(inner, &args, &mut pinned)
        } else if cmd == "expect_secondary" {
            // A page another driver opens (`idealyst test` on Firefox /
            // WebKit) joins as a secondary app, like `open_page`'s;
            // `{cancel: true}` takes the expectation back when it failed.
            if args.get("cancel").and_then(|c| c.as_bool()) == Some(true) {
                let _ = inner.secondary_expected.fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1));
            } else {
                inner.secondary_expected.fetch_add(1, Ordering::SeqCst);
            }
            Ok(json!({ "ok": true }))
        } else if cmd == "runner_control" {
            runner::parse(&args).map(|rc| {
                *inner.runner.lock().unwrap() = rc;
                json!({ "ok": true })
            })
        } else if cmd == "set_viewport" || cmd == "set_orientation" {
            window_verb(inner, pinned, &cmd, &args, wait)
        } else if cmd == "open_page" {
            let wait = if req.get("timeout_ms").is_none() { browser::LOAD_URL_WAIT } else { wait };
            browser::open_page(inner, pinned, &args, wait)
        } else if cmd == "screenshot" {
            screenshot(inner, pinned, &args, wait)
        } else if browser::VERBS.contains(&cmd.as_str()) {
            // A reboot outlasts an action's reply: a caller that names no
            // wait (the MCP's `call_verb`) gets the boot's.
            let wait = if cmd == "load_url" && req.get("timeout_ms").is_none() { browser::LOAD_URL_WAIT } else { wait };
            browser::serve(inner, pinned, &cmd, &args, wait)
        } else {
            forward(inner, pinned, &cmd, &args, wait)
        };
        match result {
            Ok(mut resp) => {
                if let Value::Object(map) = &mut resp {
                    map.insert("id".into(), id.clone());
                }
                // A browser tab / device can't write to the dev host, so the
                // relay (which IS on the host) saves screenshot PNGs to a
                // canonical location and adds a `path` to the response. The
                // base64 stays on the wire here; the MCP strips it before the
                // tool result so the bytes never reach the model — readers go
                // through `path`.
                if cmd == "screenshot" {
                    if let Some(dir) = &inner.screenshot_dir {
                        save_screenshot(dir, &inner.app_label, &mut resp);
                    }
                }
                write_json(&writer, &resp);
            }
            Err(e) => write_json(&writer, &json!({ "id": id, "err": e })),
        }
    }
}

/// Serve `screenshot` (see the module docs): capture over CDP when asked
/// to and possible, else forward to the app.
fn screenshot(inner: &Arc<Inner>, pinned: Option<u64>, args: &Value, wait: Duration) -> Result<Value, String> {
    let source = args.get("source").and_then(|s| s.as_str()).unwrap_or("auto");
    if source != "cdp" && source != "auto" {
        return forward(inner, pinned, "screenshot", args, wait);
    }
    // A Firefox or WebKit page: its driver's capture, from the runner.
    if let Some(rc) = browser::runner_for_browser_verbs(inner) {
        return runner::request(rc.addr, "screenshot", &json!({}), wait)
            .map(|shot| json!({ "ok": shot }))
            .map_err(|e| format!("screenshot: {e}"));
    }
    let session = pinned.unwrap_or_else(|| inner.app_session.load(Ordering::SeqCst));
    let nonce = inner.nonces.lock().unwrap().get(&session).cloned();
    let shot = match (&nonce, inner.cdp_reach()) {
        // `auto` falls back to the app's own capture, so it tries CDP only
        // briefly; `cdp` asked for it, and waits as long as the request.
        (Some(nonce), Some(reach)) => {
            cdp::capture(&reach, nonce, if source == "cdp" { wait } else { AUTO_CDP_WAIT })
        }
        (None, _) => Err("the driven app is not a web page that paired with the relay".into()),
        (_, None) => Err("this relay was started without CDP access".into()),
    };
    match shot {
        Ok(shot) => {
            use base64::Engine as _;
            Ok(json!({ "ok": {
                "png_base64": base64::engine::general_purpose::STANDARD.encode(&shot.png),
                "width": shot.width,
                "height": shot.height,
                "source": "cdp",
            }}))
        }
        Err(e) if source == "cdp" => Err(format!(
            "cdp screenshot unavailable: {e}. CDP reaches only a tab in a browser the dev session \
             launched (`idealyst dev --headless-client`, or `run_dev` with `headless_client`); for \
             the user's own browser use source \"tab\" (they share the tab once from the dev \
             overlay) or \"dom\""
        )),
        Err(_) => forward(inner, pinned, "screenshot", args, wait),
    }
}

/// Serve `set_viewport` / `set_orientation`. The app answers where it can
/// resize or turn its own window (a desktop window, an iPhone app). Where
/// it refuses, the next that can does:
///
/// 1. the `idealyst test` runner, when one said `runner_control`
///    ([`runner`]): a web row's browser, a phone or tablet row's screen;
/// 2. for a web page in a Chromium the dev session launched (its headless
///    client), the relay itself, through a DevTools session it keeps open
///    on the tab ([`cdp::HeldSessions`]): an override set from a
///    connection that then closes would be dropped with it.
///
/// With neither, the app's refusal stands. A request the app did not
/// answer (busy, gone) is not retried elsewhere: the caller asks again.
fn window_verb(inner: &Arc<Inner>, pinned: Option<u64>, cmd: &str, args: &Value, wait: Duration) -> Result<Value, String> {
    let resp = forward(inner, pinned, cmd, args, wait)?;
    let Some(refusal) = resp.get("err").map(|e| e.as_str().map(str::to_string).unwrap_or_else(|| e.to_string()))
    else {
        return Ok(resp);
    };
    let rc = inner.runner.lock().unwrap().clone();
    let session = pinned.unwrap_or_else(|| inner.app_session.load(Ordering::SeqCst));
    let nonce = inner.nonces.lock().unwrap().get(&session).cloned();
    let page = nonce.zip(inner.cdp_reach());
    if rc.is_none() && page.is_none() {
        return Ok(resp);
    }
    // The size to emulate, in whole CSS px: the runner reads integers, and
    // a client may send `390.0` (robot-test and the MCP take `f64`s).
    let size = if cmd == "set_orientation" {
        let orientation = args.get("orientation").and_then(|o| o.as_str()).unwrap_or_default();
        let viewport =
            forward(inner, pinned, "get_viewport", &json!({}), wait)?.get("ok").cloned().unwrap_or(Value::Null);
        runner::turned_size(orientation, &viewport)
            .ok_or_else(|| format!("{refusal}; and the page's viewport {viewport} has no size to turn to {orientation:?}"))?
    } else {
        let side = |k: &str| args.get(k).and_then(|v| v.as_f64()).filter(|v| *v > 0.0).map(|v| v.round() as u32);
        side("width")
            .zip(side("height"))
            .ok_or_else(|| format!("{cmd} needs a positive width and height"))?
    };
    if let Some(rc) = rc {
        let mut runner_args = json!({ "width": size.0, "height": size.1 });
        if let Some(o) = args.get("orientation") {
            runner_args["orientation"] = o.clone();
        }
        return match runner::request(rc.addr, cmd, &runner_args, wait) {
            Ok(_) => Ok(json!({ "ok": "ok" })),
            Err(e) => Err(format!("{refusal}; and the test runner could not either: {e}")),
        };
    }
    let (nonce, reach) = page.expect("checked above");
    cdp::with_held_page(&inner.held, &reach, &nonce, wait, |page| {
        page.call("Emulation.setDeviceMetricsOverride", cdp::viewport_override(size.0, size.1))
    })
    .map(|_| json!({ "ok": "ok" }))
    .map_err(|e| {
        format!(
            "{refusal}; and the relay could not resize the tab over DevTools: {e}. The relay reaches only a \
             tab in a browser the dev session launched (`idealyst dev --headless-client`)"
        )
    })
}

/// The global default: `~/.idealyst/screenshots` (peer of `~/.idealyst/apps`),
/// used when the CLI doesn't pass a project-local dir.
fn default_screenshots_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".idealyst").join("screenshots"))
}

/// Decode a `screenshot` response's `png_base64`, write it to
/// `<dir>/<app>-<unix_millis>.png`, and inject the absolute `path` into the
/// response's `ok` object. Best-effort: any failure leaves the response
/// untouched (the base64 is still there).
fn save_screenshot(dir: &Path, label: &str, resp: &mut Value) {
    use base64::Engine as _;
    let Some(b64) = resp
        .get("ok")
        .and_then(|o| o.get("png_base64"))
        .and_then(|v| v.as_str())
    else {
        return;
    };
    let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(b64) else {
        return;
    };
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    let millis = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let path = dir.join(format!("{label}-{millis}.png"));
    if std::fs::write(&path, &bytes).is_ok() {
        if let Some(ok) = resp.get_mut("ok").and_then(|o| o.as_object_mut()) {
            ok.insert("path".into(), json!(path.to_string_lossy()));
        }
    }
}

/// How long to wait for the app's answer to `req`: its envelope's
/// `timeout_ms` when it has one (clamped to 1 ms ..= [`MAX_RESPONSE_TIMEOUT`]),
/// else [`RESPONSE_TIMEOUT`]. A client with a longer I/O timeout of its own
/// sends one, so the relay waits as long as the client does and answers
/// with *which side* gave up rather than leaving the client to time out.
fn response_wait(req: &Value) -> Duration {
    match req.get("timeout_ms").and_then(|t| t.as_u64()) {
        Some(ms) => Duration::from_millis(ms).clamp(Duration::from_millis(1), MAX_RESPONSE_TIMEOUT),
        None => RESPONSE_TIMEOUT,
    }
}

/// Forward a request to the app and await its response for up to `wait`. The
/// relay rewrites the id to a private monotonic value so concurrent TCP
/// clients never collide.
///
/// A timeout's error starts `app response timed out` (clients match on it):
/// the relay is up and the app is connected, but the app did not answer —
/// busy on its UI thread, or hung. A late answer is dropped.
fn forward(inner: &Arc<Inner>, pinned: Option<u64>, cmd: &str, args: &Value, wait: Duration) -> Result<Value, String> {
    let (session, out_tx) = match pinned {
        Some(id) => (id, selected_app(inner, id)?),
        None => {
            let tx = wait_for_app(inner).ok_or_else(|| "no app connected to the relay".to_string())?;
            (inner.app_session.load(Ordering::SeqCst), tx)
        }
    };
    let rid = inner.next_id.fetch_add(1, Ordering::SeqCst);
    let (tx, rx) = channel::<Value>();
    inner.pending.lock().unwrap().insert(rid, (session, tx));

    // The app's own bridge waits as long for its UI thread, so the two
    // timeouts don't disagree about a slow verb.
    let frame = json!({ "id": rid, "cmd": cmd, "args": args, "timeout_ms": wait.as_millis() as u64 }).to_string();
    if out_tx.send(frame).is_err() {
        inner.pending.lock().unwrap().remove(&rid);
        return Err("app disconnected".into());
    }
    match rx.recv_timeout(wait) {
        Ok(resp) => Ok(resp),
        Err(_) => {
            inner.pending.lock().unwrap().remove(&rid);
            let why = if inner.backgrounded.lock().unwrap().contains(&session) {
                "the app is in the background, where a phone suspends it: it opened a URL or \
                 another app, or was sent home"
            } else {
                "the app is connected but busy or hung"
            };
            Err(format!(
                "app response timed out: the relay waited {} ms for the app to answer `{cmd}` ({why})",
                wait.as_millis()
            ))
        }
    }
}

/// The outbound channel of the app `id`, which a connection selected.
fn selected_app(inner: &Arc<Inner>, id: u64) -> Result<Sender<String>, String> {
    inner
        .apps
        .lock()
        .unwrap()
        .iter()
        .find(|(a, _)| a.id == id)
        .map(|(_, tx)| tx.clone())
        .ok_or_else(|| format!("app {id} (selected with select_app) is no longer connected to the relay"))
}

/// `apps`: every connected app, oldest first, with which one this
/// connection drives (`selected`) and which is the default (`active`).
fn apps_json(inner: &Arc<Inner>, pinned: Option<u64>) -> Value {
    let default = inner.app_session.load(Ordering::SeqCst);
    let driven = pinned.unwrap_or(default);
    Value::Array(
        inner
            .apps
            .lock()
            .unwrap()
            .iter()
            .map(|(a, _)| {
                json!({ "id": a.id, "platform": a.platform, "label": a.label,
                        "active": a.id == default, "selected": a.id == driven })
            })
            .collect(),
    )
}

/// `select_app {app}`: drive app `app` from this connection from now on;
/// `{app: null}` goes back to the default.
fn select_app(inner: &Arc<Inner>, args: &Value, pinned: &mut Option<u64>) -> Result<Value, String> {
    match args.get("app") {
        None | Some(Value::Null) => {
            *pinned = None;
            Ok(json!({ "ok": { "app": null } }))
        }
        Some(v) => {
            let id = v.as_u64().ok_or("select_app: `app` is an app id from `apps`")?;
            selected_app(inner, id)?;
            *pinned = Some(id);
            Ok(json!({ "ok": { "app": id } }))
        }
    }
}

/// Tell the app to begin pushing change events (once).
fn ensure_app_subscribed(inner: &Arc<Inner>) {
    if inner.app_subscribed.swap(true, Ordering::SeqCst) {
        return;
    }
    if let Some(tx) = inner.app_outbound.lock().unwrap().clone() {
        // Reserved id 0: the app's ack is dropped (no pending entry).
        let _ = tx.send(json!({ "id": 0, "cmd": "subscribe", "args": {} }).to_string());
    }
}

/// Block until an app is connected (or the wait elapses), returning a clone of
/// its outbound channel.
fn wait_for_app(inner: &Arc<Inner>) -> Option<Sender<String>> {
    let deadline = Instant::now() + APP_WAIT;
    loop {
        if let Some(tx) = inner.app_outbound.lock().unwrap().clone() {
            return Some(tx);
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

fn write_json(writer: &Arc<Mutex<TcpStream>>, v: &Value) {
    let mut s = v.to_string();
    s.push('\n');
    if let Ok(mut w) = writer.lock() {
        let _ = w.write_all(s.as_bytes());
        let _ = w.flush();
    }
}

fn home_apps_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".idealyst").join("apps"))
}

/// Write the `<dir>/<name>-<pid>.json` registration (`dir` is
/// `~/.idealyst/apps`) the MCP server discovers. Same JSON shape (and
/// `proto:1`) the native bridge writes.
fn write_registration(dir: &Path, tcp_port: u16, id: &Identity, under_test: bool) -> anyhow::Result<PathBuf> {
    use anyhow::Context as _;
    std::fs::create_dir_all(dir)
        .with_context(|| format!("cannot create the app registration dir {}", dir.display()))?;
    let pid = std::process::id();
    let label = id.name.replace(['.', ' '], "-");
    let path = dir.join(format!("{label}-{pid}.json"));
    let body = registration_body(tcp_port, pid, id, under_test);
    write_atomically(&path, &body.to_string())
        .with_context(|| format!("cannot write the app registration {}", path.display()))?;
    Ok(path)
}

/// Replace `path` with `contents` in one step: written beside it under a
/// name discovery skips (not `.json`), then renamed over it. MCP servers
/// read the registrations every second, and the platform patch rewrites
/// one on each app `hello`; written in place (truncate, then write), a
/// read in between found an empty file and dropped a running app (#3597).
fn write_atomically(path: &Path, contents: &str) -> std::io::Result<()> {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let tmp = path.with_file_name(format!(".{name}.{}.tmp", std::process::id()));
    std::fs::write(&tmp, contents)?;
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// Write the project-local registration: the same body as
/// [`write_registration`]'s (`pid` included — it is the dev process's, and
/// meaningless outside its container, so a reader checks liveness by
/// connecting to `port` instead).
fn write_project_registration(path: &Path, tcp_port: u16, id: &Identity, under_test: bool) -> anyhow::Result<PathBuf> {
    use anyhow::Context as _;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)
            .with_context(|| format!("cannot create the project registration dir {}", dir.display()))?;
    }
    let body = registration_body(tcp_port, std::process::id(), id, under_test);
    write_atomically(path, &body.to_string())
        .with_context(|| format!("cannot write the project registration {}", path.display()))?;
    Ok(path.to_path_buf())
}

/// The registration JSON both files carry. `under_test` is written only
/// when set ([`RelayConfig::under_test`]), so a reader that predates it
/// sees the shape it always did.
fn registration_body(tcp_port: u16, pid: u32, id: &Identity, under_test: bool) -> Value {
    let mut body = json!({
        "port": tcp_port,
        "pid": pid,
        "name": id.name,
        "bundle_id": id.bundle_id,
        "project_root": id.project_root,
        "proto": 1,
    });
    if under_test {
        body["under_test"] = json!(true);
    }
    body
}

/// Patch `"platform"` into the registration file we wrote at start, using the
/// value the app reported in its `hello`. Best-effort — a failed read/parse/
/// write just leaves the file platform-less (the MCP server treats absent
/// platform as "unknown"), never disrupts relaying.
fn patch_registration_platform(inner: &Arc<Inner>, platform: &str) {
    let Some(path) = inner.reg_path.lock().unwrap().clone() else {
        return;
    };
    let Ok(text) = std::fs::read_to_string(&path) else {
        return;
    };
    let Ok(mut v) = serde_json::from_str::<Value>(&text) else {
        return;
    };
    if let Some(obj) = v.as_object_mut() {
        obj.insert("platform".to_string(), Value::String(platform.to_string()));
        let _ = write_atomically(&path, &v.to_string());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The Inspector opens `idealyst dev --inspect`'s app by this id, and
    /// discovery names apps by their registration's file stem: the two
    /// must agree.
    /// A registration dir that can't be created (here: its parent is a
    /// file) is an error naming the dir — the relay surfaces it instead of
    /// serving an app no MCP server can find.
    #[test]
    fn a_registration_dir_that_cannot_be_created_names_the_dir() {
        let root = std::env::temp_dir().join(format!("relay_blocked_reg_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join(".idealyst"), "not a dir").unwrap();
        let dir = root.join(".idealyst").join("apps");
        let id = Identity { name: "todo".into(), bundle_id: None, project_root: None };
        let err = format!("{:#}", write_registration(&dir, 1, &id, false).unwrap_err());
        assert!(err.contains(&dir.display().to_string()), "{err}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// REGRESSION #3597: a registration is replaced whole, never truncated
    /// and then written, so discovery never reads it empty; and the
    /// rewrite leaves nothing beside it.
    #[test]
    fn regression_3597_a_registration_is_replaced_in_one_step() {
        let dir = std::env::temp_dir().join(format!("relay_atomic_reg_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let id = Identity { name: "lumiboard".into(), bundle_id: None, project_root: None };
        let path = write_registration(&dir, 4910, &id, false).unwrap();
        // A reader holding the old file keeps reading it whole: the rewrite
        // is a new file renamed over it, not the old one cut short.
        let mut held = std::fs::File::open(&path).unwrap();
        write_atomically(&path, r#"{"port":4910,"platform":"web"}"#).unwrap();
        let mut old = String::new();
        std::io::Read::read_to_string(&mut held, &mut old).unwrap();
        assert_eq!(serde_json::from_str::<Value>(&old).unwrap()["name"], "lumiboard", "{old}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), r#"{"port":4910,"platform":"web"}"#);
        let names: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(names, [path.file_name().unwrap()], "no temporary file left");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A bare `cargo test` of a suite drove the app an `idealyst test` run
    /// had launched, interleaving its steps with the run's (Android:
    /// "count stayed 0" after a tap, a greeting already "Hello, Ada").
    /// Discovery can only skip that app if both registrations say whose
    /// it is.
    #[test]
    fn regression_an_idealyst_test_sessions_registrations_say_it_is_under_test() {
        let root = std::env::temp_dir().join(format!("relay_under_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let id = Identity { name: "todo".into(), bundle_id: None, project_root: Some("/p".into()) };
        let read = |p: &Path| serde_json::from_str::<Value>(&std::fs::read_to_string(p).unwrap()).unwrap();

        let reg = write_registration(&root.join("apps"), 7, &id, true).unwrap();
        let project = write_project_registration(&root.join("robot.json"), 7, &id, true).unwrap();
        for p in [&reg, &project] {
            let v = read(p);
            assert_eq!(v["under_test"], json!(true), "{v}");
            assert_eq!(v["port"], json!(7), "{v}");
        }

        // Any other session's registration has the shape it always had.
        std::fs::remove_file(&reg).unwrap();
        let plain = write_registration(&root.join("apps"), 7, &id, false).unwrap();
        assert!(read(&plain).get("under_test").is_none());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn app_id_is_the_registration_file_stem() {
        let handle = |reg_path| RelayHandle {
            ws_addr: "127.0.0.1:1".parse().unwrap(),
            tcp_addr: "127.0.0.1:2".parse().unwrap(),
            reg_path,
            project_reg_path: None,
            registration_errors: Vec::new(),
            inner: Arc::new(Inner {
                allowed_origins: Vec::new(),
                app_outbound: Mutex::new(None),
                app_session: AtomicU64::new(0),
                pending: Mutex::new(HashMap::new()),
        secondary_expected: AtomicU64::new(0),
                subscribers: Mutex::new(Vec::new()),
                next_id: AtomicU64::new(1),
                app_subscribed: AtomicBool::new(false),
                app_label: "app".into(),
                screenshot_dir: None,
                reg_path: Mutex::new(None),
                apps: Mutex::new(Vec::new()),
                on_apps: None,
                nonces: Mutex::new(HashMap::new()),
                backgrounded: Mutex::new(std::collections::HashSet::new()),
                cdp_profiles_dir: None,
                relaunch: None,
                runner: Mutex::new(None),
                held: cdp::HeldSessions::default(),
            }),
        };
        // Paths that don't exist: Drop's remove_file is a no-op.
        let registered = handle(Some(PathBuf::from("/nonexistent/.idealyst/apps/My-App-4242.json")));
        assert_eq!(registered.app_id().as_deref(), Some("My-App-4242"));
        assert_eq!(handle(None).app_id(), None);
    }

    /// #4248: a page from any site could dial the app side, become the
    /// default app and read and answer every forwarded verb. Who may dial
    /// in, as "Who may dial in" says.
    #[test]
    fn regression_only_loopback_lan_and_allowed_pages_dial_in_as_apps() {
        let none: &[String] = &[];
        // A native app's client sends no Origin.
        assert!(may_dial(None, Some("127.0.0.1:9719"), none));
        // Pages on loopback, through the splice or at the relay's own port.
        assert!(may_dial(Some("http://localhost:3100"), Some("localhost:3100"), none));
        assert!(may_dial(Some("http://localhost:3100"), Some("127.0.0.1:35109"), none));
        assert!(may_dial(Some("http://127.0.0.1:8080"), Some("127.0.0.1:35109"), none));
        assert!(may_dial(Some("http://[::1]:8080"), Some("[::1]:8080"), none));
        assert!(may_dial(Some("http://app.localhost:8080"), Some("app.localhost:8080"), none));
        // A phone on the LAN, or an emulator's alias for the host, through
        // the splice.
        assert!(may_dial(Some("http://192.168.1.5:8080"), Some("192.168.1.5:8080"), none));
        assert!(may_dial(Some("http://10.0.2.2:8080"), Some("10.0.2.2:8080"), none));
        // Another site's page, at the relay's port or through the splice.
        assert!(!may_dial(Some("https://evil.test"), Some("127.0.0.1:35109"), none));
        assert!(!may_dial(Some("https://evil.test"), Some("localhost:3100"), none));
        // DNS rebinding: a name that resolves here, Origin and Host agreeing.
        assert!(!may_dial(Some("http://rebind.evil.test:3100"), Some("rebind.evil.test:3100"), none));
        // Another machine's page on the LAN.
        assert!(!may_dial(Some("http://192.168.1.66"), Some("192.168.1.5:8080"), none));
        assert!(!may_dial(Some("http://192.168.1.66"), Some("127.0.0.1:35109"), none));
        // Names that only look like loopback.
        assert!(!may_dial(Some("http://localhost.evil.test"), Some("localhost:3100"), none));
        assert!(!may_dial(Some("http://127.0.0.1.evil.test"), Some("127.0.0.1:3100"), none));
        // An opaque origin: a sandboxed frame, a `file:` page.
        assert!(!may_dial(Some("null"), Some("127.0.0.1:35109"), none));
        // Listed in the environment, exactly.
        let allowed = allowed_origins_from(Some(" https://Box-3100.app.github.dev/ , ,https://x.test:8443"));
        assert_eq!(allowed, ["https://box-3100.app.github.dev", "https://x.test:8443"]);
        assert!(may_dial(Some("https://box-3100.app.github.dev"), Some("box-3100.app.github.dev"), &allowed));
        assert!(!may_dial(Some("https://box-3101.app.github.dev"), Some("box-3101.app.github.dev"), &allowed));
        assert!(!may_dial(Some("http://x.test:8443"), Some("x.test:8443"), &allowed), "not the other scheme");
    }
}
