//! The `idealyst dev` session's reporting: where its events go.
//!
//! Every line the dev loop prints is a [`dev_events::DevEvent`] emitted
//! through one session [`Reporter`], installed process-wide
//! ([`dev_events::install_global`]) so code with no handle threaded to it
//! reaches the same sinks. [`start`] decides the sinks:
//!
//! - the terminal: plain lines on stderr ([`Ui::Plain`], the default and
//!   the only choice when stderr is not a TTY), or the interactive panel
//!   ([`Ui::Panel`], `--interactive` / `IDEALYST_DEV_UI=panel`), which
//!   drains a [`dev_events::Queue`] on its own frame clock;
//! - the session log, `target/idealyst/<app>/dev.log`, in every mode:
//!   every event with its session time, including the facts a plain
//!   terminal never showed (page acks, stage boundaries) — so nothing is
//!   lost when the panel hides verbose output;
//! - JSON lines, when asked (`--events json` to stdout, `--events-file
//!   <path>`): the hook for editors and tools.
//!
//! [`dlog`] is the CLI's own log call, kept as a thin emitter so the
//! launchers' many `dlog!` call sites read as they always did.

use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use dev_events::{DevEvent, Envelope, JsonLines, PlainLines, Queue, Reporter, Sink, Verbosity};

/// How the terminal shows the session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ui {
    /// Plain lines on stderr: what `idealyst dev` has always printed.
    Plain,
    /// The interactive panel (`dev-tui`).
    Panel,
}

/// The env override for the terminal UI: `panel` or `plain`.
pub const UI_ENV: &str = "IDEALYST_DEV_UI";

/// Decide the terminal UI, for `idealyst dev` and `idealyst test`. The flag
/// and the env var ask; the env var wins in both directions. `refuse` is why
/// the caller can't open a panel here (no terminal, say), and is returned for
/// the one line that says so when a panel was asked for.
pub fn resolve_ui(flag: bool, env: Option<&str>, refuse: Option<&'static str>) -> (Ui, Option<&'static str>) {
    let asked = match env.map(str::trim) {
        Some("panel") => true,
        Some("plain") => false,
        _ => flag,
    };
    match (asked, refuse) {
        (false, _) => (Ui::Plain, None),
        (true, Some(why)) => (Ui::Plain, Some(why)),
        (true, None) => (Ui::Panel, None),
    }
}

/// Why `idealyst dev` can't open its panel: it needs stderr to be a TTY
/// (piped runs, CI and the MCP dev-runner keep plain lines) and must not
/// share the terminal with a `--terminal` app.
pub fn dev_refusal(stderr_is_tty: bool, terminal_target: bool) -> Option<&'static str> {
    if !stderr_is_tty {
        Some("stderr is not a TTY")
    } else if terminal_target {
        Some("the --terminal target needs the terminal")
    } else {
        None
    }
}

/// A running session's reporting.
pub struct Session {
    pub reporter: Reporter,
    /// What the panel drains, in [`Ui::Panel`].
    pub panel: Option<Queue>,
    /// Every sink but the terminal's, to keep when the panel closes.
    others: Vec<Arc<dyn Sink>>,
}

impl Session {
    /// The panel has given the terminal back: plain lines on stderr from
    /// here on (the teardown lines, and anything a still-running thread
    /// says on the way out), the other sinks unchanged.
    pub fn panel_closed(&self) {
        let mut sinks: Vec<Arc<dyn Sink>> = vec![Arc::new(PlainLines::stderr())];
        sinks.extend(self.others.iter().cloned());
        self.reporter.set_sinks(sinks);
    }
}

/// Where JSON events go.
#[derive(Debug, Clone, Default)]
pub struct EventsOut {
    /// `--events json`: JSON lines on stdout.
    pub stdout: bool,
    /// `--events-file <path>`.
    pub file: Option<PathBuf>,
}

/// Writes the full-stack server PROCESS's own output — every
/// `output{source: server}` line — to `server.log`, apart from the dev
/// loop's lines. Created (truncated) when the session starts, like the
/// session log beside it.
pub struct ServerLog {
    out: Mutex<std::io::BufWriter<std::fs::File>>,
}

impl ServerLog {
    pub fn create(path: &Path) -> std::io::Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        Ok(Self { out: Mutex::new(std::io::BufWriter::new(std::fs::File::create(path)?)) })
    }
}

impl Sink for ServerLog {
    fn emit(&self, envelope: &dev_events::Envelope) {
        let DevEvent::Output { source, line, .. } = &envelope.event else { return };
        if source != dev_events::SERVER_OUTPUT_SOURCE {
            return;
        }
        if let Ok(mut out) = self.out.lock() {
            use std::io::Write;
            let _ = writeln!(out, "{}", dev_events::plain::strip_ansi(line));
            // Per line: someone is tailing it.
            let _ = out.flush();
        }
    }
}

/// Build the session reporter with its sinks and install it
/// process-wide. `log_path` is created (truncated) for this session.
pub fn start(ui: Ui, log_path: &Path, events: &EventsOut) -> anyhow::Result<Session> {
    let reporter = Reporter::new();
    let panel = match ui {
        Ui::Plain => {
            reporter.add_sink(Arc::new(PlainLines::stderr()));
            None
        }
        Ui::Panel => {
            let q = Queue::new();
            reporter.add_sink(Arc::new(q.clone()));
            Some(q)
        }
    };
    let mut others: Vec<Arc<dyn Sink>> = vec![Arc::new(CheckBoard)];
    match open_log(log_path) {
        Ok(file) => others.push(Arc::new(PlainLines::new(file, Verbosity::Verbose))),
        // The log is a convenience; a session that cannot write it still
        // runs, and says so.
        Err(e) => reporter.warn(
            "dev",
            format!("cannot write the session log {}: {e}", log_path.display()),
        ),
    }
    if events.stdout {
        anyhow::ensure!(
            ui == Ui::Plain,
            "--events json writes to stdout, which the interactive panel paints on; \
             use --events-file <path> with the panel"
        );
        others.push(Arc::new(JsonLines::stdout()));
    }
    if let Some(path) = &events.file {
        let sink = JsonLines::file(path).map_err(|e| {
            anyhow::anyhow!("cannot write the events file {}: {e}", path.display())
        })?;
        others.push(Arc::new(sink));
    }
    // The session's event stream for HTTP subscribers (`/__idealyst/events`
    // on every dev server, and on its own port — see `serve_events`).
    let broadcast = dev_events::broadcast::Broadcast::new();
    others.push(broadcast.clone());
    let _ = BROADCAST.set(broadcast);
    for sink in &others {
        reporter.add_sink(sink.clone());
    }
    // First wins: a process runs one dev session.
    dev_events::install_global(reporter.clone());
    Ok(Session { reporter, panel, others })
}

static BROADCAST: OnceLock<Arc<dev_events::broadcast::Broadcast>> = OnceLock::new();

/// The session's event stream, once [`start`] has run.
pub fn session_events() -> Option<Arc<dev_events::broadcast::Broadcast>> {
    BROADCAST.get().cloned()
}

/// Serve session events and write the bound URL to `.idealyst/events.url`
/// (under `isolated/<key>/` for an isolated session).
pub fn serve_events(project_dir: &Path, pinned: Option<u16>, in_container: bool) -> Option<String> {
    start_events(project_dir, pinned, in_container, session_events()?)
}

fn start_events(
    project_dir: &Path,
    pinned: Option<u16>,
    in_container: bool,
    events: Arc<dev_events::broadcast::Broadcast>,
) -> Option<String> {
    let host = if pinned.is_some_and(|port| port != 0) && in_container {
        "0.0.0.0"
    } else {
        "127.0.0.1"
    };
    let requested = pinned.unwrap_or(0);
    let bind = || -> Result<tiny_http::Server, Box<dyn std::error::Error + Send + Sync>> {
        if host == "0.0.0.0" {
            // On macOS an existing loopback listener can shadow a wildcard
            // bind. Check the advertised address before taking the pin.
            drop(std::net::TcpListener::bind(("127.0.0.1", requested))?);
        }
        tiny_http::Server::http((host, requested))
    };
    let server = match bind() {
        Ok(server) => server,
        Err(e) if requested != 0 => {
            let server = match tiny_http::Server::http(("127.0.0.1", 0)) {
                Ok(server) => server,
                Err(fallback) => {
                    dev_events::global().warn("dev", format!(
                        "cannot bind the events stream on {host}:{requested} ({e}) or on a random loopback port ({fallback})"
                    ));
                    return None;
                }
            };
            let bound = server.server_addr();
            dev_events::global().warn("dev", format!(
                "cannot bind the events stream on {host}:{requested} ({e}); using {bound}"
            ));
            server
        }
        Err(e) => {
            dev_events::global().warn("dev", format!("cannot bind the events stream: {e}"));
            return None;
        }
    };
    let port = server.server_addr().to_ip()?.port();
    let url = format!("http://127.0.0.1:{port}{}", dev_http::EVENTS_URL);
    std::thread::Builder::new()
        .name("dev-events-http".into())
        .spawn(move || dev_http::serve_bound_events(server, events))
        .ok()?;
    let file = crate::cmd::dev::project_state_dir(project_dir).join("events.url");
    if let Some(parent) = file.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Err(e) = std::fs::write(&file, format!("{url}\n")) {
        dlog("dev", format!("could not write {}: {e}", file.display()));
    }
    emit(DevEvent::ServerReady {
        target: "session".into(),
        kind: dev_events::ServerKind::Events,
        url: url.clone(),
    });
    Some(url)
}

#[cfg(test)]
#[test]
fn regression_busy_events_port_publishes_a_working_loopback_url() {
    use std::io::{BufRead, BufReader, Write};
    use std::net::{TcpListener, TcpStream};
    use std::time::Duration;

    let occupied = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = occupied.local_addr().unwrap().port();
    let dir = tempfile::tempdir().unwrap();
    let url = start_events(dir.path(), Some(port), true, dev_events::broadcast::Broadcast::new()).unwrap();
    let authority = url.strip_prefix("http://").unwrap().strip_suffix(dev_http::EVENTS_URL).unwrap();
    assert!(authority.starts_with("127.0.0.1:"));
    assert_ne!(authority, format!("127.0.0.1:{port}"));
    assert_eq!(std::fs::read_to_string(dir.path().join(".idealyst/events.url")).unwrap().trim(), url);

    let mut stream = TcpStream::connect(authority).unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    write!(stream, "GET {} HTTP/1.1\r\nHost: {authority}\r\n\r\n", dev_http::EVENTS_URL).unwrap();
    let mut status = String::new();
    BufReader::new(stream).read_line(&mut status).unwrap();
    assert!(status.starts_with("HTTP/1.1 200"), "{status}");
}

/// Wire a page-facing reload signal into the session: pages get the
/// build state (`dev-state`) and the event stream (`/__idealyst/events`)
/// through it, their acks come back as events, and the panel's rebuild
/// key reaches its watcher.
pub fn attach_signal(signal: &Arc<dev_reload::ReloadSignal>) {
    let reporter = dev_events::global();
    // What the session already said that a page shows — its
    // `session_started` above all, which names a full-stack session's
    // server — is emitted before any signal exists. Seeded first, then
    // live: a page connecting later is sent it in its snapshot.
    if let Some(events) = session_events() {
        seed_page_state(signal, &events.subscribe().snapshot);
    }
    reporter.subscribe(Box::new(dev_reload::PageSink::new(signal.clone())));
    signal.report_acks_to(reporter);
    let checker = signal.clone();
    register_checker("web", Arc::new(move |n, tests| tests.is_none() && checker.request_check(n)));
    if let Some(events) = session_events() {
        signal.serve_events(events);
    }
    register_rebuild(signal.clone());
}

/// Push the page's projection ([`dev_events::page::wants`]) of a session
/// snapshot's events into `signal`, in order.
fn seed_page_state(signal: &dev_reload::ReloadSignal, snapshot: &[Arc<str>]) {
    for line in snapshot {
        let Ok(envelope) = serde_json::from_str::<dev_events::Envelope>(line) else { continue };
        if dev_events::page::wants(&envelope.event) {
            signal.push_dev_state(&envelope);
        }
    }
}

/// The session log, opened for append so the fd-2 fallback (see
/// `cmd::dev`'s `StderrToLog`) and this sink interleave whole lines
/// instead of overwriting each other.
pub fn open_log(path: &Path) -> std::io::Result<std::fs::File> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    // Truncate once for the new session, then append.
    std::fs::File::create(path)?;
    std::fs::OpenOptions::new().append(true).open(path)
}

/// Whether stderr is a terminal.
pub fn stderr_is_tty() -> bool {
    std::io::stderr().is_terminal()
}

/// Emit a CLI log line, `[tag] message` in plain output.
pub fn dlog(tag: &str, message: impl AsRef<str>) {
    dev_events::global().log(tag, message.as_ref());
}

/// Emit an event on the session reporter.
pub fn emit(event: DevEvent) {
    dev_events::global().emit(event);
}

/// One way to ask a watcher to rebuild, for session request `n`: `true`
/// when the watcher took the request.
type Rebuilder = Arc<dyn Fn(u64) -> bool + Send + Sync>;

/// The session's rebuild triggers, each with the event target its
/// watcher reports as — one per watcher that can rebuild on request: the
/// web bundle's loop, a full-stack server's watcher, the icon watcher,
/// the runtime-server host. The panel's `r` and the session's control
/// endpoint fire them all.
fn rebuilders() -> &'static Mutex<Vec<(String, Rebuilder)>> {
    static R: OnceLock<Mutex<Vec<(String, Rebuilder)>>> = OnceLock::new();
    R.get_or_init(Default::default)
}

/// Register a watcher's signal as the web bundle's rebuild target.
pub fn register_rebuild(signal: Arc<dev_reload::ReloadSignal>) {
    register_rebuilder("web", Arc::new(move |n| signal.request_rebuild_numbered(n)));
}

/// Register any rebuild target (see [`Rebuilder`]) under the event target
/// its watcher reports as.
pub fn register_rebuilder(target: &str, rebuild: Rebuilder) {
    if let Ok(mut r) = rebuilders().lock() {
        r.push((target.to_string(), rebuild));
    }
}

/// `idealyst dev --no-watch`: every watcher of the session queues saves
/// until a rebuild request applies them. Set once, before any watcher
/// starts.
static NO_WATCH: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn set_no_watch(on: bool) {
    NO_WATCH.store(on, std::sync::atomic::Ordering::SeqCst);
}

/// Whether this session runs `--no-watch` ([`set_no_watch`]).
pub fn no_watch() -> bool {
    NO_WATCH.load(std::sync::atomic::Ordering::SeqCst)
}

/// A rebuild request, as [`request_rebuild`] made it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Requested {
    /// Numbers the request within the session, from 1.
    pub request: u64,
    /// The targets whose watchers took it.
    pub targets: Vec<String>,
}

/// Ask every registered watcher to rebuild — or, under `--no-watch`,
/// to apply what it has queued — and announce the request
/// ([`DevEvent::RebuildRequested`]) to the targets that took it. Each
/// reports the work that applies it ([`DevEvent::RebuildTaken`]).
pub fn request_rebuild() -> Requested {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let request = NEXT.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let requested = Requested { request, targets: send_request(&rebuilders(), request) };
    if requested.targets.is_empty() {
        dlog("dev", "rebuild requested, but no watcher is running yet (--no-build, or its first build has not finished)");
    } else {
        emit(DevEvent::RebuildRequested { request, targets: requested.targets.clone() });
    }
    requested
}

/// Send request `n` to every rebuilder; the targets that took it.
fn send_request(rebuilders: &Mutex<Vec<(String, Rebuilder)>>, n: u64) -> Vec<String> {
    let mut targets: Vec<String> = rebuilders
        .lock()
        .map(|r| r.iter().filter(|(_, rebuild)| rebuild(n)).map(|(t, _)| t.clone()).collect())
        .unwrap_or_default();
    targets.dedup();
    targets
}

/// One way to ask a watcher to check, for check `n`, with the crate whose test
/// harness to compile: `true` when the watcher took it. A target that cannot
/// do what is asked (the web bundle compiling a host test harness) says no.
pub type Checker = Arc<dyn Fn(u64, Option<&str>) -> bool + Send + Sync>;

/// The session's check triggers, as [`rebuilders`] holds its rebuild triggers.
fn checkers() -> &'static Mutex<Vec<(String, Checker)>> {
    static C: OnceLock<Mutex<Vec<(String, Checker)>>> = OnceLock::new();
    C.get_or_init(Default::default)
}

/// Register a watcher that can check, under the event target it reports as.
pub fn register_checker(target: &str, check: Checker) {
    if let Ok(mut c) = checkers().lock() {
        c.push((target.to_string(), check));
    }
}

/// A check request, as [`request_check`] made it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckRequested {
    /// Numbers the check within the session, from 1: its own series, so a
    /// check never moves the rebuild requests' numbering.
    pub request: u64,
    /// The targets whose watchers took it.
    pub targets: Vec<String>,
    /// Watchers of the session this check does not cover.
    pub unchecked: Vec<String>,
}

/// What a check's targets have reported so far.
#[derive(Default)]
struct CheckState {
    targets: Vec<String>,
    unchecked: Vec<String>,
    reports: std::collections::BTreeMap<String, dev_events::CheckReport>,
}

/// How many finished checks stay readable.
const KEPT_CHECKS: usize = 32;

fn check_board() -> &'static Mutex<std::collections::BTreeMap<u64, CheckState>> {
    static B: OnceLock<Mutex<std::collections::BTreeMap<u64, CheckState>>> = OnceLock::new();
    B.get_or_init(Default::default)
}

/// Files each [`DevEvent::CheckFinished`] where `GET /check/<n>` reads it.
struct CheckBoard;

impl Sink for CheckBoard {
    fn emit(&self, envelope: &Envelope) {
        if let DevEvent::CheckFinished { target, report } = &envelope.event {
            if let Ok(mut board) = check_board().lock() {
                file_report(&mut board, target, report.clone());
            }
        }
    }
}

fn file_report(board: &mut std::collections::BTreeMap<u64, CheckState>, target: &str, report: dev_events::CheckReport) {
    board.entry(report.request).or_default().reports.insert(target.to_string(), report);
    while board.len() > KEPT_CHECKS {
        board.pop_first();
    }
}

/// Ask every watcher that can to check what is on disk. Nothing is applied;
/// each reports [`DevEvent::CheckFinished`]. `tests` names a crate whose test
/// harness to compile instead.
pub fn request_check(tests: Option<&str>) -> CheckRequested {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let request = NEXT.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let rebuilder_targets: Vec<String> =
        rebuilders().lock().map(|r| r.iter().map(|(t, _)| t.clone()).collect()).unwrap_or_default();
    // Filed before it is sent: a target can finish before this returns.
    let mut board = check_board().lock().unwrap_or_else(|p| p.into_inner());
    let requested = send_check(checkers(), &rebuilder_targets, request, tests);
    let state = board.entry(request).or_default();
    state.targets = requested.targets.clone();
    state.unchecked = requested.unchecked.clone();
    requested
}

/// Send check `n` to every checker. A rebuild target with no checker (the
/// runtime-server host) is reported as not covered, except the icon watcher,
/// which compiles nothing.
fn send_check(
    checkers: &Mutex<Vec<(String, Checker)>>,
    rebuilder_targets: &[String],
    n: u64,
    tests: Option<&str>,
) -> CheckRequested {
    let mut targets: Vec<String> = checkers
        .lock()
        .map(|c| c.iter().filter(|(_, check)| check(n, tests)).map(|(t, _)| t.clone()).collect())
        .unwrap_or_default();
    targets.dedup();
    let mut unchecked: Vec<String> =
        rebuilder_targets.iter().filter(|t| *t != "icon" && !targets.contains(t)).cloned().collect();
    unchecked.dedup();
    CheckRequested { request: n, targets, unchecked }
}

/// Check `n`'s state, for `GET /check/<n>`: `None` when this session has no
/// such check. `done` when every target that took it has reported, `ok` when
/// all of those passed too.
pub fn check_state(n: u64) -> Option<serde_json::Value> {
    let board = check_board().lock().unwrap_or_else(|p| p.into_inner());
    board.get(&n).map(|state| check_state_json(n, state))
}

fn check_state_json(n: u64, state: &CheckState) -> serde_json::Value {
    let done = state.targets.iter().all(|t| state.reports.contains_key(t));
    serde_json::json!({
        "request": n,
        "targets": state.targets,
        "unchecked": state.unchecked,
        "done": done,
        "ok": done && state.reports.values().all(|r| r.ok),
        "reports": state.reports,
    })
}

/// The newest checks, oldest first, for `GET /status`.
pub fn recent_checks() -> Vec<serde_json::Value> {
    let board = check_board().lock().unwrap_or_else(|p| p.into_inner());
    let skip = board.len().saturating_sub(3);
    board.iter().skip(skip).map(|(n, state)| check_state_json(*n, state)).collect()
}

/// `dlog!("tag", "fmt {}", arg)` — shorthand for the common
/// `format!`-then-`dlog` pattern.
#[macro_export]
macro_rules! dlog {
    ($tag:expr, $($arg:tt)*) => {
        $crate::dev_log::dlog($tag, format!($($arg)*))
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(request: u64, ok: bool) -> dev_events::CheckReport {
        dev_events::CheckReport { request, ok, compiled: vec![], errors: vec![], failure: None, tests: None, ms: 1 }
    }

    /// A check is done only when every target that took it has reported, and
    /// one failing target fails the check; `ok` is never true before `done`,
    /// so a caller reading it early cannot take it for a pass.
    #[test]
    fn a_check_is_done_when_every_target_reported_and_ok_when_all_passed() {
        let mut board = std::collections::BTreeMap::new();
        board.insert(1, CheckState { targets: vec!["web".into(), "server".into()], ..CheckState::default() });
        let read = |board: &std::collections::BTreeMap<u64, CheckState>| check_state_json(1, &board[&1]);
        assert_eq!(read(&board)["done"], false);
        assert_eq!(read(&board)["ok"], false);
        file_report(&mut board, "web", report(1, true));
        assert_eq!(read(&board)["done"], false, "the server has not reported");
        assert_eq!(read(&board)["ok"], false);
        file_report(&mut board, "server", report(1, false));
        assert_eq!(read(&board)["done"], true);
        assert_eq!(read(&board)["ok"], false, "the server failed");
        assert_eq!(read(&board)["reports"]["web"]["ok"], true);
    }

    #[test]
    fn the_board_keeps_the_newest_checks() {
        let mut board = std::collections::BTreeMap::new();
        for n in 1..=(KEPT_CHECKS as u64 + 5) {
            file_report(&mut board, "web", report(n, true));
        }
        assert_eq!(board.len(), KEPT_CHECKS);
        assert!(!board.contains_key(&1));
    }

    /// A target with no checker is named as not covered: "passed" must not
    /// read as covering a target nothing compiled. The icon watcher compiles
    /// nothing, so it is not one. A checker that declines is not covered either.
    #[test]
    fn a_check_names_what_it_did_not_cover() {
        let checkers: Mutex<Vec<(String, Checker)>> = Mutex::new(vec![
            ("web".into(), Arc::new(|_, tests: Option<&str>| tests.is_none())),
            ("server".into(), Arc::new(|_, _| true)),
        ]);
        let rebuilders = ["web".to_string(), "server".to_string(), "icon".to_string(), "sidecar".to_string()];
        let all = send_check(&checkers, &rebuilders, 5, None);
        assert_eq!(all.request, 5);
        assert_eq!(all.targets, ["web", "server"]);
        assert_eq!(all.unchecked, ["sidecar"]);
        let tests = send_check(&checkers, &rebuilders, 6, Some("shared"));
        assert_eq!(tests.targets, ["server"]);
        assert_eq!(tests.unchecked, ["web", "sidecar"]);
    }

    /// A request names the targets whose watchers took it, so a wait on
    /// it does not wait for one that is gone; every taker gets the same
    /// number.
    #[test]
    fn a_rebuild_request_names_the_targets_that_took_it() {
        let got = Arc::new(Mutex::new(Vec::new()));
        let taker = |target: &'static str, took: bool| -> (String, Rebuilder) {
            let got = got.clone();
            (target.into(), Arc::new(move |n| {
                got.lock().unwrap().push((target, n));
                took
            }))
        };
        let r = Mutex::new(vec![taker("web", true), taker("server", false), taker("icon", true)]);
        assert_eq!(send_request(&r, 7), vec!["web".to_string(), "icon".to_string()]);
        assert_eq!(*got.lock().unwrap(), vec![("web", 7), ("server", 7), ("icon", 7)]);
    }

    #[test]
    fn plain_is_the_default_and_the_panel_needs_a_tty() {
        let ui = |flag, env, tty, terminal| resolve_ui(flag, env, dev_refusal(tty, terminal));
        assert_eq!(ui(false, None, true, false), (Ui::Plain, None));
        assert_eq!(ui(true, None, true, false), (Ui::Panel, None));
        assert_eq!(ui(true, None, false, false), (Ui::Plain, Some("stderr is not a TTY")));
        assert_eq!(ui(true, None, true, true), (Ui::Plain, Some("the --terminal target needs the terminal")));
    }

    #[test]
    fn the_env_override_wins_over_the_flag_both_ways() {
        assert_eq!(resolve_ui(false, Some("panel"), None).0, Ui::Panel);
        assert_eq!(resolve_ui(true, Some("plain"), None), (Ui::Plain, None));
        // Anything else leaves the flag in charge.
        assert_eq!(resolve_ui(true, Some("fancy"), None).0, Ui::Panel);
        // And the env var cannot force a panel where one can't open.
        let refused = Some("stdin is not a terminal");
        assert_eq!(resolve_ui(false, Some("panel"), refused), (Ui::Plain, refused));
        // Nobody asked: nothing to say.
        assert_eq!(resolve_ui(false, None, refused), (Ui::Plain, None));
    }

    #[test]
    fn json_on_stdout_is_refused_under_the_panel() {
        let dir = tempfile::tempdir().unwrap();
        let events = EventsOut { stdout: true, file: None };
        let err = start(Ui::Panel, &dir.path().join("dev.log"), &events).err().unwrap();
        assert!(err.to_string().contains("--events-file"), "{err}");
    }

    /// Regression (the full-stack E2E caught it): the page's snapshot never
    /// had `session_started` — it is emitted before the page-facing signal
    /// exists — so a page could not learn the session's server from it.
    /// The signal is seeded with what the session already said.
    #[test]
    fn regression_a_page_snapshot_starts_with_the_session_line() {
        let r = Reporter::new();
        let broadcast = dev_events::broadcast::Broadcast::new();
        r.add_sink(broadcast.clone());
        r.emit(DevEvent::SessionStarted {
            app: "CrewForge".into(),
            targets: vec!["web".into()],
            mode: dev_events::Mode::Local,
            hot_tier: dev_events::HotTier::Armed,
            log_file: None,
            server: Some(dev_events::SessionServer::named("crewforge-server")),
        });
        r.emit(DevEvent::ServerReady {
            target: "session".into(),
            kind: dev_events::ServerKind::Events,
            url: "http://127.0.0.1:1/__idealyst/events".into(),
        });
        let signal = dev_reload::ReloadSignal::new();
        seed_page_state(&signal, &broadcast.subscribe().snapshot);
        let (states, _) = signal.dev_state_snapshot();
        assert_eq!(states.len(), 1, "{states:?}");
        assert!(states[0].contains(r#""type":"session_started""#) && states[0].contains("crewforge-server"));
    }

    /// The server process's output goes to server.log and nothing else
    /// does — its build's cargo lines are the dev loop's.
    #[test]
    fn server_log_holds_the_server_process_output_only() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("target/idealyst/app/server.log");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "last session's output\n").unwrap();
        let log = Arc::new(ServerLog::create(&path).unwrap());
        let r = Reporter::new();
        r.add_sink(log);
        r.target_output(dev_events::SERVER_TARGET, dev_events::SERVER_OUTPUT_SOURCE, "\x1b[32mGET / 200\x1b[0m");
        r.target_output(dev_events::SERVER_TARGET, "cargo", "   Compiling crewforge-server");
        r.log("dev web", "server rebuilt → restarting on port 3100");
        r.target_output(dev_events::SERVER_TARGET, dev_events::SERVER_OUTPUT_SOURCE, "GET /api/me 200");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "GET / 200\nGET /api/me 200\n", "truncated per session, server lines only, no colour");
    }

    #[test]
    fn the_session_log_and_the_events_file_both_receive_every_event() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("t/idealyst/app/dev.log");
        let json = dir.path().join("events.jsonl");
        let s = start(Ui::Panel, &log, &EventsOut { stdout: false, file: Some(json.clone()) })
            .unwrap();
        s.reporter.log("dev web", "hello");
        s.reporter.emit(DevEvent::PageAck {
            target: "web".into(),
            ack: dev_events::PageAck::Connected { gen: 1 },
        });
        let text = std::fs::read_to_string(&log).unwrap();
        assert!(text.contains("[dev web] hello"), "{text}");
        assert!(text.contains("[web page] connected (gen 1)"), "{text}");
        assert_eq!(std::fs::read_to_string(&json).unwrap().lines().count(), 2);
        assert_eq!(s.panel.unwrap().len(), 2, "the panel sees them too");
    }
}
