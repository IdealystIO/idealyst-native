//! The live preview: the design studio and the stock renderer served on
//! 127.0.0.1, with a design pushed to it each time its files change (started
//! by the first model tool result, or `design-mcp serve`).
//!
//! One server per project: the first model tool call starts it, or finds
//! the one another design-mcp (or `design-mcp serve`) already runs for the
//! same project through `.idealyst/design-preview.url` ([`ensure`]).
//!
//! Routes:
//! - `/`: the studio (`studio/index.html`, the design-studio web app).
//! - the release's other static files (`render.html`, `pkg/…`,
//!   `vocabulary.json`, `studio/…`, and the drop page `index.html`), as
//!   [`browser::serve`] serves them to headless Chromium.
//! - `/live`: `{"kit", "root", "models": [{"path", "kind"}]}`: the design
//!   files under the project, and the project's canonical directory, which
//!   is how [`serves`] tells this project's server from another's.
//! - `/live/project`: a `text/event-stream` of `models` events, data
//!   `{"models", "written"}`: the list (first event, and whenever it
//!   changes) and the files written since the last event, which the studio
//!   follows.
//! - `/live/events?path=<file>`: a `text/event-stream`. A `revision` event's
//!   data is `{"revision", "path", "source"}`, where `source` is the upload
//!   [`DesignService::stock_source`] builds (what `design_preview` draws). A
//!   `problem` event's data is `{"revision", "path", "error"}`: why the files
//!   can't be drawn now (unreadable JSON, a missing screen, a failed check).
//!   The first event describes the files as they are; each later one, a
//!   change. A problem never ends the stream, so the next good save draws.
//!
//! Each event stream polls the modification time and length of the files
//! its design reads ([`DesignService::source_files`]), so an edit is seen
//! whether `design_edit` or another editor wrote it. Polling needs no
//! platform watcher and costs one `stat` per file per [`POLL`]; a design
//! is a handful of files.

use std::io::Write as _;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use anyhow::{Context, Result};
use design_model::stock;
use serde_json::{json, Value as Json};
use tiny_http::{Header, Response, Server};

use crate::browser;
use crate::service::DesignService;

/// The port a new preview asks for first, so a browser tab left open
/// finds the server again after the MCP server restarts. Taken (another
/// session serves), it falls back to any free port.
pub const DEFAULT_PORT: u16 = 4390;

/// How often an event stream looks at its files' timestamps.
const POLL: Duration = Duration::from_millis(200);

/// How long an event stream stays silent before it writes a comment line:
/// a write to a closed browser tab fails, which ends the stream's thread.
const HEARTBEAT: Duration = Duration::from_secs(15);

/// The most design files `/live` lists, and how deep it looks for them.
const MAX_LISTED: usize = 500;
const MAX_LIST_DEPTH: usize = 4;

/// A running live preview server. Dropping it stops the server and every
/// event stream within one [`POLL`].
pub struct Live {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
}

impl Drop for Live {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Live {
    /// The installed stock page, as [`Live::start`] serves it.
    pub fn assets() -> Result<PathBuf> {
        browser::assets()?
            .canonicalize()
            .context("install the preview assets beside design-mcp (crates/design/README.md, Stock web preview)")
    }

    /// Serve `service`'s project and the page in `assets` on 127.0.0.1 at
    /// `port` (default [`DEFAULT_PORT`]); with `fallback`, a taken port gives
    /// way to a free one. Only loopback is bound: the page reads project files.
    pub fn start(service: DesignService, assets: PathBuf, port: Option<u16>, fallback: bool) -> Result<Live> {
        let port = port.unwrap_or(DEFAULT_PORT);
        let server = match Server::http(("127.0.0.1", port)) {
            Ok(server) => server,
            Err(_) if fallback && port != 0 => Server::http("127.0.0.1:0").map_err(|e| anyhow::anyhow!("{e}"))?,
            Err(e) => anyhow::bail!("cannot listen on 127.0.0.1:{port}: {e}"),
        };
        let addr = server.server_addr().to_ip().context("a TCP listener")?;
        let stop = Arc::new(AtomicBool::new(false));
        let site = Arc::new(Site { service, assets, port: addr.port(), stop: stop.clone() });
        std::thread::Builder::new().name("design-live".into()).spawn(move || {
            while !site.stop.load(Ordering::Relaxed) {
                if let Ok(Some(request)) = server.recv_timeout(POLL) {
                    let site = site.clone();
                    // An event stream holds its thread for the tab's life.
                    let _ = std::thread::Builder::new().name("design-live-request".into()).spawn(move || site.answer(request));
                }
            }
        })?;
        Ok(Live { addr, stop })
    }

    pub fn port(&self) -> u16 {
        self.addr.port()
    }

    /// The studio's address, opening `path` when given (`#<path>`).
    pub fn url(&self, path: Option<&str>) -> String {
        page_url(&format!("http://127.0.0.1:{}/", self.port()), path)
    }
}

struct Site {
    service: DesignService,
    assets: PathBuf,
    port: u16,
    stop: Arc<AtomicBool>,
}

impl Site {
    fn answer(&self, request: tiny_http::Request) {
        // A page on another site can point a name it controls at 127.0.0.1
        // (DNS rebinding) and read the answers as same-origin. Its requests
        // still carry its own name as Host, so only our own names pass.
        let host = request.headers().iter().find(|h| h.field.equiv("Host")).map(|h| h.value.as_str().to_owned());
        let allowed = [format!("127.0.0.1:{}", self.port), format!("localhost:{}", self.port)];
        if !host.is_some_and(|h| allowed.contains(&h)) {
            let _ = request.respond(Response::from_string("wrong Host").with_status_code(403));
            return;
        }
        let url = request.url().to_owned();
        let (route, query) = url.split_once('?').unwrap_or((&url, ""));
        match route {
            "/live" => {
                let root = self.service.stock_root().map(|r| r.display().to_string()).unwrap_or_default();
                let body = json!({"kit": stock::KIT, "root": root, "models": self.models()}).to_string();
                let _ = request.respond(Response::from_string(body).with_header(json_header()));
            }
            "/live/project" => self.stream(request, |site| {
                let mut watch = ProjectWatch::new(site.service.stock_root().ok());
                move || watch.poll()
            }),
            "/" => browser::serve_file(&self.assets, &self.assets.join("studio/index.html"), request),
            "/live/events" => {
                let path = query_param(query, "path").unwrap_or_default();
                self.stream(request, |site| {
                    let mut watch = Watch::new(site.service.clone(), path);
                    move || watch.poll()
                });
            }
            _ => browser::serve(&self.assets, request),
        }
    }

    /// The design files under the project: JSON of kind screen, component
    /// or app, skipping hidden directories, `target` and `node_modules`.
    fn models(&self) -> Vec<Json> {
        let Ok(root) = self.service.stock_root() else { return Vec::new() };
        let mut found = Vec::new();
        list_models(&root, &mut found);
        found
    }

    /// Answer with an event stream fed by the poller `make` builds: each
    /// [`POLL`] it is asked for the next event, until the tab goes away or
    /// the server stops.
    fn stream<P: FnMut() -> Option<(&'static str, String)>>(&self, request: tiny_http::Request, make: impl FnOnce(&Site) -> P) {
        let mut out = request.into_writer();
        let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: keep-alive\r\n\r\n";
        if out.write_all(head.as_bytes()).and_then(|_| out.flush()).is_err() {
            return;
        }
        let mut poll = make(self);
        let mut quiet = Instant::now();
        while !self.stop.load(Ordering::Relaxed) {
            let wrote = match poll() {
                Some((name, data)) => write!(out, "event: {name}\ndata: {data}\n\n"),
                None if quiet.elapsed() >= HEARTBEAT => write!(out, ": still here\n\n"),
                None => {
                    std::thread::sleep(POLL);
                    continue;
                }
            };
            if wrote.and_then(|_| out.flush()).is_err() {
                return;
            }
            quiet = Instant::now();
        }
    }
}

/// The studio at `base`, opening `path` when given.
pub fn page_url(base: &str, path: Option<&str>) -> String {
    match path {
        Some(path) => format!("{base}#{}", query_escape(path)),
        None => base.to_owned(),
    }
}

/// One file's change marker: modification time and length, or `None` while
/// it can't be read.
type Stamp = Option<(SystemTime, u64)>;

fn stamp(files: &[PathBuf]) -> Vec<(PathBuf, Stamp)> {
    files
        .iter()
        .map(|f| (f.clone(), std::fs::metadata(f).ok().and_then(|m| Some((m.modified().ok()?, m.len())))))
        .collect()
}

/// What one design's event stream has sent, and the files it depends on.
pub(crate) struct Watch {
    service: DesignService,
    path: String,
    seen: Vec<(PathBuf, Stamp)>,
    /// A change seen on the last poll, drawn once the files hold still for
    /// one more: a save caught halfway (truncated, then written) would
    /// otherwise flash a JSON error.
    settling: Option<Vec<(PathBuf, Stamp)>>,
    sent: Option<Json>,
    revision: u64,
}

impl Watch {
    pub(crate) fn new(service: DesignService, path: String) -> Self {
        Watch { service, path, seen: Vec::new(), settling: None, sent: None, revision: 0 }
    }

    /// The next event to send, as (event name, data), or `None` when nothing
    /// changed since the last one.
    pub(crate) fn poll(&mut self) -> Option<(&'static str, String)> {
        // Stamp before reading: a write that lands during the read changes
        // the stamp again, so the next poll reads it.
        let now = stamp(&self.service.source_files(&self.path));
        if self.sent.is_some() {
            if now == self.seen {
                self.settling = None;
                return None;
            }
            if self.settling.as_ref() != Some(&now) {
                self.settling = Some(now);
                return None;
            }
        }
        self.settling = None;
        self.seen = now;
        let body = match snapshot(&self.service, &self.path) {
            Ok(source) => json!({"source": source}),
            Err(error) => json!({"error": error}),
        };
        // A save that leaves the design as it was (a touch, a no-op edit)
        // sends nothing.
        if self.sent.as_ref() == Some(&body) {
            return None;
        }
        self.sent = Some(body.clone());
        self.revision += 1;
        let name = if body.get("source").is_some() { "revision" } else { "problem" };
        let mut data = body;
        data["revision"] = json!(self.revision);
        data["path"] = json!(self.path);
        Some((name, data.to_string()))
    }
}

/// The kind `/live/project` gives a design file that no longer parses.
const UNREADABLE: &str = "unreadable";

/// The upload for `path`, checked as the page checks it before drawing, or
/// why it can't be drawn.
fn snapshot(service: &DesignService, path: &str) -> Result<String, String> {
    if path.is_empty() {
        return Err("no design file chosen".into());
    }
    if service.file(path).is_ok_and(|f| !f.exists()) {
        return Err(format!("{path} no longer exists (deleted or moved)"));
    }
    let source = service.stock_source(path, false).map_err(|e| format!("{e:#}"))?;
    let vocab = service.stock_vocab().map_err(|e| format!("{e:#}"))?;
    let (app, models) = stock::open(&source)?;
    for (i, model) in models.iter().enumerate() {
        if let Err(e) = stock::check(model, &vocab, false, &Default::default()) {
            let file = app.as_ref().map_or(path, |a| a.routes[i].screen.as_str());
            return Err(format!("{file}: {e}"));
        }
    }
    Ok(source)
}

/// The JSON files under `dir` a design could be (`target`, `node_modules`
/// and hidden directories skipped), as (relative path, file, stamp).
fn json_files(root: &Path, dir: &Path, depth: usize, found: &mut Vec<(String, PathBuf, Stamp)>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<_> = entries.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        if found.len() >= MAX_LISTED {
            return;
        }
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let path = entry.path();
        let Ok(kind) = entry.file_type() else { continue };
        if kind.is_dir() {
            if depth < MAX_LIST_DEPTH && !name.starts_with('.') && name != "target" && name != "node_modules" {
                json_files(root, &path, depth + 1, found);
            }
            continue;
        }
        let Ok(meta) = entry.metadata() else { continue };
        if !kind.is_file() || !name.ends_with(".json") || meta.len() > stock::MAX_BYTES as u64 {
            continue;
        }
        let Ok(relative) = path.strip_prefix(root) else { continue };
        let relative = relative.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/");
        let stamp = meta.modified().ok().map(|m| (m, meta.len()));
        found.push((relative, path, stamp));
    }
}

/// A file's design kind (`screen`, `component` or `app`), `unreadable`
/// for a file that looks like a design (under a `design` directory, or
/// named `*.screen.json`, `*.app.json`, `*.component.json`) but doesn't
/// parse, so a save that broke it stays in the list; `None` for other JSON.
fn model_kind(file: &Path) -> Option<String> {
    let text = std::fs::read_to_string(file).ok()?;
    let Ok(value) = serde_json::from_str::<Json>(&text) else {
        let name = file.file_name()?.to_string_lossy();
        let named = [".screen.json", ".app.json", ".component.json"].iter().any(|s| name.ends_with(s));
        let in_design = file.parent().and_then(|d| d.file_name()).is_some_and(|d| d == "design");
        return (named || in_design).then(|| UNREADABLE.to_owned());
    };
    match value["kind"].as_str()? {
        kind @ ("screen" | "component" | "app") => Some(kind.to_owned()),
        _ => None,
    }
}

fn list_models(root: &Path, found: &mut Vec<Json>) {
    let mut files = Vec::new();
    json_files(root, root, 0, &mut files);
    for (relative, file, _) in files {
        if let Some(kind) = model_kind(&file) {
            found.push(json!({"path": relative, "kind": kind}));
        }
    }
}

/// What one project stream has sent: each JSON file's stamp and kind.
struct ProjectWatch {
    root: Option<PathBuf>,
    known: std::collections::BTreeMap<String, (Stamp, Option<String>)>,
    started: bool,
    last_poll: Option<Instant>,
}

/// How often a project stream rescans the project: a directory walk costs
/// more than one design's `stat`s.
const PROJECT_POLL: Duration = Duration::from_millis(500);

impl ProjectWatch {
    fn new(root: Option<PathBuf>) -> Self {
        ProjectWatch { root, known: Default::default(), started: false, last_poll: None }
    }

    fn poll(&mut self) -> Option<(&'static str, String)> {
        if self.last_poll.is_some_and(|t| t.elapsed() < PROJECT_POLL) {
            return None;
        }
        self.last_poll = Some(Instant::now());
        let root = self.root.as_ref()?;
        let mut files = Vec::new();
        json_files(root, root, 0, &mut files);
        let mut next = std::collections::BTreeMap::new();
        let mut written = Vec::new();
        for (relative, file, stamp) in files {
            let kind = match self.known.get(&relative) {
                Some((seen, kind)) if *seen == stamp => kind.clone(),
                previous => {
                    let kind = model_kind(&file);
                    if self.started && kind.is_some() && previous.map_or(true, |(seen, _)| *seen != stamp) {
                        written.push(relative.clone());
                    }
                    kind
                }
            };
            next.insert(relative, (stamp, kind));
        }
        let listed = |m: &std::collections::BTreeMap<String, (Stamp, Option<String>)>| {
            m.iter().filter_map(|(p, (_, k))| Some((p.clone(), k.clone()?))).collect::<Vec<_>>()
        };
        let changed = !self.started || listed(&self.known) != listed(&next);
        self.known = next;
        self.started = true;
        if !changed && written.is_empty() {
            return None;
        }
        let models: Vec<Json> = listed(&self.known).into_iter().map(|(path, kind)| json!({"path": path, "kind": kind})).collect();
        Some(("models", json!({"models": models, "written": written}).to_string()))
    }
}

/// `<project>/.idealyst/design-preview.url`: the running preview's address,
/// kept where `idealyst dev` keeps `events.url`.
pub fn url_file(root: &Path) -> PathBuf {
    root.join(".idealyst").join("design-preview.url")
}

/// Whether the server at `base` (`http://127.0.0.1:<port>/`) is a live
/// preview of the project at `root`.
pub fn serves(base: &str, root: &Path) -> bool {
    let Some(authority) = base.strip_prefix("http://").map(|r| r.trim_end_matches('/')) else { return false };
    let Ok(addr) = authority.parse::<SocketAddr>() else { return false };
    let Ok(stream) = std::net::TcpStream::connect_timeout(&addr, PROBE_TIMEOUT) else { return false };
    let _ = stream.set_read_timeout(Some(PROBE_TIMEOUT));
    if write!(&stream, "GET /live HTTP/1.1\r\nHost: {authority}\r\nConnection: close\r\n\r\n").is_err() {
        return false;
    }
    let mut answer = String::new();
    let _ = std::io::Read::read_to_string(&mut &stream, &mut answer);
    let Some((_, body)) = answer.split_once("\r\n\r\n") else { return false };
    serde_json::from_str::<Json>(body).is_ok_and(|v| v["root"].as_str() == Some(&root.display().to_string()))
}

/// How long [`serves`] waits on a port that may hold anything.
const PROBE_TIMEOUT: Duration = Duration::from_millis(500);

/// The port in a recorded URL.
fn port_of(url: &str) -> Option<u16> {
    url.trim().strip_prefix("http://127.0.0.1:")?.trim_end_matches('/').parse().ok()
}

/// This project's preview: the one the URL file names when it still
/// answers for this project, else a new server (on `port`, the recorded
/// port, or [`DEFAULT_PORT`], whichever comes first, or any free port
/// unless `port` was asked for), recorded in the URL file. Returns its
/// base URL, and the server when this call started it (the caller keeps
/// it running).
pub fn ensure(service: &DesignService, assets: PathBuf, port: Option<u16>) -> Result<(String, Option<Live>)> {
    let root = service.stock_root()?;
    let file = url_file(&root);
    let recorded = std::fs::read_to_string(&file).ok().map(|s| s.trim().to_owned());
    if let Some(url) = recorded.as_deref().filter(|url| serves(url, &root)) {
        return Ok((url.to_owned(), None));
    }
    let preferred = port.or_else(|| recorded.as_deref().and_then(port_of)).unwrap_or(DEFAULT_PORT);
    let live = match Live::start(service.clone(), assets.clone(), Some(preferred), false) {
        Ok(live) => live,
        Err(error) => {
            // Taken: maybe by this project's server, started meanwhile by
            // another session that hasn't written the file yet.
            let url = format!("http://127.0.0.1:{preferred}/");
            if serves(&url, &root) {
                return Ok((url, None));
            }
            if port.is_some() {
                return Err(error);
            }
            Live::start(service.clone(), assets, Some(0), false)?
        }
    };
    let url = live.url(None);
    let dir = file.parent().expect("a file in .idealyst");
    if !dir.exists() {
        std::fs::create_dir_all(dir)?;
        // The directory is a cache: keep it out of the project's history.
        std::fs::write(dir.join(".gitignore"), "*\n")?;
    }
    std::fs::write(&file, format!("{url}\n"))?;
    Ok((url, Some(live)))
}

fn json_header() -> Header {
    Header::from_bytes("Content-Type", "application/json").expect("a valid header")
}

/// `name`'s value in a URL query, percent-decoded.
fn query_param(query: &str, name: &str) -> Option<String> {
    query.split('&').find_map(|pair| {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        (key == name).then(|| percent_decode(value))
    })
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < bytes.len() => match std::str::from_utf8(&bytes[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok()) {
                Some(b) => {
                    out.push(b);
                    i += 3;
                    continue;
                }
                None => out.push(b'%'),
            },
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `text` safe inside a URL query value.
fn query_escape(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' => (b as char).to_string(),
            b => format!("%{b:02X}"),
        })
        .collect()
}

/// Read one server-sent event from `reader`: (event name, data).
#[cfg(test)]
fn read_event(reader: &mut impl std::io::BufRead) -> Result<(String, Json)> {
    let (mut name, mut data) = (String::new(), String::new());
    loop {
        let mut line = String::new();
        anyhow::ensure!(reader.read_line(&mut line)? > 0, "the stream ended");
        let line = line.trim_end_matches(['\r', '\n']);
        if line.is_empty() {
            if !data.is_empty() {
                return Ok((name, serde_json::from_str(&data)?));
            }
            continue;
        }
        if let Some(v) = line.strip_prefix("event: ") {
            name = v.into();
        } else if let Some(v) = line.strip_prefix("data: ") {
            data += v;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead as _, BufReader, Read as _};
    use std::net::TcpStream;

    fn kit_vocabulary() -> design_model::Vocabulary {
        let mut v = design_model::Vocabulary::parse(include_str!("../../live/web/tests/settings.vocabulary.json")).unwrap();
        v.crates.insert("idea_ui".into(), stock::KIT.into());
        v
    }

    /// design-host's settings fixture, targeted at the installed kit.
    fn settings(title: &str) -> String {
        let mut model: Json = serde_json::from_str(include_str!("../../host/tests/fixtures/settings_kit.screen.json")).unwrap();
        model["format"] = json!(2);
        model["kit"] = json!(stock::KIT);
        // Distinct names: an app's screens each generate their own module.
        model["name"] = json!(format!("{}Screen", title.replace(' ', "")));
        let text = model.to_string();
        assert!(text.contains("\"Settings\""), "the fixture's title");
        text.replacen("\"Settings\"", &format!("{title:?}"), 1)
    }

    struct Project {
        dir: tempfile::TempDir,
        live: Live,
    }

    impl Project {
        fn new(files: &[(&str, String)]) -> Project {
            let dir = tempfile::tempdir().unwrap();
            for (path, body) in files {
                let file = dir.path().join(path);
                std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                std::fs::write(file, body).unwrap();
            }
            let service = DesignService::with_vocab(dir.path().to_owned(), kit_vocabulary());
            let live = Live::start(service, dir.path().to_owned(), Some(0), false).unwrap();
            Project { dir, live }
        }

        fn write(&self, path: &str, body: &str) {
            // A save in the same second with the same length still differs
            // in modification time on APFS and ext4 (nanosecond stamps); the
            // sleep keeps coarser file systems honest too.
            std::thread::sleep(Duration::from_millis(20));
            std::fs::write(self.dir.path().join(path), body).unwrap();
        }

        fn request(&self, target: &str, host: Option<&str>) -> TcpStream {
            let stream = TcpStream::connect(("127.0.0.1", self.live.port())).unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
            let host = host.map_or_else(|| format!("127.0.0.1:{}", self.live.port()), str::to_owned);
            write!(&stream, "GET {target} HTTP/1.1\r\nHost: {host}\r\n\r\n").unwrap();
            stream
        }

        fn events(&self, path: &str) -> BufReader<TcpStream> {
            self.events_at(&format!("/live/events?path={}", query_escape(path)))
        }

        fn events_at(&self, target: &str) -> BufReader<TcpStream> {
            let mut reader = BufReader::new(self.request(target, None));
            let mut status = String::new();
            reader.read_line(&mut status).unwrap();
            assert!(status.starts_with("HTTP/1.1 200"), "{status}");
            reader
        }
    }

    fn saved_models(event: &Json) -> Vec<String> {
        let (_, models) = stock::open(event["source"].as_str().unwrap()).unwrap();
        models.iter().map(|m| m.save()).collect()
    }

    #[test]
    fn serve_pushes_a_revision_when_the_screen_file_changes() -> Result<()> {
        let project = Project::new(&[("design/settings.screen.json", settings("Settings"))]);
        let mut events = project.events("design/settings.screen.json");
        let (name, first) = read_event(&mut events)?;
        assert_eq!(name, "revision");
        assert_eq!(first["revision"], 1);
        assert_eq!(first["path"], "design/settings.screen.json");
        assert!(saved_models(&first)[0].contains("\"Settings\""));

        project.write("design/settings.screen.json", &settings("Preferences"));
        let (name, second) = read_event(&mut events)?;
        assert_eq!(name, "revision");
        assert_eq!(second["revision"], 2);
        assert!(saved_models(&second)[0].contains("\"Preferences\""));
        Ok(())
    }

    #[test]
    fn serve_assembles_an_app_from_its_route_screens() -> Result<()> {
        let app = json!({"format":2,"kit":stock::KIT,"kind":"app","name":"Workspace","navigator":"swap","routes":[
            {"id":"general","path":"/","label":"General","screen":"design/general.screen.json"},
            {"id":"alerts","path":"/alerts","label":"Alerts","screen":"design/alerts.screen.json"}]});
        let project = Project::new(&[
            ("design/workspace.app.json", app.to_string()),
            ("design/general.screen.json", settings("General")),
            ("design/alerts.screen.json", settings("Alerts")),
        ]);
        let mut events = project.events("design/workspace.app.json");
        let (name, first) = read_event(&mut events)?;
        assert_eq!(name, "revision", "{first}");
        // The same upload design_preview builds: the app, and each screen
        // under its route's screen path.
        let source: Json = serde_json::from_str(first["source"].as_str().unwrap())?;
        assert_eq!(source["app"]["name"], "Workspace");
        assert!(source["screens"]["design/alerts.screen.json"].is_object());
        let titles = saved_models(&first);
        assert!(titles[0].contains("\"General\"") && titles[1].contains("\"Alerts\""));

        // A screen the app names is watched as well as the app file.
        project.write("design/alerts.screen.json", &settings("Notifications"));
        let (name, second) = read_event(&mut events)?;
        assert_eq!(name, "revision");
        assert!(saved_models(&second)[1].contains("\"Notifications\""));
        Ok(())
    }

    #[test]
    fn serve_reports_bad_json_as_a_problem_and_keeps_serving() -> Result<()> {
        let project = Project::new(&[("design/settings.screen.json", settings("Settings"))]);
        let mut events = project.events("design/settings.screen.json");
        assert_eq!(read_event(&mut events)?.0, "revision");

        project.write("design/settings.screen.json", "{\"format\":2,");
        let (name, problem) = read_event(&mut events)?;
        assert_eq!(name, "problem");
        assert_eq!(problem["revision"], 2);
        assert!(problem["error"].as_str().unwrap().contains("design/settings.screen.json"), "{problem}");

        // A check failure is a problem too, named by file.
        let unknown = settings("Settings").replacen("idea_ui::Switch", "idea_ui::Swtich", 1);
        project.write("design/settings.screen.json", &unknown);
        let (name, problem) = read_event(&mut events)?;
        assert_eq!(name, "problem", "{problem}");
        assert!(problem["error"].as_str().unwrap().contains("design/settings.screen.json:"), "{problem}");

        project.write("design/settings.screen.json", &settings("Fixed"));
        let (name, fixed) = read_event(&mut events)?;
        assert_eq!(name, "revision");
        assert!(saved_models(&fixed)[0].contains("\"Fixed\""));

        // A deleted file says so, without an OS error or an absolute path.
        std::fs::remove_file(project.dir.path().join("design/settings.screen.json"))?;
        let (name, gone) = read_event(&mut events)?;
        assert_eq!(name, "problem");
        assert_eq!(gone["error"], "design/settings.screen.json no longer exists (deleted or moved)");
        project.write("design/settings.screen.json", &settings("Fixed"));
        assert_eq!(read_event(&mut events)?.0, "revision");

        // The server still answers other requests.
        let mut list = String::new();
        project.request("/live", None).read_to_string(&mut list).ok();
        assert!(list.contains("\"design/settings.screen.json\""), "{list}");
        Ok(())
    }

    #[test]
    fn serve_refuses_paths_outside_the_project_and_foreign_hosts() -> Result<()> {
        let project = Project::new(&[("design/settings.screen.json", settings("Settings"))]);
        let (name, problem) = read_event(&mut project.events("../outside.json"))?;
        assert_eq!(name, "problem");
        assert!(problem["error"].as_str().unwrap().contains("relative JSON path"), "{problem}");

        let mut status = String::new();
        BufReader::new(project.request("/live", Some("attacker.example:80"))).read_line(&mut status)?;
        assert!(status.starts_with("HTTP/1.1 403"), "{status}");
        Ok(())
    }

    #[test]
    fn project_stream_lists_designs_and_names_the_file_just_written() -> Result<()> {
        let project = Project::new(&[("design/settings.screen.json", settings("Settings")), ("package.json", "{}".into())]);
        let mut events = project.events_at("/live/project");
        let (name, first) = read_event(&mut events)?;
        assert_eq!(name, "models");
        assert_eq!(first["models"], json!([{"path":"design/settings.screen.json","kind":"screen"}]), "JSON that isn't a design is left out");
        assert_eq!(first["written"], json!([]));

        project.write("design/profile.screen.json", &settings("Profile"));
        let (_, second) = read_event(&mut events)?;
        assert_eq!(second["models"].as_array().unwrap().len(), 2);
        assert_eq!(second["written"], json!(["design/profile.screen.json"]));

        project.write("design/settings.screen.json", &settings("Changed"));
        let (_, third) = read_event(&mut events)?;
        assert_eq!(third["written"], json!(["design/settings.screen.json"]));

        // A save that breaks a design keeps it in the list, marked.
        project.write("design/settings.screen.json", "{\"format\":2,");
        let (_, broken) = read_event(&mut events)?;
        assert!(broken["models"].as_array().unwrap().contains(&json!({"path":"design/settings.screen.json","kind":"unreadable"})), "{broken}");
        Ok(())
    }

    #[test]
    fn ensure_reuses_the_running_server_for_the_same_project() -> Result<()> {
        let assets = tempfile::tempdir()?;
        let dir = tempfile::tempdir()?;
        let first = DesignService::with_vocab(dir.path().to_owned(), kit_vocabulary());
        let (url, live) = ensure(&first, assets.path().to_owned(), Some(0))?;
        assert!(live.is_some(), "the first call starts a server");
        let recorded = std::fs::read_to_string(url_file(&dir.path().canonicalize()?))?;
        assert_eq!(recorded.trim(), url);
        assert_eq!(std::fs::read_to_string(dir.path().join(".idealyst/.gitignore"))?, "*\n");

        // Another session on the same project finds it instead of starting a second.
        let second = DesignService::with_vocab(dir.path().to_owned(), kit_vocabulary());
        let (again, none) = ensure(&second, assets.path().to_owned(), None)?;
        assert_eq!(again, url);
        assert!(none.is_none());

        // Another project's server is not this one's.
        let other = tempfile::tempdir()?;
        let third = DesignService::with_vocab(other.path().to_owned(), kit_vocabulary());
        let (elsewhere, started) = ensure(&third, assets.path().to_owned(), Some(0))?;
        assert_ne!(elsewhere, url);
        assert!(started.is_some());

        // Once the owner stops, the next call starts a fresh one.
        drop(live);
        std::thread::sleep(POLL * 3);
        assert!(!serves(&url, &dir.path().canonicalize()?));
        let (_, restarted) = ensure(&second, assets.path().to_owned(), None)?;
        assert!(restarted.is_some());
        Ok(())
    }

    #[test]
    fn query_values_round_trip() {
        let path = "design/my screen+1.json";
        let url = format!("x?path={}", query_escape(path));
        assert_eq!(query_param(url.split_once('?').unwrap().1, "path").as_deref(), Some(path));
    }
}
