//! The running `idealyst dev` sessions of this machine, and the way into
//! each one.
//!
//! Every session — one a person started in a terminal, or one `idealyst
//! mcp`'s `run_dev` started for an agent — writes a [`SessionEntry`] to
//! `~/.idealyst/dev-sessions/<pid>.json` ([`registry_dir`]) and removes it
//! when it exits. The entry names the session's project, its log, its
//! event stream, and its CONTROL endpoint: a loopback HTTP server the
//! session runs that answers
//!
//! - `GET /status` — the session as JSON: this entry (without the token)
//!   and its current state as the events that describe it (the same
//!   snapshot `/__idealyst/events` opens with);
//! - `POST /rebuild` — the panel's `r`: every watcher of the session
//!   rebuilds, or under `--no-watch` applies the saves it queued.
//!
//! Every request carries `Authorization: Bearer <token>` ([`request`]
//! sends it). A web page can reach any loopback port, so the endpoint
//! refuses a request without the token, and one that carries an `Origin`
//! header at all: only a local process that can read this user's entry
//! file (written owner-only) can drive the session.
//!
//! A session that crashed leaves its entry behind; a reader checks the
//! pid before trusting one. `idealyst mcp` and every `idealyst dev` starting
//! delete the entries of dead processes.
//!
//! A session inside a container registers in the CONTAINER's home, out of
//! a host tool's sight. With its ports pinned in `dev.toml` (`control_port`,
//! `events_port`) and forwarded, it also writes its entry to
//! `<project>/.idealyst/dev-session.json` ([`PROJECT_ENTRY`]), which the
//! host sees through the shared project directory, with
//! [`SessionEntry::container`] set.
//!
//! One project directory has at most one session: its sessions would
//! share a target directory, a `dev.log` and a metrics file, and two
//! cargo builds racing in one target directory fail in ways that read as
//! a broken release. `idealyst dev` refuses to start beside a live entry
//! for its directory ([`in_dir`]).

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

/// The entry format's version. A reader skips an entry of another one.
pub const ENTRY_VERSION: u32 = 1;

/// One running session. See the module docs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct SessionEntry {
    pub version: u32,
    /// The `idealyst dev` process.
    pub pid: u32,
    /// The project directory.
    pub dir: String,
    /// The app's name (its manifest's `[app] name`).
    pub app: String,
    /// The platforms it runs (`web`, `ios`, …).
    pub targets: Vec<String>,
    /// Local mode (the default): each platform builds the app itself,
    /// rather than streaming from a runtime-server host
    /// (`--runtime-server`).
    pub local: bool,
    /// `--no-watch`: saves wait for a rebuild request.
    pub no_watch: bool,
    /// Additive web hot patches are armed: `--experimental-build` or
    /// `--experimental-web-additive`.
    pub experimental_build: bool,
    /// Unix seconds.
    pub started_at: u64,
    /// The `idealyst` that runs it.
    pub cli_version: String,
    /// The session log (`dev.log`).
    pub log_file: Option<String>,
    /// Its event stream (`/__idealyst/events`, server-sent events).
    pub events_url: Option<String>,
    /// Its control endpoint, `http://127.0.0.1:<port>`.
    pub control_url: String,
    /// The bearer token every control request carries.
    pub token: String,
    /// Who started it: [`LAUNCHED_BY_MCP`] for `idealyst mcp`'s `run_dev`
    /// (or whatever else a launcher put in [`LAUNCHED_BY_ENV`]),
    /// [`LAUNCHED_BY_USER`] for a command typed at a terminal, and
    /// [`LAUNCHED_BY_UNKNOWN`] when neither can be told — a script,
    /// `nohup`, an agent's shell.
    pub launched_by: String,
    /// The pid of the process that launched it on someone's behalf
    /// ([`LAUNCHER_PID_ENV`]): the `idealyst mcp` whose `run_dev` started
    /// it. A launcher that is gone left the session without an owner, and
    /// the next `idealyst mcp` may treat it as its own. `None` for a
    /// person's session, and in the entry of a session from before the
    /// field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launcher_pid: Option<u32>,
    /// Its watchers announce [`crate::DevEvent::WatcherReady`] once they
    /// take saves. False in the entry of a session from before the event,
    /// whose watchers never send it — a consumer must not wait for it then.
    #[serde(default)]
    pub reports_watcher_ready: bool,
    /// The key of an isolated session (`idealyst dev --isolated <key>`),
    /// which runs beside the directory's own session with its own target
    /// dir, staging, log and lock. `None` for the directory's own session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub isolated: Option<String>,
    /// It runs inside a container (a devcontainer). Its `pid` and paths
    /// are the container's: a reader on the host finds it through the
    /// project directory ([`PROJECT_ENTRY`]) and reaches it through the
    /// forwarded control port, and cannot stop it by signal.
    #[serde(default)]
    pub container: bool,
}

/// The entry of a session running in a container, as it also writes it
/// into `<project>/.idealyst/` — the directory the container shares with
/// its host — when its control port is pinned (`control_port` in
/// `dev.toml`). Owner-only, like the registry's: it holds the token.
pub const PROJECT_ENTRY: &str = "dev-session.json";

/// Set by whatever starts `idealyst dev` on someone's behalf, to say so
/// in the session's entry: `idealyst mcp` sets it to `mcp`.
pub const LAUNCHED_BY_ENV: &str = "IDEALYST_DEV_LAUNCHED_BY";

/// [`SessionEntry::launched_by`] of a session `idealyst mcp` started.
pub const LAUNCHED_BY_MCP: &str = "mcp";
/// [`SessionEntry::launched_by`] of a session `idealyst test` started for
/// its suite. Its robot relay marks the app's registration `under_test`, so
/// nothing that discovers apps on its own drives it beside the suite.
pub const LAUNCHED_BY_TEST: &str = "test";
/// [`SessionEntry::launched_by`] of a session typed at a terminal.
pub const LAUNCHED_BY_USER: &str = "user";
/// [`SessionEntry::launched_by`] when the launcher said nothing and the
/// session has no terminal: a script, `nohup`, or an agent's shell.
pub const LAUNCHED_BY_UNKNOWN: &str = "unknown";

/// Set beside [`LAUNCHED_BY_ENV`] to the launcher's own pid, recorded as
/// [`SessionEntry::launcher_pid`].
pub const LAUNCHER_PID_ENV: &str = "IDEALYST_DEV_LAUNCHER_PID";

impl SessionEntry {
    /// An entry for `pid`'s session of `dir`, reachable at `control_url`
    /// with `token`. The rest is filled in by the caller, field by field.
    pub fn new(pid: u32, dir: impl Into<String>, control_url: impl Into<String>, token: impl Into<String>) -> Self {
        Self {
            version: ENTRY_VERSION,
            pid,
            dir: dir.into(),
            app: String::new(),
            targets: Vec::new(),
            local: false,
            no_watch: false,
            experimental_build: false,
            started_at: 0,
            cli_version: String::new(),
            log_file: None,
            events_url: None,
            control_url: control_url.into(),
            token: token.into(),
            launched_by: LAUNCHED_BY_USER.into(),
            launcher_pid: None,
            reports_watcher_ready: false,
            isolated: None,
            container: false,
        }
    }

    /// This entry as `GET /status` shows it: the token left out.
    pub fn public(&self) -> serde_json::Value {
        let mut v = serde_json::to_value(self).unwrap_or_default();
        if let Some(o) = v.as_object_mut() {
            o.remove("token");
        }
        v
    }
}

/// `~/.idealyst/dev-sessions`. `None` without a home directory.
pub fn registry_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".idealyst").join("dev-sessions"))
}

/// Where `pid`'s entry lives in `dir`.
pub fn entry_path(dir: &Path, pid: u32) -> PathBuf {
    dir.join(format!("{pid}.json"))
}

/// Write `entry` into `dir`, readable by its owner only (it holds the
/// token), replacing any entry of the same pid. Returns the file.
pub fn write(dir: &Path, entry: &SessionEntry) -> std::io::Result<PathBuf> {
    write_at(&entry_path(dir, entry.pid), entry)
}

/// Write `entry` to `path`, owner-only — [`write`]'s file, or a project's
/// [`PROJECT_ENTRY`].
pub fn write_at(path: &Path, entry: &SessionEntry) -> std::io::Result<PathBuf> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let path = path.to_path_buf();
    let tmp = path.with_extension("json.tmp");
    let json = serde_json::to_vec_pretty(entry).map_err(std::io::Error::other)?;
    {
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts.open(&tmp)?;
        f.write_all(&json)?;
    }
    std::fs::rename(&tmp, &path)?;
    Ok(path)
}

/// Every entry in `dir` of this format version, with its file. Dead
/// sessions included: the reader decides (see the module docs).
pub fn read_all(dir: &Path) -> Vec<(PathBuf, SessionEntry)> {
    let Ok(read) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut out: Vec<(PathBuf, SessionEntry)> = read
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("json"))
        .filter_map(|p| {
            let entry: SessionEntry = serde_json::from_slice(&std::fs::read(&p).ok()?).ok()?;
            (entry.version == ENTRY_VERSION).then_some((p, entry))
        })
        .collect();
    out.sort_by_key(|(_, e)| (e.started_at, e.pid));
    out
}

/// The entry among `entries` whose session runs in `dir`, the paths
/// compared canonicalized (a symlinked checkout or a trailing `/` is the
/// same project). Whether its process is alive is the caller's to check,
/// as for every entry.
///
/// The directory's own session: an isolated one (`--isolated`) runs
/// beside it and is not "the session of `dir`" — see [`in_dir_keyed`].
pub fn in_dir<'a>(entries: &'a [SessionEntry], dir: &Path) -> Option<&'a SessionEntry> {
    in_dir_keyed(entries, dir, None)
}

/// [`in_dir`] for the session with isolation key `isolated` (`None`: the
/// directory's own session). Two sessions of one directory conflict only
/// when their keys are equal.
pub fn in_dir_keyed<'a>(entries: &'a [SessionEntry], dir: &Path, isolated: Option<&str>) -> Option<&'a SessionEntry> {
    let canonical = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let want = canonical(dir);
    entries
        .iter()
        .find(|e| e.isolated.as_deref() == isolated && canonical(Path::new(&e.dir)) == want)
}

/// One request to a session's control endpoint: `method` `path` with the
/// session's token. Returns the status code and the body. `timeout`
/// bounds connecting and each read and write.
pub fn request(entry: &SessionEntry, method: &str, path: &str, timeout: Duration) -> std::io::Result<(u16, String)> {
    let authority = entry
        .control_url
        .strip_prefix("http://")
        .ok_or_else(|| std::io::Error::other(format!("not an http control url: {}", entry.control_url)))?
        .trim_end_matches('/');
    let addr = std::net::ToSocketAddrs::to_socket_addrs(authority)?
        .next()
        .ok_or_else(|| std::io::Error::other(format!("no address for {authority}")))?;
    let mut stream = std::net::TcpStream::connect_timeout(&addr, timeout)?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;
    write!(
        stream,
        "{method} {path} HTTP/1.1\r\nHost: {authority}\r\nAuthorization: Bearer {}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        entry.token
    )?;
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw)?;
    let text = String::from_utf8_lossy(&raw);
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
    let status = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|c| c.parse().ok())
        .ok_or_else(|| std::io::Error::other("no HTTP status line in the reply"))?;
    Ok((status, body.to_string()))
}

/// How often [`run_check`] asks whether a check has finished.
pub const CHECK_POLL: Duration = Duration::from_millis(200);

/// How a check request ended, for a caller that waited.
#[derive(Debug, Clone, PartialEq)]
pub enum CheckAnswer {
    /// `GET /check/<n>`'s body with `done: true`.
    Done(serde_json::Value),
    /// Past `wait`: `GET /check/<n>`'s body with `done: false`.
    Running(serde_json::Value),
}

/// Ask `entry`'s session to check (`POST /check`, `tests` naming a crate whose
/// test harness to compile), and wait up to `wait` for every target it went
/// to. Refusals and a session that stops answering are `Err`, in words.
pub fn run_check(entry: &SessionEntry, tests: Option<&str>, wait: Duration) -> Result<CheckAnswer, String> {
    let timeout = Duration::from_secs(5);
    let unreachable = |e: std::io::Error| {
        format!("the session (pid {}) did not answer on {}: {e}", entry.pid, entry.control_url)
    };
    let path = match tests {
        Some(krate) => format!("/check?tests={krate}"),
        None => "/check".to_string(),
    };
    let (code, body) = request(entry, "POST", &path, timeout).map_err(unreachable)?;
    let asked: serde_json::Value = serde_json::from_str(&body).unwrap_or(serde_json::Value::Null);
    match code {
        200..=299 => {}
        // An endpoint from before checks answers its route list.
        404 => {
            return Err(format!(
                "the session (pid {}, idealyst {}) cannot check: it is older than `POST /check`. Restart it",
                entry.pid, entry.cli_version
            ))
        }
        _ => {
            let why = asked["error"].as_str().unwrap_or(&body);
            return Err(format!("the session (pid {}) refused the check: {why}", entry.pid));
        }
    }
    let n = asked["request"].as_u64().ok_or_else(|| format!("the session's answer names no check: {body}"))?;
    let deadline = std::time::Instant::now() + wait;
    loop {
        let (code, body) = request(entry, "GET", &format!("/check/{n}"), timeout).map_err(unreachable)?;
        if code != 200 {
            return Err(format!("the session (pid {}) answered {code} for check {n}: {body}", entry.pid));
        }
        let state: serde_json::Value = serde_json::from_str(&body).map_err(|e| format!("{e}: {body}"))?;
        if state["done"].as_bool() == Some(true) {
            return Ok(CheckAnswer::Done(state));
        }
        if std::time::Instant::now() >= deadline {
            return Ok(CheckAnswer::Running(state));
        }
        std::thread::sleep(CHECK_POLL);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_entry_round_trips_and_its_status_view_hides_the_token() {
        let dir = std::env::temp_dir().join(format!("idealyst-sessions-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut e = SessionEntry::new(4242, "/w/app", "http://127.0.0.1:9", "secret");
        e.app = "app".into();
        e.no_watch = true;
        let path = write(&dir, &e).unwrap();
        assert_eq!(path, entry_path(&dir, 4242));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }
        assert_eq!(read_all(&dir), vec![(path.clone(), e.clone())]);
        let public = e.public();
        assert!(public.get("token").is_none());
        assert_eq!(public["no_watch"], true);
        // Another version's entry is not ours to read.
        std::fs::write(dir.join("1.json"), r#"{"version":99,"pid":1}"#).unwrap();
        assert_eq!(read_all(&dir).len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An entry from before `launcher_pid` still reads, as a session with
    /// no recorded launcher.
    #[test]
    fn an_entry_without_a_launcher_pid_reads_as_none() {
        let mut e = SessionEntry::new(4242, "/w/app", "http://127.0.0.1:9", "secret");
        e.launched_by = "mcp".into();
        let mut v = serde_json::to_value(&e).unwrap();
        assert!(v.get("launcher_pid").is_none(), "not written when unknown");
        v.as_object_mut().unwrap().remove("launcher_pid");
        assert_eq!(serde_json::from_value::<SessionEntry>(v).unwrap().launcher_pid, None);
        e.launcher_pid = Some(77);
        let back: SessionEntry = serde_json::from_value(serde_json::to_value(&e).unwrap()).unwrap();
        assert_eq!(back.launcher_pid, Some(77));
    }

    /// A project's session is found by its directory however the path is
    /// spelled.
    #[test]
    fn a_session_is_found_by_its_directory_however_it_is_spelled() {
        let root = std::env::temp_dir().join(format!("idealyst-in-dir-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let app = root.join("app");
        std::fs::create_dir_all(&app).unwrap();
        std::fs::create_dir_all(root.join("other")).unwrap();
        let entries = vec![
            SessionEntry::new(1, root.join("other").display().to_string(), "http://127.0.0.1:9", "t"),
            SessionEntry::new(2, format!("{}/", app.display()), "http://127.0.0.1:9", "t"),
        ];
        assert_eq!(in_dir(&entries, &app).map(|e| e.pid), Some(2));
        assert_eq!(in_dir(&entries, &root.join("other/../app")).map(|e| e.pid), Some(2));
        #[cfg(unix)]
        {
            let link = root.join("link");
            std::os::unix::fs::symlink(&app, &link).unwrap();
            assert_eq!(in_dir(&entries, &link).map(|e| e.pid), Some(2));
        }
        assert_eq!(in_dir(&entries, &root), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// An isolated session of a directory (`--isolated <key>`) is not the
    /// directory's own session, and conflicts only with one of its key.
    #[test]
    fn an_isolated_session_is_keyed_apart_from_its_directorys_own() {
        let root = std::env::temp_dir().join(format!("idealyst-in-dir-keyed-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let mut isolated = SessionEntry::new(1, root.display().to_string(), "http://127.0.0.1:9", "t");
        isolated.isolated = Some("test".into());
        let entries = vec![isolated];
        assert_eq!(in_dir(&entries, &root), None, "an isolated session is not the directory's own");
        assert_eq!(in_dir_keyed(&entries, &root, Some("test")).map(|e| e.pid), Some(1));
        assert_eq!(in_dir_keyed(&entries, &root, Some("other")), None);
        let back: SessionEntry = serde_json::from_value(serde_json::to_value(&entries[0]).unwrap()).unwrap();
        assert_eq!(back.isolated.as_deref(), Some("test"));
        let plain = serde_json::to_value(SessionEntry::new(2, "/w", "http://127.0.0.1:9", "t")).unwrap();
        assert!(plain.get("isolated").is_none(), "not written for the directory's own session");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_request_carries_the_token_and_returns_status_and_body() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let mut req = Vec::new();
            let mut buf = [0u8; 256];
            while !req.windows(4).any(|w| w == b"\r\n\r\n") {
                let n = s.read(&mut buf).unwrap();
                req.extend_from_slice(&buf[..n]);
            }
            s.write_all(b"HTTP/1.1 202 Accepted\r\nContent-Length: 2\r\n\r\nok").unwrap();
            s.shutdown(std::net::Shutdown::Write).unwrap();
            String::from_utf8_lossy(&req).into_owned()
        });
        let e = SessionEntry::new(1, "/w", format!("http://127.0.0.1:{port}"), "tok");
        let (status, body) = request(&e, "POST", "/rebuild", Duration::from_secs(5)).unwrap();
        assert_eq!((status, body.as_str()), (202, "ok"));
        let req = server.join().unwrap();
        assert!(req.starts_with("POST /rebuild HTTP/1.1\r\n"), "{req}");
        assert!(req.contains("Authorization: Bearer tok\r\n"), "{req}");
    }
}
