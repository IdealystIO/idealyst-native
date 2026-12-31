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
//!   `{"models", "written", "themes", "crates"}`: the list (first event, and whenever
//!   it changes) and the designs written since the last event, which the
//!   studio follows. A `models` entry is `{"path", "kind"}` plus `name` and
//!   `format` as the file gives them, `errors` (the number of errors its
//!   check finds; format-3 files under `design/` and files that aren't
//!   JSON) and `revision`, the file's modification time in milliseconds, so
//!   it changes on each save and survives a restart. `themes` lists the
//!   token set and theme files apart, so they are never "written" designs to
//!   follow: `{"path", "kind": "tokens" | "theme", "name"?, "format"?,
//!   "revision", "errors", "problems"}`, `"unreadable": true` for one that
//!   doesn't load, on a token set that loads `"groups"` (`[{"name",
//!   "tokens": [runtime name]}]` in the file's order, which a JSON object
//!   wouldn't keep), and on a theme that loads `"resolved"`
//!   ([`design_mcp::format3::resolved_theme`], without its problems) and
//!   `"default": true` on the project's default. `crates` lists the
//!   dependency crates a design can place from, with their components read
//!   from source ([`design_mcp::rust::crates`]); they are never "written".
//!   A `renderer` event comes after the first `models` event and again when
//!   it changes (S-10, S-11): `{"state", "id", "first", "error", "problems",
//!   "old_inside", "natives": {"stock", "project"}}`. `natives` is the native
//!   node catalog of each renderer the studio can draw with, by the paths a
//!   placement uses. The rest is the project renderer's, the app the frames
//!   show with the project's crate linked ([`design_mcp::renderer`]):
//!   - `state`: `none` (never built), `building`, `ready` (it has the
//!     hand-written Rust of now), `behind` (that changed since), `failed`
//!     (`error`, and `problems` as a `problem` event's) or `unavailable`
//!     (this machine can't build it; `error` says what to install).
//!   - `id`: the newest finished build's, whatever the state: a failure or a
//!     build under way leaves it. `null` with none, which is also `first`:
//!     the next build is the first, and starts only when asked for.
//!   - `old_inside`: `[{"component", "holds"}]`, the hand-written components
//!     of that build with an older copy of a declarative one in them.
//!
//!   An `assets` event, data `{"assets": [...]}` (the `GET
//!   /assets?list` shape), comes after the first `models` event and again
//!   whenever an image under `assets/` is added, changed or removed, by an
//!   upload or anything else, so every open studio refreshes its panel.
//! - `/assets/<path>`: the project's images (`assets/`), read-only
//!   ([`browser::serve_asset`]: `..` and symlinks out of the folder are
//!   404, the type comes from the content). Models name them
//!   `/assets/<name>`.
//! - `GET /assets?list`: `{"assets": [...]}`, every image under `assets/`
//!   with `path`, `width`, `height`, `bytes`, `format`, `modified` (ms) and the model nodes
//!   (`references: [{"file","node"}]`) that name it, as `design_asset list`
//!   reports them.
//! - `POST /assets?name=<file name>`: the studio's upload. The body is the
//!   file's bytes; the answer is the stored image (`{path, width, height,
//!   bytes, format}`) or `{"error"}` with 403 (no or stale token, foreign
//!   `Origin`), 413 (over 20 MiB), 415 (not an image) or 400 (no usable
//!   name). The import rules (sniffing, names, dedupe, only under
//!   `assets/`) are [`design_mcp::assets`]'s.
//! - `/live/events?path=<file>`: a `text/event-stream`. A `revision` event's
//!   data is `{"revision", "path", "renderer", "source"}`, where `renderer` is
//!   `project` when the drawing reaches a native node that the stock renderer
//!   can't build, else `stock`, and `source` is [`source3`]'s
//!   upload (what `design_preview` draws: the definition, the components it
//!   places, the token set, the themes and the manifest). `path` may also be
//!   a component written in Rust, `idea_ui::Divider` or
//!   `src/ui/badge.rs::Badge` ([`design_mcp::rust::open`]). A
//!   `problem` event's data is `{"revision", "path", "error"}`: why the files
//!   can't be drawn now (unreadable JSON, a missing screen, a failed check),
//!   with `problems`, the same findings as records
//!   ([`design_mcp::format3::Problem`]: `severity`, `rule`, `file`, `node` /
//!   `at` or `line` / `col`, `message`), warnings included. A format-3
//!   upload here carries `"seat"`: the padding the renderer draws a
//!   component in (`design_preview` draws the same upload without it).
//!   The first event describes the files as they are; each later one, a
//!   change. A problem never ends the stream, so the next good save draws.
//!
//! - `POST /renderer/build`: build the project renderer now. The answer is the
//!   `renderer` event's data without `natives`; while a build runs, that one's.
//!   403 as `POST /assets`, and 400 for a folder that isn't a Cargo project.
//! - `/renderer/<id>/<path>`: a finished build, `render.html` its page (with
//!   the stock renderer's content policy). 404 for one that isn't kept.
//!
//! **Later builds** start by themselves when hand-written Rust changed, and
//! only while an open `/live/events` stream's last upload said `"renderer":
//! "project"`.
//!
//! **The upload token.** Each server run makes a random token and writes it
//! into the studio page it serves at `/` (`<meta name="design-token">`),
//! and nowhere else. A `POST` needs it in `X-Design-Token`. A page
//! from another site can send a request to 127.0.0.1 but can't read our
//! page to learn the token, and can't make its own name look like ours to
//! the Host check below. A `POST` whose `Origin` header is present and
//! isn't this server's is refused too. A studio left open across a restart
//! holds the old token: its upload gets 403, it reloads the token from `/`
//! and retries once.
//!
//! Each event stream polls the modification time and length of the files
//! its design reads (every JSON file under `design/`, [`source_files3`]), so
//! an edit is seen
//! whether `design_edit` or another editor wrote it. In a Cargo project it
//! polls the `.rs` files the components were read from too, the project's,
//! its workspace's and its path dependencies' (`design_source::Reader::poll`),
//! so a saved component is drawn again with no build. Polling needs no
//! platform watcher and costs one `stat` per file per [`POLL`]; a design
//! is a handful of files.

use design_mcp::format3::{self, Catalogued, Problem};
use design_mcp::renderer::{self, Renderer};
use design_mcp::rust::{self, Opened, Start};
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

/// The padding, in CSS pixels, around a component drawn in the studio
/// (§5.15 UI-3, S-8). Screens and apps are drawn edge to edge.
const SEAT: u32 = 24;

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
        let renderer = Renderer::new(service.stock_root()?);
        Live::start_with(service, assets, port, fallback, renderer)
    }

    /// [`Live::start`], with the project's `renderer`.
    pub fn start_with(service: DesignService, assets: PathBuf, port: Option<u16>, fallback: bool, renderer: Renderer) -> Result<Live> {
        let port = port.unwrap_or(DEFAULT_PORT);
        let server = match Server::http(("127.0.0.1", port)) {
            Ok(server) => server,
            Err(_) if fallback && port != 0 => Server::http("127.0.0.1:0").map_err(|e| anyhow::anyhow!("{e}"))?,
            Err(e) => anyhow::bail!("cannot listen on 127.0.0.1:{port}: {e}"),
        };
        let addr = server.server_addr().to_ip().context("a TCP listener")?;
        let stop = Arc::new(AtomicBool::new(false));
        let site = Arc::new(Site { service, assets, renderer, port: addr.port(), stop: stop.clone(), token: new_token()? });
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
    renderer: Renderer,
    port: u16,
    stop: Arc<AtomicBool>,
    /// This run's upload token (see the module docs).
    token: String,
}

/// How many random bytes an upload token holds: 128 bits, hex-encoded.
const TOKEN_BYTES: usize = 16;

fn new_token() -> Result<String> {
    let mut bytes = [0u8; TOKEN_BYTES];
    getrandom::fill(&mut bytes).map_err(|e| anyhow::anyhow!("no OS randomness for the upload token: {e}"))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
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
                let mut watch = ProjectWatch::new(site.service.clone(), site.renderer.clone());
                move || watch.poll()
            }),
            "/" => self.studio_page(request),
            "/assets" if *request.method() == tiny_http::Method::Post => self.upload(request, query),
            "/assets" if query.split('&').any(|p| p == "list") => {
                let body = json!({"assets": self.images()}).to_string();
                let _ = request.respond(Response::from_string(body).with_header(json_header()));
            }
            "/renderer/build" if *request.method() == tiny_http::Method::Post => self.build(request),
            _ if route.starts_with(RENDERER_PREFIX) => self.serve_build(request, &route[RENDERER_PREFIX.len()..]),
            _ if route.starts_with(design_mcp::assets::URL_PREFIX) => match self.service.stock_root() {
                Ok(root) => browser::serve_asset(&root, request),
                Err(_) => {
                    let _ = request.respond(Response::empty(404));
                }
            },
            "/live/events" => {
                let path = query_param(query, "path").unwrap_or_default();
                self.stream(request, |site| {
                    let mut watch = Watch::new(site.service.clone(), site.renderer.clone(), path);
                    move || watch.poll()
                });
            }
            _ => browser::serve(&self.assets, request),
        }
    }

    /// The studio page with this run's upload token in its head. Never
    /// cached: a reload after a restart must get the new token.
    fn studio_page(&self, request: tiny_http::Request) {
        let Ok(page) = std::fs::read_to_string(self.assets.join("studio/index.html")) else {
            let _ = request.respond(Response::empty(404));
            return;
        };
        let meta = format!("<head><meta name=\"{TOKEN_META}\" content=\"{}\">", self.token);
        let page = page.replacen("<head>", &meta, 1);
        let response = Response::from_string(page)
            .with_header(Header::from_bytes("Content-Type", "text/html; charset=utf-8").expect("a valid header"))
            .with_header(Header::from_bytes("Cache-Control", "no-store").expect("a valid header"));
        let _ = request.respond(response);
    }

    /// Why a `POST` isn't the studio page's, if it isn't: it has no token of
    /// this run, or comes from another site.
    fn foreign(&self, request: &tiny_http::Request) -> Option<&'static str> {
        let header = |name: &'static str| request.headers().iter().find(|h| h.field.equiv(name)).map(|h| h.value.as_str());
        if !header(TOKEN_HEADER).is_some_and(|t| same_token(t, &self.token)) {
            return Some("missing or stale upload token: reload the studio");
        }
        let own = [format!("http://127.0.0.1:{}", self.port), format!("http://localhost:{}", self.port)];
        header("Origin").is_some_and(|o| !own.iter().any(|own| own == o)).then_some("only the studio page can ask for this")
    }

    /// `POST /renderer/build`: build the project renderer, or say how the
    /// build that is running does.
    fn build(&self, request: tiny_http::Request) {
        if let Some(why) = self.foreign(&request) {
            return refuse(request, 403, why.into());
        }
        let Some(read) = self.service.polled() else {
            return refuse(request, 400, "this folder isn't a Cargo project, so it has no components to build".into());
        };
        self.renderer.request(&read);
        let body = self.renderer.status(Some(&read)).to_string();
        let _ = request.respond(Response::from_string(body).with_header(json_header()));
    }

    /// `GET /renderer/<id>/<path>`: a file of a finished build.
    fn serve_build(&self, request: tiny_http::Request, target: &str) {
        let (id, path) = target.split_once('/').unwrap_or((target, ""));
        let typed = |text: String, mime: &str| Response::from_string(text).with_header(Header::from_bytes("Content-Type", mime).expect("a valid header"));
        let Some(dir) = self.renderer.directory(id) else {
            let _ = request.respond(Response::empty(404));
            return;
        };
        match path {
            "render.html" => match renderer::page(&dir) {
                Ok(page) => drop(request.respond(typed(page, "text/html; charset=utf-8"))),
                Err(_) => drop(request.respond(Response::empty(404))),
            },
            "frame.js" => drop(request.respond(typed(renderer::FRAME_JS.to_owned(), "text/javascript"))),
            _ => browser::serve_file(&dir, &dir.join(path), request),
        }
    }

    /// `POST /assets?name=…`: store the body as a project image.
    fn upload(&self, mut request: tiny_http::Request, query: &str) {
        if let Some(why) = self.foreign(&request) {
            return refuse(request, 403, why.into());
        }
        let max = design_mcp::assets::MAX_BYTES;
        let too_large = || design_mcp::assets::ImportError::TooLarge.to_string();
        if request.body_length().is_some_and(|n| n > max) {
            return refuse(request, 413, too_large());
        }
        let mut bytes = Vec::new();
        if let Err(e) = std::io::Read::read_to_end(&mut std::io::Read::take(request.as_reader(), max as u64 + 1), &mut bytes) {
            return refuse(request, 400, format!("reading the upload: {e}"));
        }
        if bytes.len() > max {
            return refuse(request, 413, too_large());
        }
        let name = query_param(query, "name").unwrap_or_default();
        let root = match self.service.stock_root() {
            Ok(root) => root,
            Err(e) => return refuse(request, 500, format!("{e:#}")),
        };
        match design_mcp::assets::store(&root, &name, &bytes) {
            Ok(asset) => {
                let _ = request.respond(Response::from_string(asset.to_json().to_string()).with_header(json_header()));
            }
            Err(e) => refuse(request, e.status(), e.to_string()),
        }
    }

    /// The project's images, as `GET /assets?list` reports them.
    fn images(&self) -> Vec<Json> {
        let Ok(root) = self.service.stock_root() else { return Vec::new() };
        design_mcp::assets::list(&root, &design_files(&root))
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

/// Answer `request` with `status` and why.
fn refuse(request: tiny_http::Request, status: u16, error: String) {
    let body = json!({"error": error}).to_string();
    let _ = request.respond(Response::from_string(body).with_status_code(status).with_header(json_header()));
}

/// Where the project renderer's builds are served.
const RENDERER_PREFIX: &str = "/renderer/";

/// The studio page's meta tag that carries the upload token, and the
/// request header an upload sends it back in.
pub const TOKEN_META: &str = "design-token";
pub const TOKEN_HEADER: &str = "X-Design-Token";

/// Whether `given` is `token`, compared in time that doesn't depend on
/// where they first differ.
fn same_token(given: &str, token: &str) -> bool {
    given.len() == token.len() && given.bytes().zip(token.bytes()).fold(0u8, |acc, (a, b)| acc | (a ^ b)) == 0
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
    renderer: Renderer,
    /// The last upload draws with the project renderer, which then follows
    /// the project's hand-written Rust.
    project: bool,
    path: String,
    seen: Vec<(PathBuf, Stamp)>,
    /// A change seen on the last poll, drawn once the files hold still for
    /// one more: a save caught halfway (truncated, then written) would
    /// otherwise flash a JSON error.
    settling: Option<Vec<(PathBuf, Stamp)>>,
    /// The read of the project's source that was drawn, by its generation.
    source: Option<u64>,
    sent: Option<Json>,
    revision: u64,
}

impl Watch {
    pub(crate) fn new(service: DesignService, renderer: Renderer, path: String) -> Self {
        Watch { service, renderer, project: false, path, seen: Vec::new(), settling: None, source: None, sent: None, revision: 0 }
    }

    /// The next event to send, as (event name, data), or `None` when nothing
    /// changed since the last one.
    pub(crate) fn poll(&mut self) -> Option<(&'static str, String)> {
        // Stamp before reading: a write that lands during the read changes
        // the stamp again, so the next poll reads it.
        let files = self.service.stock_root().map(|root| source_files3(&root, &self.path)).unwrap_or_default();
        let now = stamp(&files);
        // A change in the source has held still already.
        let read = self.service.polled();
        let generation = read.as_ref().map(|s| s.generation);
        if let Some(read) = read.as_deref().filter(|_| self.project) {
            self.renderer.follow(read);
        }
        if self.sent.is_some() {
            if now != self.seen {
                if self.settling.as_ref() != Some(&now) {
                    self.settling = Some(now);
                    return None;
                }
            } else if generation == self.source {
                self.settling = None;
                return None;
            }
        }
        self.settling = None;
        self.seen = now;
        self.source = generation;
        let catalogued = self.service.catalogue(read.as_deref()).0;
        let body = match snapshot(&self.service, &self.path, &catalogued) {
            Ok(upload) => {
                self.project = read.is_some() && self.service.beyond_stock(&catalogued, &upload.natives);
                json!({"source": upload.source, "renderer": if self.project { "project" } else { "stock" }})
            }
            Err(refusal) => json!({"error": refusal.error, "problems": refusal.problems}),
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

/// Why a design can't be drawn: the text, and the findings as records.
pub(crate) struct Refusal {
    pub(crate) error: String,
    pub(crate) problems: Vec<Problem>,
}

impl Refusal {
    fn file(rule: &str, file: &str, error: impl Into<String>) -> Refusal {
        let error = error.into();
        Refusal { problems: vec![Problem::file_error(rule, file, error.clone())], error }
    }
}

/// The upload for `path`, checked as the page checks it before drawing, or
/// why it can't be drawn.
fn snapshot(service: &DesignService, path: &str, catalogued: &Catalogued) -> Result<Upload, Refusal> {
    if path.is_empty() {
        return Err(Refusal::file("file", path, "no design file chosen"));
    }
    // Refused before anything reads it: a path outside `--project` must not
    // be opened, even to say what is wrong with it.
    if !rust::names_rust(path) {
        let file = service.file(path).map_err(|e| Refusal::file("file", path, format!("{e:#}")))?;
        if !file.exists() {
            return Err(Refusal::file("missing", path, format!("{path} no longer exists (deleted or moved)")));
        }
    }
    let root = service.stock_root().map_err(|e| Refusal::file("file", path, format!("{e:#}")))?;
    upload3(&root, path, catalogued, Some(SEAT))
}

/// The files a format-3 upload reads: every JSON file under `design/`
/// (a definition reads the components it places, the token set and the
/// themes, wherever they are under it), and `path` itself, listed even
/// while it is missing so its arrival is noticed.
pub(crate) fn source_files3(root: &Path, path: &str) -> Vec<PathBuf> {
    let found = design_dir_files(root);
    let mut files: Vec<PathBuf> = found.into_iter().map(|(_, file, _)| file).collect();
    let own = root.join(path);
    if !files.contains(&own) {
        files.push(own);
    }
    files
}

/// The format-3 upload for `path`, what the renderer (design-preview's
/// `v3` path) draws, checked as `design_check` checks it; or why it can't
/// be drawn. `catalogued` is what definitions may use from Rust. `path` may
/// be a component written in Rust ([`rust::open`]).
///
/// The upload is one JSON object:
/// - `"format": 3`, `"path"` (what was opened) and `"kind"` (`component`,
///   `screen` or `app`);
/// - `"root"`: the key of the definition to draw (an app's first route's
///   screen; the renderer picks the route it is asked for);
/// - `"definitions"`: the opened definition and every declarative component
///   it places, directly or through another (an app: every route's screen and
///   theirs), the project's and its libraries' read from Rust, keyed as the
///   interpreter names them: a screen by its file path, a component by
///   `app::<Name>` or `idea_ui::<Name>`;
/// - `"library"`: the tokens the Rust definitions read, with their library's
///   values, for a theme that lacks them;
/// - `"natives"`: each component placed as Rust with its prop names, and
///   `"crates"`: the crates the project calls by another name, that name to
///   the crate's own, `app` for the project's among them. The renderer draws
///   those it links, and the others as a labelled box;
/// - `"rust"`: for a component written in Rust opened by itself, `{"path",
///   "declarative", "file", "line", "rust_props"}`, else `null`. One that
///   isn't declarative has a root definition that only places it, with the
///   props the format has; `rust_props` names the others;
/// - `"field_order"`: the root's record fields in declared order
///   ([`field_order`]), which the sorted JSON of `definitions` loses;
/// - `"app"`: the app file the definition runs under (its routes, for
///   `navigate` and links, and its themes), or `null`;
/// - `"tokens"`: the token set, or `null`; `"themes"`: the themes (the
///   app's, else every theme file in the project, else its Rust themes),
///   each with its `extends` bases; `"rust_tokens"`: the token set of each
///   of them written in Rust, by the theme's name; `"theme"`: the one to
///   start in (the app's starting theme, else the first);
/// - `"manifest"`: the framework manifest the check ran against. The
///   renderer is handed it because a wasm build doesn't generate one.
/// - `"resolved"`: each offered theme's values per mode, with where each
///   came from ([`format3::resolved_theme`]);
/// - `"seat"`: only in the studio's upload (see the module docs), else
///   `null`.
pub(crate) fn source3(root: &Path, path: &str, catalogued: &Catalogued) -> Result<String, String> {
    upload3(root, path, catalogued, None).map(|u| u.source).map_err(|r| r.error)
}

/// A drawing's upload ([`source3`]) and the native nodes it places.
struct Upload {
    source: String,
    natives: Vec<String>,
}

/// [`source3`], drawn in a `seat`, with the check's findings as records
/// when it can't be.
fn upload3(root: &Path, path: &str, catalogued: &Catalogued, seat: Option<u32>) -> Result<Upload, Refusal> {
    use design_mcp::format3::File;
    use design_model::v3::{AppFiles, DefKind, Definition};
    use std::collections::BTreeMap;

    let project = format3::Project::load(root).with_rust(catalogued);
    let opened = rust::open(&project, catalogued, path).map_err(|e| Refusal::file("missing", path, e))?;
    let component = match &opened {
        Opened::Rust(c) => Some(*c),
        Opened::File(_) => None,
    };
    let file = match &opened {
        Opened::File(file) => file.as_str(),
        Opened::Rust(c) => c.file.as_str(),
    };
    let (app, mut starts, screens): (Option<&design_model::v3::App>, Vec<Start>, Vec<&str>) = match (component, project.files.get(file)) {
        (Some(c), _) => (project.app_for(file), vec![Start::Rust(&c.path)], Vec::new()),
        (None, Some(File::Definition(_))) => (project.app_for(file), Vec::new(), vec![file]),
        (None, Some(File::App(a))) => (Some(a), Vec::new(), a.routes.iter().map(|r| r.screen.as_str()).collect()),
        (None, Some(other)) => return Err(Refusal::file("kind", path, format!("{path} is a {} file: open a screen, component or app to see it drawn", other.kind()))),
        (None, None) => {
            let why = project.unreadable.get(file).cloned().unwrap_or_else(|| "not a design file under design/".into());
            return Err(Refusal { error: format!("{path}: {why}"), problems: vec![format3::unreadable(root, file, &why)] });
        }
    };
    // What was opened first, then each definition the drawing reaches, so a
    // broken component it places is named.
    let mut problems = Vec::new();
    let mut records: Vec<Problem> = Vec::new();
    let checked = match component {
        Some(c) => rust::check(&project, c, catalogued),
        None => format3::check(&project, file, catalogued),
    };
    let errors = checked.errors;
    if errors {
        problems.push(checked.text);
    }
    records.extend(checked.problems);
    for screen in &screens {
        match project.files.get(*screen) {
            Some(File::Definition(d)) => starts.push(Start::File(screen, d)),
            // The app's own check names a route whose screen is missing.
            _ if errors => {}
            _ => return Err(Refusal::file("file", screen, format!("{screen}: not a definition under design/"))),
        }
    }
    let mut reached = rust::reach(&project, catalogued, starts);
    for (used, _) in reached.files.values().filter(|(used, _)| *used != file) {
        let checked = format3::check(&project, used, catalogued);
        if checked.errors {
            problems.push(format!("{used} (used by {path}): {}", checked.text));
        }
        records.extend(checked.problems);
    }
    let design = project.scope(file, catalogued);
    let mut settled = rust::settle(&reached.rust, &design, catalogued);
    for p in rust::refusals(&settled.definitions, &design, catalogued, &settled.tokens) {
        if !records.contains(&p) {
            problems.push(p.message.clone());
            records.push(p);
        }
    }
    if !problems.is_empty() {
        // An app's check covers its screens, which are checked again as the
        // drawing reaches them: each finding once.
        let mut once: Vec<Problem> = Vec::new();
        for p in records {
            if !once.contains(&p) {
                once.push(p);
            }
        }
        return Err(Refusal { error: problems.join("\n"), problems: once });
    }
    let (root_key, root): (String, Definition) = match (component, screens.first().map(|s| (*s, project.files.get(*s)))) {
        (Some(c), _) => {
            let root = rust::root(c, catalogued).map_err(|e| Refusal::file("rust-source", path, e))?;
            if c.definition.is_none() {
                settled.add(c, root.clone(), &design, catalogued);
                reached.natives.insert(c.path.clone(), c.prop_names());
            }
            (c.path.clone(), root)
        }
        (None, Some((screen, Some(File::Definition(d))))) => (rust::key(screen, d), d.clone()),
        _ => return Err(Refusal::file("file", path, format!("{path}: the app has no screen"))),
    };
    let own = reached.files.iter().map(|(key, (_, d))| (key.as_str(), *d));
    let definitions: BTreeMap<&str, &Definition> = own.chain(settled.definitions.iter().map(|(path, d)| (path.as_str(), d))).collect();
    // The app's themes, else every theme; each with the bases it extends,
    // so the renderer resolves them alone.
    let mut names: Vec<String> = match app {
        Some(a) => a.themes.iter().filter_map(|p| project.theme(p).ok()).collect(),
        None => {
            let mut names = project.theme_names();
            names.sort();
            names
        }
    };
    let start = app.and_then(|a| a.starting_theme(&project)).or_else(|| names.first().cloned());
    // Only these are offered in the theme picker: an `extends` base added
    // below is there for resolving.
    let offered = names.clone();
    let mut i = 0;
    while i < names.len() {
        if let Some(base) = project.theme_named(&names[i]).and_then(|t| t.extends.clone()) {
            if !names.contains(&base) {
                names.push(base);
            }
        }
        i += 1;
    }
    let themes: Vec<&design_model::v3::Theme> = names.iter().filter_map(|n| project.theme_named(n)).collect();
    let rust_tokens: BTreeMap<&str, &design_model::v3::TokenSet> =
        themes.iter().filter_map(|t| project.rust.theme(&t.name)).map(|t| (t.path(), &t.tokens)).collect();
    let mut crates = rust::renamed(catalogued);
    if !catalogued.project.is_empty() {
        crates.insert(design_model::vocab::PROJECT_CRATE.to_owned(), catalogued.project.clone());
    }
    let body = json!({
        "format": design_model::v3::FORMAT_3,
        "path": path,
        "kind": match component {
            Some(_) => Some("component"),
            None => project.files.get(file).map(|f| f.kind()),
        },
        "root": root_key,
        "definitions": definitions,
        "field_order": field_order(&root),
        "library": settled.tokens,
        "natives": reached.natives,
        "crates": crates,
        "rust": component.map(|c| json!({
            "path": c.path,
            "declarative": c.definition.is_some(),
            "file": c.file,
            "line": c.line,
            "rust_props": c.rust_props,
        })),
        "app": app,
        "tokens": project.token_set().map(|(_, t)| t),
        "themes": themes,
        "rust_tokens": rust_tokens,
        "offered": offered,
        "theme": start,
        "manifest": format3::manifest(),
        "resolved": offered.iter().map(|n| format3::resolved_theme(&project, n)).collect::<Vec<_>>(),
        "seat": seat.filter(|_| root.kind == DefKind::Component && !matches!(project.files.get(file), Some(File::App(_)))),
    })
    .to_string();
    if body.len() > stock::MAX_BYTES {
        return Err(Refusal::file("size", path, format!("{path}: the design and what it uses exceed {} bytes", stock::MAX_BYTES)));
    }
    Ok(Upload { source: body, natives: reached.natives.into_keys().collect() })
}

/// Each of the root's record props' fields in declared order, nested as the
/// types are (`[[field, nested | null]]`, a list's being its item's). The
/// studio reads the definitions into a `serde_json::Value`, whose objects
/// sort their keys, and draws a control per field in declared order.
fn field_order(def: &design_model::v3::Definition) -> Json {
    fn of(ty: &design_model::v3::PropType) -> Json {
        use design_model::v3::PropType;
        match ty {
            PropType::Record(fields) => fields.iter().map(|(k, t)| json!([k, of(t)])).collect(),
            PropType::List(item) => of(item),
            _ => Json::Null,
        }
    }
    Json::Object(def.props.iter().map(|p| (p.name.clone(), of(&p.ty))).filter(|(_, order)| !order.is_null()).collect())
}

/// The JSON files under the project's `design/` directory, where every
/// design file lives: a JSON file elsewhere in the project is not one, so
/// nothing lists or watches it.
fn design_dir_files(root: &Path) -> Vec<(String, PathBuf, Stamp)> {
    let mut found = Vec::new();
    json_files(root, &root.join(design_mcp::format3::DESIGN_DIR), 0, &mut found);
    found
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

/// The design files under `root`, as (relative path, file): what an image
/// listing looks through for the nodes that use each image.
pub(crate) fn design_files(root: &Path) -> Vec<(String, PathBuf)> {
    let files = design_dir_files(root);
    files.into_iter().filter(|(_, file, _)| model_kind(file).is_some()).map(|(relative, file, _)| (relative, file)).collect()
}

/// The two lists a `models` event carries for the JSON files found under
/// `root` (`kinds` is each one's [`model_kind`]): the designs (S-1) and the
/// token and theme files (S-2).
fn listing(root: &Path, kinds: &Kinds, catalogued: &Catalogued) -> (Vec<Json>, Vec<Json>) {
    use design_mcp::format3::{File, Project, THEMES_DIR, TOKENS_FILE};
    let project = Project::load(root).with_rust(catalogued);
    let entry = |path: &str, kind: &str, stamp: &Stamp| {
        let value = std::fs::read_to_string(root.join(path)).ok().and_then(|t| serde_json::from_str::<Json>(&t).ok());
        let mut entry = json!({"path": path, "kind": kind});
        if let Some(name) = value.as_ref().and_then(|v| v["name"].as_str()) {
            entry["name"] = json!(name);
        }
        if let Some(format) = value.as_ref().and_then(|v| v["format"].as_u64()) {
            entry["format"] = json!(format);
        }
        if let Some(revision) = stamp.and_then(|(t, _)| t.duration_since(SystemTime::UNIX_EPOCH).ok()) {
            entry["revision"] = json!(revision.as_millis() as u64);
        }
        (entry, value)
    };

    let mut models = Vec::new();
    for (path, (stamp, kind)) in kinds {
        let Some(kind) = kind else { continue };
        let (mut entry, value) = entry(path, kind, stamp);
        let problems = if project.files.contains_key(path) {
            Some(format3::check(&project, path, catalogued).problems)
        } else {
            // A file that isn't JSON. A retired format-1 or 2 design is not
            // loaded, so it has no check.
            value.is_none().then(|| vec![format3::unreadable(root, path, "not JSON")])
        };
        if let Some(problems) = problems {
            entry["errors"] = json!(problems.iter().filter(|p| p.is_error()).count());
        }
        models.push(entry);
    }

    let default = project
        .apps()
        .find_map(|(_, a)| a.starting_theme(&project))
        .or_else(|| project.theme_names().into_iter().min());
    let mut themes = Vec::new();
    for (path, (stamp, _)) in kinds {
        let path = path.as_str();
        let (kind, why) = match (project.files.get(path), project.unreadable.get(path)) {
            (Some(File::Tokens(_)), _) => ("tokens", None),
            (Some(File::Theme(_)), _) => ("theme", None),
            (None, Some(why)) if path == TOKENS_FILE => ("tokens", Some(why)),
            (None, Some(why)) if path.strip_prefix(THEMES_DIR).is_some_and(|r| r.starts_with('/')) => ("theme", Some(why)),
            _ => continue,
        };
        let (mut entry, _) = entry(path, kind, stamp);
        let problems = match why {
            Some(why) => {
                entry["unreadable"] = json!(true);
                vec![format3::unreadable(root, path, why)]
            }
            None => format3::check(&project, path, catalogued).problems,
        };
        entry["errors"] = json!(problems.iter().filter(|p| p.is_error()).count());
        entry["problems"] = json!(problems);
        if let Some(File::Tokens(set)) = project.files.get(path) {
            entry["groups"] = token_groups(set);
        }
        if let Some(File::Theme(theme)) = project.files.get(path) {
            let mut resolved = format3::resolved_theme(&project, &theme.name);
            if let Some(fields) = resolved.as_object_mut() {
                fields.remove("problems");
            }
            entry["resolved"] = resolved;
            if default.as_deref() == Some(theme.name.as_str()) {
                entry["default"] = json!(true);
            }
        }
        themes.push(entry);
    }
    (models, themes)
}

/// A token set's groups with their tokens' runtime names, in the file's
/// order: arrays, since a JSON object's reader needn't keep its keys' order.
fn token_groups(set: &design_model::v3::TokenSet) -> Json {
    set.groups
        .iter()
        .map(|(group, tokens)| {
            let names: Vec<String> = tokens.iter().map(|(token, _)| design_model::v3::theme::set_token(group, token)).collect();
            json!({"name": group, "tokens": names})
        })
        .collect()
}

/// Each JSON file's stamp and [`model_kind`], by relative path.
type Kinds = std::collections::BTreeMap<String, (Stamp, Option<String>)>;

fn list_models(root: &Path, found: &mut Vec<Json>) {
    let files = design_dir_files(root);
    for (relative, file, _) in files {
        if let Some(kind) = model_kind(&file) {
            found.push(json!({"path": relative, "kind": kind}));
        }
    }
}

/// What one project stream has sent: each JSON file's stamp and kind, the
/// lists last sent, and each image's stamp.
struct ProjectWatch {
    service: DesignService,
    renderer: Renderer,
    root: Option<PathBuf>,
    known: Kinds,
    /// The read of the project's source the lists were made from, by its
    /// generation.
    source: Option<u64>,
    /// The designs, the themes and the dependency crates.
    sent: Option<(Vec<Json>, Vec<Json>, Vec<Json>)>,
    /// The project's source as the lists were made from it, and what they
    /// took from Rust.
    read: Option<Arc<design_source::Snapshot>>,
    catalogued: Catalogued,
    /// The last `renderer` event's data, and the generation of the source and
    /// the renderer's revision it was made from.
    described: Option<String>,
    describes: Option<(Option<u64>, u64)>,
    images: Option<Vec<(PathBuf, Stamp)>>,
    started: bool,
    last_poll: Option<Instant>,
    /// Events found by the last scan and not yet sent (a scan can find
    /// both a design change and an image change).
    pending: std::collections::VecDeque<(&'static str, String)>,
}

/// How often a project stream rescans the project: a directory walk costs
/// more than one design's `stat`s.
const PROJECT_POLL: Duration = Duration::from_millis(500);

impl ProjectWatch {
    fn new(service: DesignService, renderer: Renderer) -> Self {
        let root = service.stock_root().ok();
        ProjectWatch { service, renderer, root, known: Default::default(), source: None, sent: None, read: None, catalogued: Catalogued::default(), described: None, describes: None, images: None, started: false, last_poll: None, pending: Default::default() }
    }

    fn poll(&mut self) -> Option<(&'static str, String)> {
        if let Some(event) = self.pending.pop_front() {
            return Some(event);
        }
        // Before the wait between scans, so that a build is seen to start and
        // end at once; after the first lists, which the first look at the
        // builds on disk (it asks cargo) would hold up.
        if let Some(event) = self.scan_renderer() {
            return Some(event);
        }
        if self.last_poll.is_some_and(|t| t.elapsed() < PROJECT_POLL) {
            return None;
        }
        self.last_poll = Some(Instant::now());
        if let Some(event) = self.scan_models() {
            self.pending.push_back(event);
        }
        if let Some(event) = self.scan_images() {
            self.pending.push_back(event);
        }
        self.pending.pop_front()
    }

    /// A `renderer` event when what it says differs from the last one's.
    fn scan_renderer(&mut self) -> Option<(&'static str, String)> {
        let now = (self.source, self.renderer.revision());
        if !self.started || self.describes == Some(now) {
            return None;
        }
        self.describes = Some(now);
        let stock: Vec<String> = self.service.native_catalog(&self.catalogued).unwrap_or_default().into_keys().collect();
        let mut data = self.renderer.status(self.read.as_deref());
        let project = match self.read {
            Some(_) => rust::previews_catalog(&self.renderer.previews(), &self.catalogued),
            None => Vec::new(),
        };
        data["natives"] = json!({"stock": stock, "project": project});
        let data = data.to_string();
        if self.described.as_ref() == Some(&data) {
            return None;
        }
        self.described = Some(data.clone());
        Some(("renderer", data))
    }

    /// An `assets` event when the images under `assets/` differ from the
    /// last scan (always on the first).
    fn scan_images(&mut self) -> Option<(&'static str, String)> {
        let root = self.root.as_ref()?;
        let files: Vec<PathBuf> = design_mcp::assets::files(root).into_iter().map(|(_, file)| file).collect();
        let now = stamp(&files);
        if self.images.as_ref() == Some(&now) {
            return None;
        }
        self.images = Some(now);
        let list = design_mcp::assets::list(root, &design_files(root));
        Some(("assets", json!({"assets": list}).to_string()))
    }

    fn scan_models(&mut self) -> Option<(&'static str, String)> {
        let root = self.root.as_ref()?;
        let files = design_dir_files(root);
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
        // Checking every file costs more than the walk: only when a stamp or
        // the source moved.
        let read = self.service.polled();
        let generation = read.as_ref().map(|s| s.generation);
        let moved = !self.started || generation != self.source || self.known.iter().map(|(p, (s, _))| (p, s)).ne(next.iter().map(|(p, (s, _))| (p, s)));
        self.known = next;
        self.source = generation;
        self.started = true;
        if !moved {
            return None;
        }
        self.catalogued = self.service.catalogue(read.as_deref()).0;
        self.read = read;
        let (models, themes) = listing(root, &self.known, &self.catalogued);
        let lists = (models, themes, rust::crates(&self.catalogued));
        if self.sent.as_ref() == Some(&lists) && written.is_empty() {
            return None;
        }
        let data = json!({"models": lists.0, "written": written, "themes": lists.1, "crates": lists.2}).to_string();
        self.sent = Some(lists);
        Some(("models", data))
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

pub(crate) fn percent_decode(text: &str) -> String {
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

/// `text` safe inside a URL query value or hash.
fn query_escape(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' | b':' => (b as char).to_string(),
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
pub(crate) mod tests {
    use super::*;
    use std::io::{BufRead as _, BufReader, Read as _};
    use std::net::TcpStream;

    fn kit_vocabulary() -> design_model::Vocabulary {
        let mut v = design_model::Vocabulary::default();
        v.crates.insert("idea_ui".into(), stock::KIT.into());
        v
    }

    /// A format-3 screen showing `title`, named after it: an app's screens
    /// each generate their own module.
    fn settings(title: &str) -> String {
        json!({"format":3,"kind":"screen","name":format!("{}Screen", title.replace(' ', "")),"body":[
            {"id":"title","c":"text","props":{"content":{"text":title}}}]})
        .to_string()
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
            // The packaged studio page the server fills the token into.
            std::fs::create_dir_all(dir.path().join("studio")).unwrap();
            std::fs::write(dir.path().join("studio/index.html"), "<html><head><title>Studio</title></head></html>").unwrap();
            let service = DesignService::with_vocab(dir.path().to_owned(), kit_vocabulary());
            // Never the `idealyst` of the machine the tests run on.
            let renderer = Renderer::with_command(dir.path().to_owned(), dir.path().join("idealyst"));
            let live = Live::start_with(service, dir.path().to_owned(), Some(0), false, renderer).unwrap();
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

        /// Send `method target` with `headers` and `body`; the answer's
        /// status and body.
        fn send(&self, method: &str, target: &str, headers: &[(&str, String)], body: &[u8]) -> (u16, String) {
            let mut stream = TcpStream::connect(("127.0.0.1", self.live.port())).unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
            let mut head = format!("{method} {target} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n", self.live.port());
            if !headers.iter().any(|(n, _)| n.eq_ignore_ascii_case("Content-Length") || n.eq_ignore_ascii_case("Transfer-Encoding")) {
                head += &format!("Content-Length: {}\r\n", body.len());
            }
            for (name, value) in headers {
                head += &format!("{name}: {value}\r\n");
            }
            head += "\r\n";
            stream.write_all(head.as_bytes()).unwrap();
            // The server may answer and close before reading it all (a body
            // it refuses): a failed write is part of what's tested.
            let _ = stream.write_all(body);
            let mut answer = Vec::new();
            let _ = stream.read_to_end(&mut answer);
            let answer = String::from_utf8_lossy(&answer).into_owned();
            let status = answer.split(' ').nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
            let body = answer.split_once("\r\n\r\n").map(|(_, b)| b.to_owned()).unwrap_or_default();
            (status, body)
        }

        /// This run's upload token, read from the studio page as the
        /// studio reads it.
        fn token(&self) -> String {
            let (status, page) = self.send("GET", "/", &[], b"");
            assert_eq!(status, 200, "{page}");
            let needle = format!("name=\"{TOKEN_META}\" content=\"");
            let at = page.find(&needle).expect("the token meta") + needle.len();
            page[at..at + TOKEN_BYTES * 2].to_owned()
        }

        /// GET `target`, the whole answer (status line, headers, body).
        fn raw(&self, target: &str) -> String {
            let mut stream = TcpStream::connect(("127.0.0.1", self.live.port())).unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
            write!(&stream, "GET {target} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n\r\n", self.live.port()).unwrap();
            let mut answer = Vec::new();
            let _ = stream.read_to_end(&mut answer);
            String::from_utf8_lossy(&answer).into_owned()
        }

        fn upload(&self, name: &str, body: &[u8], token: Option<&str>) -> (u16, String) {
            let headers: Vec<(&str, String)> = token.map(|t| (TOKEN_HEADER, t.to_owned())).into_iter().collect();
            self.send("POST", &format!("/assets?name={}", query_escape(name)), &headers, body)
        }

        fn stored(&self) -> Vec<String> {
            let dir = self.dir.path().join("assets");
            let mut names: Vec<String> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
            names.sort();
            names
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

    /// The title [`settings`] gave the screen at `path` in this revision.
    fn title(event: &Json, path: &str) -> String {
        let text = &upload(event)["definitions"][path]["body"][0]["props"]["content"]["text"];
        text.as_str().unwrap_or_else(|| panic!("a title in {path}: {event}")).to_owned()
    }

    #[test]
    fn serve_pushes_a_revision_when_the_screen_file_changes() -> Result<()> {
        let project = Project::new(&[("design/settings.screen.json", settings("Settings"))]);
        let mut events = project.events("design/settings.screen.json");
        let (name, first) = read_event(&mut events)?;
        assert_eq!(name, "revision");
        assert_eq!(first["revision"], 1);
        assert_eq!(first["path"], "design/settings.screen.json");
        assert_eq!(title(&first, "design/settings.screen.json"), "Settings");

        project.write("design/settings.screen.json", &settings("Preferences"));
        let (name, second) = read_event(&mut events)?;
        assert_eq!(name, "revision");
        assert_eq!(second["revision"], 2);
        assert_eq!(title(&second, "design/settings.screen.json"), "Preferences");
        Ok(())
    }

    /// design-live's showcase (an app, two screens, three components, a
    /// token set and a theme) as a format-3 project.
    fn showcase() -> Vec<(&'static str, String)> {
        let f = |name: &str| std::fs::read_to_string(format!("{}/../live/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap();
        vec![
            ("design/tokens.json", f("tokens.json")),
            ("design/themes/brand.theme.json", f("brand.theme.json")),
            ("design/badge.component.json", f("badge.component.json")),
            ("design/card.component.json", f("showcase/card.component.json")),
            ("design/tabs.component.json", f("showcase/tabs.component.json")),
            ("design/home.screen.json", f("showcase/home.screen.json")),
            ("design/about.screen.json", f("showcase/about.screen.json")),
            ("design/showcase.app.json", f("showcase/showcase.app.json")),
        ]
    }

    fn upload(event: &Json) -> Json {
        serde_json::from_str(event["source"].as_str().expect("a revision's source")).unwrap()
    }

    /// The live preview's format-3 upload: an app brings every screen and
    /// the components they place, keyed as the interpreter names them, with
    /// its token set, theme and the manifest.
    #[test]
    fn serve_pushes_a_format3_app_with_what_it_uses() -> Result<()> {
        let project = Project::new(&showcase());
        let mut events = project.events("design/showcase.app.json");
        let (name, event) = read_event(&mut events)?;
        assert_eq!(name, "revision", "{event}");
        let u = upload(&event);
        assert_eq!(u["format"], 3);
        assert_eq!(u["kind"], "app");
        assert_eq!(u["root"], "design/home.screen.json");
        let keys: Vec<&str> = u["definitions"].as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(keys, ["app::Badge", "app::Card", "app::Tabs", "design/about.screen.json", "design/home.screen.json"]);
        assert_eq!(u["offered"], json!(["brand"]));
        assert_eq!(u["theme"], "brand");
        assert_eq!(u["themes"][0]["name"], "brand");
        assert_eq!(u["tokens"]["name"], "AppTokens");
        assert!(u["manifest"]["primitives"].is_array());
        Ok(())
    }

    /// T-30.3: a design starts in idea's own theme, read from its source with
    /// nothing built, in either mode; an app's Rust theme that takes the rest
    /// from idea moves the shades made from what it changes; and a theme file
    /// may extend one with no token set in the project.
    #[test]
    fn t30_a_design_draws_in_a_rust_theme_and_extends_one() -> Result<()> {
        const APP: &str = "design/home.app.json";
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(3).unwrap();
        let home = json!({"format": 3, "kind": "screen", "name": "Home", "sheets": {"page": {"base": {"background": {"token": "intent-primary-soft-bg-hover"}}}},
            "body": [{"id": "page", "c": "view", "props": {"style": {"sheet": "page"}}}]});
        let app = json!({"format": 3, "kind": "app", "name": "Home", "navigator": "swap",
            "routes": [{"id": "home", "path": "/", "label": "Home", "screen": "design/home.screen.json"}],
            "themes": ["idea_theme::idea", "app::acme", "design/themes/ocean.theme.json"]});
        let ocean = json!({"format": 3, "kind": "theme", "name": "ocean", "extends": "app::acme",
            "modes": {"dark": {"tokens": {"color-surface": {"color": "#001122"}}}}});
        let manifest = format!(
            "[package]\nname = \"scratch-app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[workspace]\n[dependencies]\nidea-theme = {{ path = {:?} }}\nruntime-core = {{ path = {:?} }}\n",
            repo.join("crates/ui/idea-theme"),
            repo.join("crates/runtime/core"),
        );
        let theme = |fun: &str, mode: &str, base: &str| {
            format!(
                "#[theme(name = \"acme\", mode = \"{mode}\", scheme = \"{mode}\")]\npub fn {fun}() -> IdeaThemeDefaults {{\n    let base = {base}();\n    \
                 IdeaThemeDefaults {{\n        intents: Intents {{ primary: IntentColors {{ soft_bg: \"#FFEEDD\".into(), ..base.intents.primary }}, ..base.intents }},\n        ..base\n    }}\n}}\n"
            )
        };
        let source = format!(
            "use idea_theme::{{dark_theme, light_theme, IdeaThemeDefaults, IntentColors, Intents}};\nuse runtime_core::theme;\n{}{}",
            theme("acme", "light", "light_theme"),
            theme("acme_dark", "dark", "dark_theme")
        );
        let project = Project::new(&[
            ("Cargo.toml", manifest),
            // The framework's own manifests name its registry.
            (".cargo/config.toml", "[registries.idealyst]\nindex = \"sparse+https://crates.idealyst.io/index/\"\n".into()),
            ("Cargo.lock", std::fs::read_to_string(repo.join("Cargo.lock"))?),
            ("src/lib.rs", "mod theme;\n".into()),
            ("src/theme.rs", source),
            ("design/home.screen.json", home.to_string()),
            ("design/themes/ocean.theme.json", ocean.to_string()),
            (APP, app.to_string()),
        ]);
        let service = DesignService::with_vocab(project.dir.path().to_owned(), Default::default());
        let (catalogued, note) = service.catalogue(service.polled().as_deref());
        assert_eq!((note, &catalogued.problems), (None, &Vec::new()));
        let u: Json = serde_json::from_str(&source3(project.dir.path(), APP, &catalogued).map_err(anyhow::Error::msg)?)?;
        assert_eq!((&u["theme"], &u["tokens"]), (&json!("idea_theme::idea"), &Json::Null));
        assert_eq!(u["offered"], json!(["idea_theme::idea", "app::acme", "ocean"]));
        let own: Vec<&String> = u["rust_tokens"].as_object().unwrap().keys().collect();
        assert_eq!(own, ["app::acme", "idea_theme::idea"]);
        assert_eq!(u["themes"][1]["extends"], "idea_theme::idea");
        let shade = |theme: usize, mode: usize, token: &str| u["resolved"][theme]["modes"][mode]["values"][token].clone();
        let hover = "intent-primary-soft-bg-hover";
        assert_eq!((u["resolved"][0]["modes"][1]["name"].as_str(), shade(0, 1, "color-background")["theme"].as_str()), (Some("dark"), Some("idea_theme::idea")));
        assert_ne!(shade(0, 1, "color-background"), shade(0, 0, "color-background"));
        for mode in [0, 1] {
            assert_ne!(shade(1, mode, hover)["value"], shade(0, mode, hover)["value"], "made from what acme changes");
            assert_eq!(shade(1, mode, hover)["theme"], "idea_theme::idea", "by idea's formula");
            assert_eq!(shade(1, mode, "color-text"), shade(0, mode, "color-text"));
            assert_eq!(shade(2, mode, hover)["value"], shade(1, mode, hover)["value"]);
        }
        assert_eq!(shade(2, 1, "color-surface")["value"], json!({"color": "#001122"}));

        // Generated Rust has no fn of acme's to take the rest from, so ocean
        // is written out, over the tokens acme brings.
        let read = format3::Project::load(project.dir.path()).with_rust(&catalogued);
        let (files, _) = format3::generate(&read, "design/themes/ocean.theme.json", &Default::default()).map_err(anyhow::Error::msg)?;
        assert_eq!(files.len(), 1);
        let text = &files[0].text;
        for needle in ["#[theme(name = \"ocean\", mode = \"dark\", scheme = \"dark\")]", "#001122", "#FFEEDD"] {
            assert!(text.contains(needle), "{needle}: {text}");
        }
        assert!(!text.contains("acme"), "{text}");

        // A theme that can't be read is named where it is wrong.
        project.write("src/theme.rs", "#[theme(name = \"acme\", mode = \"light\")]\npub fn acme() -> IdeaThemeDefaults {\n    made_elsewhere()\n}\n");
        let service = DesignService::with_vocab(project.dir.path().to_owned(), Default::default());
        let broken = service.catalogue(service.polled().as_deref()).0;
        let error = source3(project.dir.path(), APP, &broken).unwrap_err();
        assert!(error.contains("app::acme") && error.contains("src/theme.rs:"), "{error}");
        Ok(())
    }

    /// Review finding 18: a record's fields reached the studio sorted by
    /// name. The upload carries their declared order.
    #[test]
    fn regression_review_18_the_upload_carries_record_field_order() -> Result<()> {
        // Text, not `json!`, whose objects sort their keys.
        let component = r#"{"format": 3, "kind": "component", "name": "Row", "props": [
            {"name": "people", "type": {"list": {"record": {"name": "text", "age": "number", "pet": {"record": {"nick": "text", "kind": "text"}}}}}, "default": {"list": []}},
            {"name": "title", "type": "text", "default": {"text": ""}}
        ], "body": [{"id": "t", "c": "text", "props": {"content": {"prop": "title"}}}]}"#;
        let project = Project::new(&[("design/row.component.json", component.to_string())]);
        let mut events = project.events("design/row.component.json");
        let (name, event) = read_event(&mut events)?;
        assert_eq!(name, "revision", "{event}");
        let pet = json!([["nick", null], ["kind", null]]);
        assert_eq!(upload(&event)["field_order"], json!({"people": [["name", null], ["age", null], ["pet", pet]]}));
        Ok(())
    }

    /// A component draws alone, with only what it places; an edit to the
    /// theme it reads pushes a revision; a component that fails its check
    /// is a problem naming it.
    #[test]
    fn serve_follows_a_format3_component_and_the_files_it_reads() -> Result<()> {
        let project = Project::new(&showcase());
        let mut events = project.events("design/card.component.json");
        let (_, first) = read_event(&mut events)?;
        let u = upload(&first);
        assert_eq!(u["kind"], "component");
        assert_eq!(u["root"], "app::Card");
        assert_eq!(u["definitions"].as_object().unwrap().keys().collect::<Vec<_>>(), ["app::Card"]);

        let theme = showcase()[1].1.replace("#FFFFFF", "#FAFAFA");
        project.write("design/themes/brand.theme.json", &theme);
        let (name, second) = read_event(&mut events)?;
        assert_eq!(name, "revision");
        assert!(upload(&second)["themes"][0].to_string().contains("#FAFAFA"));

        let card = showcase()[3].1.replace("color-surface", "color-nowhere");
        project.write("design/card.component.json", &card);
        let (name, third) = read_event(&mut events)?;
        assert_eq!(name, "problem", "{third}");
        assert!(third["error"].as_str().unwrap().contains("color-nowhere"), "{third}");
        Ok(())
    }

    /// A screen that places a broken component is refused, naming the
    /// component's file.
    #[test]
    fn a_format3_screen_names_the_broken_component_it_places() {
        let files = showcase();
        let dir = tempfile::tempdir().unwrap();
        for (path, body) in &files {
            let body = if *path == "design/tabs.component.json" { body.replace("color-primary", "color-nowhere") } else { body.clone() };
            let file = dir.path().join(path);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, body).unwrap();
        }
        let error = source3(dir.path(), "design/home.screen.json", &Default::default()).unwrap_err();
        assert!(error.contains("design/tabs.component.json"), "{error}");
        let theme = source3(dir.path(), "design/themes/brand.theme.json", &Default::default()).unwrap_err();
        assert!(theme.contains("theme file"), "{theme}");
    }

    /// A controlled component for the studio's harness: `checked` with an
    /// `on_change` that `updates` it, and a sheet that reads a colour token.
    fn check_component() -> String {
        json!({
            "format": 3, "kind": "component", "name": "Check",
            "props": [
                {"name": "checked", "type": "bool", "default": {"bool": false}},
                {"name": "label", "type": "text", "default": {"text": "Accept"}, "label": true},
                {"name": "on_change", "type": {"event": ["bool"]}, "optional": true, "updates": "checked"}
            ],
            "sheets": {"row": {"base": {"background": {"token": "color-surface"}, "padding": {"token": "spacing-sm"}}}},
            "body": [
                {"id": "row", "c": "pressable",
                 "props": {"style": {"sheet": "row"}, "on_click": {"emit": "on_change", "args": [{"not": {"prop": "checked"}}]}},
                 "children": [
                    {"id": "state", "if": {"prop": "checked"},
                     "then": [{"id": "on", "c": "text", "props": {"content": {"text": "Checked"}}}],
                     "else": [{"id": "off", "c": "text", "props": {"content": {"text": "Unchecked"}}}]},
                    {"id": "label", "c": "text", "props": {"content": {"prop": "label"}}}
                 ]}
            ]
        })
        .to_string()
    }

    /// Poll `test` (a JS expression) in the page until it is true.
    fn wait_for(b: &mut crate::browser::Browser, test: &str, what: &str) -> Result<()> {
        wait_within(b, Duration::from_secs(30), test, what)
    }

    fn wait_within(b: &mut crate::browser::Browser, limit: Duration, test: &str, what: &str) -> Result<()> {
        let start = Instant::now();
        while b.evaluate(&format!("(()=>{{try{{return !!({test})}}catch(e){{return false}}}})()"))? != true {
            if start.elapsed() > limit {
                let said = "[document,...[...document.querySelectorAll('iframe')].map(f=>f.contentDocument)].map(d=>d.body.innerText)";
                anyhow::bail!("timed out waiting for {what}: {}", b.evaluate(said)?)
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        Ok(())
    }

    /// Press at the centre of `find` (a JS expression giving an element and
    /// the iframe it is in, or `null` for the page), with real mouse events.
    fn press(b: &mut crate::browser::Browser, frame: Option<usize>, label: &str) -> Result<()> {
        let doc = match frame {
            Some(i) => format!("document.querySelectorAll('iframe')[{i}]"),
            None => "null".into(),
        };
        let xy = b.evaluate(&format!(
            r#"(()=>{{
            const f={doc}, d=f?f.contentDocument:document
            const e=[...d.querySelectorAll('*')].reverse().find(e=>e.textContent.trim()==={label:?})
            if(!e)throw Error(d.body.innerText)
            const r=e.getBoundingClientRect()
            if(!f)return [r.x+r.width/2,r.y+r.height/2]
            const outer=f.getBoundingClientRect(), k=outer.width/f.offsetWidth
            return [outer.left+(r.x+r.width/2)*k, outer.top+(r.y+r.height/2)*k]
        }})()"#
        ))?;
        for kind in ["mousePressed", "mouseReleased"] {
            b.call("Input.dispatchMouseEvent", json!({"type":kind,"button":"left","clickCount":1,"x":xy[0],"y":xy[1]}))?;
        }
        Ok(())
    }

    /// Pick `to` in the studio's mode select, which reads `from`, and wait
    /// for the select to read `to`. The menu is first drawn below its
    /// trigger, past the foot of the window, and then placed above it, so
    /// its option is pressed only once it has held one position and is what
    /// the page would hit there. A press sent earlier hits nothing.
    fn choose_mode(b: &mut crate::browser::Browser, from: &str, to: &str) -> Result<()> {
        press(b, None, from)?;
        let option = format!("[...document.querySelectorAll('*')].reverse().find(e=>e.textContent.trim()==={to:?})");
        wait_for(b, "document.body.innerText.includes('Light + dark')", "the mode options")?;
        wait_for(b, &format!(
            "(()=>{{const e={option},r=e.getBoundingClientRect(),at=r.x+','+r.y,held=window.__at===at;window.__at=at;\
             return held&&e.contains(document.elementFromPoint(r.x+r.width/2,r.y+r.height/2))}})()"
        ), "the placed option")?;
        press(b, None, to)?;
        // Only the open menu has a **Light** row, and the closed select's
        // text is the one element that reads `to`.
        let leaves = "[...document.querySelectorAll('*')].filter(e=>!e.children.length).map(e=>e.textContent.trim())";
        wait_for(b, &format!("(t=>t.includes({to:?})&&!t.includes('Light'))({leaves})"), "the select to read the picked mode")
    }

    /// The format-3 studio in Chromium (spec 3868 WP-F, T-7's format-3
    /// half): a component draws with its theme; a click in a render
    /// reports `on_change(true)`, which the harness holds as `checked` and
    /// every render redraws with (the `updates` pairing); the mode select
    /// re-tints the renders in place; Light + dark shows each width in both
    /// modes; and `design_preview`'s format-3 path draws the same upload.
    #[test]
    #[ignore = "requires packaged release and headless Chromium"]
    fn studio_drives_a_format3_component_with_the_harness_and_modes() -> Result<()> {
        let mut files = showcase();
        files.push(("design/check.component.json", check_component()));
        let project = Project::new(&files);
        // The packaged studio and renderer, served as `design-mcp serve` does.
        let live = Live::start(DesignService::new(project.dir.path().to_owned(), false), Live::assets()?, Some(0), false)?;
        let mut b = crate::browser::Browser::launch_at(Some("about:blank"))?;
        b.call("Emulation.setDeviceMetricsOverride", json!({"width":1600,"height":1000,"deviceScaleFactor":1,"mobile":false}))?;
        // **System** must draw light whatever this machine is set to, or
        // picking **Dark** changes no colour and proves nothing.
        b.call("Emulation.setEmulatedMedia", json!({"features":[{"name":"prefers-color-scheme","value":"light"}]}))?;
        b.call("Page.navigate", json!({"url": live.url(Some("design/check.component.json"))}))?;
        let frames_say = |n: usize, text: &str| {
            format!("(()=>{{const f=[...document.querySelectorAll('iframe')];return f.length==={n}&&f.every(f=>f.contentDocument.body.innerText.includes({text:?}))}})()")
        };
        wait_for(&mut b, &frames_say(2, "Unchecked"), "phone and desktop renders")?;
        wait_for(&mut b, "document.body.innerText.includes('Use the component in a frame')", "the props harness and event log")?;
        let page = b.evaluate("document.body.innerText")?.as_str().unwrap_or_default().to_owned();
        for text in ["Props", "checked", "label", "Events", "Both", "System"] {
            assert!(page.contains(text), "{text:?} in {page}");
        }

        // The updates pairing: the render reports, the harness holds, every
        // render redraws.
        press(&mut b, Some(0), "Accept")?;
        wait_for(&mut b, "document.body.innerText.includes('on_change(true)')&&document.body.innerText.includes('→ checked')", "the event in the log")?;
        wait_for(&mut b, &frames_say(2, "Checked"), "both renders checked")?;

        // Dark re-tints in place: same frames, a new surface colour.
        let surface = |i: usize| {
            format!("getComputedStyle(document.querySelectorAll('iframe')[{i}].contentDocument.documentElement).getPropertyValue('--color-surface').trim().toLowerCase()")
        };
        b.evaluate("document.querySelectorAll('iframe').forEach(f=>f.contentWindow.__kept=1)")?;
        // The mode select: its trigger reads the current mode, and its
        // options are drawn once it is open.
        choose_mode(&mut b, "System", "Dark")?;
        wait_for(&mut b, &format!("{}==='#171a20'", surface(0)), "the dark surface")?;
        assert_eq!(b.evaluate("[...document.querySelectorAll('iframe')].every(f=>f.contentWindow.__kept===1)")?, true, "switched in place");
        assert_eq!(b.evaluate(&frames_say(2, "Checked"))?, true, "the harness's value stays");

        // Light + dark: every width twice, a row of light over a row of dark.
        choose_mode(&mut b, "Dark", "Light + dark")?;
        wait_for(&mut b, &frames_say(4, "Checked"), "four renders")?;
        assert_eq!(b.evaluate(&surface(0))?, "#ffffff");
        assert_eq!(b.evaluate(&surface(2))?, "#171a20");
        wait_for(&mut b, "document.body.innerText.includes('Phone · Dark · 390')", "the captions name the mode")?;

        // design_preview's format-3 path: the same upload, still.
        let source = source3(project.dir.path(), "design/check.component.json", &Default::default()).map_err(anyhow::Error::msg)?;
        let mut still = crate::browser::Browser::launch(Some(project.dir.path().to_owned()))?;
        let request = json!({"source": source, "mode": "dark", "props": {"checked": {"bool": true}}});
        let (outline, _) = still.render(&request, 390, false)?;
        assert!(outline.contains("Checked") && outline.contains("Accept"), "{outline}");
        assert!(outline.contains("Format 3 · theme brand · dark · Check"), "{outline}");
        Ok(())
    }

    /// T-35, UC-2 to UC-4 and UC-8 (spec 3868 §8.7), with the real command:
    /// a wrapper around a hand-written component with state of its own.
    #[test]
    #[ignore = "requires packaged release, headless Chromium and the idealyst command; builds a scratch project"]
    fn t35_a_projects_own_components_draw_and_build_again_in_the_studio() -> Result<()> {
        const PATH: &str = "app::Panel";
        const COUNTER: &str = "use idealyst::{component, signal, ui, Element};\n\n\
            /// Counts its presses.\n#[component]\npub fn Counter() -> Element {\n    let count = signal(0);\n    \
            ui! { view {\n        text { move || format!(\"count={}\", count.get()) }\n        \
            button(label = \"bump\", on_click = move || count.set(count.get() + 1))\n    } }\n}\n";
        // One that stops as it is built, one as it is mounted.
        const STOPS: &str = "use idealyst::{component, ui, Element};\n\n\
            /// Needs a session.\n#[component]\npub fn Early() -> Element {\n    let session: Option<String> = None;\n    let name = session.expect(\"no session\");\n    ui! { text { name } }\n}\n\n\
            /// Reads a list that is empty.\n#[component]\npub fn Late() -> Element {\n    let list: Vec<String> = Vec::new();\n    ui! { text { move || list.first().cloned().expect(\"empty list\") } }\n}\n";
        let panel = |inside: &str| {
            format!(
                "use idealyst::{{component, ui, Element}};\nuse crate::{{counter::Counter, stops::{{Early, Late}}}};\n\n\
                 /// A counter under a title.\n#[component(declarative)]\npub fn Panel(title: String) -> Element {{\n    \
                 ui! {{ view {{ text {{ title }} Counter() {inside} }} }}\n}}\n"
            )
        };
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(3).unwrap();
        let project = Project::new(&[
            (
                "Cargo.toml",
                format!("[package]\nname = \"t35-app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[workspace]\n[dependencies]\nidealyst = {{ path = {:?} }}\n", repo.join("crates/idealyst")),
            ),
            (".cargo/config.toml", "[registries.idealyst]\nindex = \"sparse+https://crates.idealyst.io/index/\"\n".into()),
            ("Cargo.lock", std::fs::read_to_string(repo.join("Cargo.lock"))?),
            ("src/lib.rs", "pub mod counter;\npub mod panel;\npub mod stops;\n".into()),
            ("src/counter.rs", COUNTER.into()),
            ("src/stops.rs", STOPS.into()),
            ("src/panel.rs", panel("")),
        ]);
        // CARGO_TARGET_DIR outlives the project, and an earlier run's builds
        // are in it.
        let kept = design_mcp::project::Project::find_renderers(project.dir.path())?;
        let clear = || match std::fs::remove_dir_all(kept.parent().unwrap()) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        };
        clear()?;
        let live = Live::start(DesignService::new(project.dir.path().to_owned(), false), Live::assets()?, Some(0), false)?;
        let mut b = crate::browser::Browser::launch_at(Some("about:blank"))?;
        b.call("Emulation.setDeviceMetricsOverride", json!({"width":1600,"height":1000,"deviceScaleFactor":1,"mobile":false}))?;
        b.call("Page.navigate", json!({"url": live.url(Some(PATH))}))?;
        let all = |has: &[&str], not: &[&str]| {
            format!(
                "(()=>{{const f=[...document.querySelectorAll('iframe')].map(f=>f.contentDocument.body.innerText);\
                 return f.length===2&&f.every(t=>{has:?}.every(x=>t.includes(x))&&!{not:?}.some(x=>t.includes(x)))}})()"
            )
        };
        let says = |text: &str| format!("document.body.innerText.includes({text:?})");
        let builds = || std::fs::read_dir(&kept).map(Iterator::count);

        // Boxed by the stock renderer, until someone asks for a build.
        wait_for(&mut b, &all(&["app::Counter"], &["count="]), "the counter's box")?;
        wait_for(&mut b, &says("until the project is built"), "the offer to build")?;
        press(&mut b, None, "Build")?;
        wait_within(&mut b, Duration::from_secs(1800), &all(&["count=0"], &["app::Counter"]), "the counter itself")?;

        // It counts, and a prop from the harness reaches the wrapper.
        press(&mut b, Some(0), "bump")?;
        press(&mut b, Some(1), "bump")?;
        wait_for(&mut b, &all(&["count=1"], &[]), "both counters pressed")?;
        b.evaluate("document.querySelector('input[aria-label=\"title\"]').focus()")?;
        b.call("Input.insertText", json!({"text": "Mine"}))?;
        wait_for(&mut b, &all(&["Mine", "count=1"], &[]), "the title from the harness")?;

        // UC-3: a wrapper edit draws in place, with no build.
        project.write("src/panel.rs", &panel("text { \"wrapped\" }"));
        wait_for(&mut b, &all(&["Mine", "count=1", "wrapped"], &[]), "the wrapper's edit, with the count kept")?;
        assert_eq!(builds()?, 1);

        // UC-4: an edit to the counter's Rust builds once more, by itself.
        project.write("src/counter.rs", &COUNTER.replace("count={}", "tally={}"));
        wait_within(&mut b, Duration::from_secs(1800), &all(&["Mine", "tally=0", "wrapped"], &["count="]), "the counter's edit, with the title kept")?;
        assert_eq!(builds()?, 2);

        // UC-8: a component that stops is boxed with what it said, whenever
        // it stops, and the rest draws.
        for (component, message) in [("Early", "no session"), ("Late", "empty list")] {
            let path = format!("app::{component}");
            project.write("src/panel.rs", &panel(&format!("{component}()")));
            wait_for(&mut b, &all(&["Mine", "tally=0", &path, message], &["wrapped"]), &format!("{component}'s box in place"))?;
            wait_for(&mut b, &says(&format!("{path} stopped with an error: {message}")), "what stopped")?;
            // The frames load afresh with it, and it stops them again.
            b.evaluate("document.querySelectorAll('iframe').forEach(f=>f.contentWindow.__kept=1)")?;
            press(&mut b, None, "Try again")?;
            wait_for(&mut b, &format!("{}&&[...document.querySelectorAll('iframe')].every(f=>!f.contentWindow.__kept)", all(&["Mine", "tally=0", &path, message], &[])), &format!("{component}'s box in a fresh frame"))?;
            // Mended: Try again draws the design as it is.
            project.write("src/panel.rs", &panel("text { \"mended\" }"));
            wait_for(&mut b, &all(&["mended"], &[&path]), "the wrapper without it")?;
            press(&mut b, None, "Try again")?;
            wait_for(&mut b, &format!("!{}&&{}", says("stopped with an error"), all(&["mended", "tally=0"], &[])), "nothing left to say")?;
        }
        assert_eq!(builds()?, 2, "no build was made of data");
        clear()?;
        Ok(())
    }

    /// The stock renderer linked no idea-ui-layout preview, so a design
    /// placing one of its components drew a placeholder while the
    /// vocabulary offered all of them.
    #[test]
    #[ignore = "requires packaged release and headless Chromium"]
    fn regression_stock_renderer_draws_idea_ui_layout_components() -> Result<()> {
        const PATH: &str = "design/empty.screen.json";
        let screen = json!({"format": 3, "kind": "screen", "name": "Empty", "body": [
            {"id": "state", "c": "idea_ui_layout::StateMessage", "native": true,
             "props": {"title": {"text": "Nothing here yet"}}}]});
        let project = Project::new(&[(PATH, screen.to_string())]);
        let catalogued = DesignService::new(project.dir.path().to_owned(), false).catalogue(None).0;
        let source = source3(project.dir.path(), PATH, &catalogued).map_err(anyhow::Error::msg)?;
        let mut still = crate::browser::Browser::launch(None)?;
        let (outline, _) = still.render(&json!({"source": source}), 390, false)?;
        assert!(outline.contains("Nothing here yet") && !outline.contains("not in the native node catalog"), "{outline}");
        Ok(())
    }

    #[test]
    fn serve_assembles_an_app_from_its_route_screens() -> Result<()> {
        let app = json!({"format":3,"kind":"app","name":"Workspace","navigator":"swap","routes":[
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
        let source = upload(&first);
        assert_eq!(source["app"]["name"], "Workspace");
        assert_eq!(title(&first, "design/general.screen.json"), "General");
        assert_eq!(title(&first, "design/alerts.screen.json"), "Alerts");

        // A screen the app names is watched as well as the app file.
        project.write("design/alerts.screen.json", &settings("Notifications"));
        let (name, second) = read_event(&mut events)?;
        assert_eq!(name, "revision");
        assert_eq!(title(&second, "design/alerts.screen.json"), "Notifications");
        Ok(())
    }

    #[test]
    fn serve_reports_bad_json_as_a_problem_and_keeps_serving() -> Result<()> {
        let project = Project::new(&[("design/settings.screen.json", settings("Settings"))]);
        let mut events = project.events("design/settings.screen.json");
        assert_eq!(read_event(&mut events)?.0, "revision");

        project.write("design/settings.screen.json", "{\"format\":3,");
        let (name, problem) = read_event(&mut events)?;
        assert_eq!(name, "problem");
        assert_eq!(problem["revision"], 2);
        assert!(problem["error"].as_str().unwrap().contains("design/settings.screen.json"), "{problem}");

        // A check failure is a problem too, named by file.
        let unknown = settings("Settings").replacen("\"c\":\"text\"", "\"c\":\"txet\"", 1);
        assert!(unknown.contains("txet"));
        project.write("design/settings.screen.json", &unknown);
        let (name, problem) = read_event(&mut events)?;
        assert_eq!(name, "problem", "{problem}");
        assert_eq!(problem["problems"][0]["file"], "design/settings.screen.json", "{problem}");

        project.write("design/settings.screen.json", &settings("Fixed"));
        let (name, fixed) = read_event(&mut events)?;
        assert_eq!(name, "revision");
        assert_eq!(title(&fixed, "design/settings.screen.json"), "Fixed");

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

    /// D-75: a path outside `--project` is refused before the file is
    /// opened, so nothing in it reaches the page. The file exists and is a
    /// format-3 design: asking for a missing one would not show whether the
    /// server opened it.
    #[test]
    fn regression_serve_refuses_an_existing_file_outside_the_project_unread() -> Result<()> {
        let project = Project::new(&[("design/settings.screen.json", settings("Settings"))]);
        let parent = project.dir.path().parent().context("the project's parent")?;
        let mut outside = tempfile::Builder::new().suffix(".screen.json").tempfile_in(parent)?;
        outside.write_all(json!({"format": 3, "kind": "screen", "name": "OutsideSecret", "body": [
            {"id": "secret_node", "c": "secret_primitive"}]}).to_string().as_bytes())?;
        let path = format!("../{}", outside.path().file_name().context("a file name")?.to_string_lossy());

        let (name, problem) = read_event(&mut project.events(&path))?;
        assert_eq!(name, "problem", "{problem}");
        assert_eq!(problem["error"], "expected a relative JSON path under --project", "{problem}");
        let sent = problem.to_string();
        assert!(!sent.contains("secret") && !sent.contains("Secret"), "{sent}");
        Ok(())
    }

    /// The next event named `name`, skipping others.
    fn read_named(reader: &mut impl std::io::BufRead, name: &str) -> Result<Json> {
        loop {
            let (got, data) = read_event(reader)?;
            if got == name {
                return Ok(data);
            }
        }
    }

    /// The entry for `path` in a list the project stream sent.
    fn find<'a>(list: &'a Json, path: &str) -> &'a Json {
        list.as_array().into_iter().flatten().find(|e| e["path"] == path).unwrap_or_else(|| panic!("{path} in {list}"))
    }

    /// S-1: a list entry carries `name`, `format`, `errors` and `revision`,
    /// and `revision` changes on a save.
    #[test]
    fn s1_a_list_entry_carries_name_format_errors_and_revision() -> Result<()> {
        let mut files = showcase();
        // A retired format-2 file stays listed, without a check.
        files.push(("design/old.screen.json", json!({"format":2,"kind":"screen","name":"Old"}).to_string()));
        let project = Project::new(&files);
        let mut events = project.events_at("/live/project");
        let first = read_named(&mut events, "models")?;
        let card = find(&first["models"], "design/card.component.json").clone();
        assert_eq!((card["name"].clone(), card["format"].clone(), card["errors"].clone()), (json!("Card"), json!(3), json!(0)), "{card}");
        assert!(card["revision"].as_u64().is_some_and(|r| r > 0), "{card}");
        let old = find(&first["models"], "design/old.screen.json");
        assert_eq!(old["format"], 2);
        assert!(old.get("errors").is_none(), "no check for format 2: {old}");

        let broken = showcase()[3].1.replace("color-surface", "color-nowhere");
        project.write("design/card.component.json", &broken);
        let second = read_named(&mut events, "models")?;
        let saved = find(&second["models"], "design/card.component.json");
        assert!(saved["errors"].as_u64().unwrap() > 0, "{saved}");
        assert!(saved["revision"].as_u64() > card["revision"].as_u64(), "{saved} after {card}");
        assert_eq!(second["written"], json!(["design/card.component.json"]));
        Ok(())
    }

    /// S-2: the token set and themes are listed apart, each with its own
    /// problems, and writing one never names a design to follow.
    #[test]
    fn s2_token_and_theme_files_are_listed_with_their_problems() -> Result<()> {
        let project = Project::new(&showcase());
        let mut events = project.events_at("/live/project");
        let first = read_named(&mut events, "models")?;
        assert!(first["models"].as_array().unwrap().iter().all(|m| !["tokens", "theme"].contains(&m["kind"].as_str().unwrap())), "{first}");
        let tokens = find(&first["themes"], "design/tokens.json");
        assert_eq!((tokens["kind"].clone(), tokens["name"].clone(), tokens["errors"].clone()), (json!("tokens"), json!("AppTokens"), json!(0)));
        let brand = find(&first["themes"], "design/themes/brand.theme.json");
        assert_eq!((brand["kind"].clone(), brand["default"].clone()), (json!("theme"), json!(true)), "{brand}");
        assert_eq!(brand["problems"], json!([]));
        assert!(brand["resolved"]["modes"][0]["values"].is_object(), "{brand}");

        let theme = showcase()[1].1.replace("\"color-surface\"", "\"color-nowhere\"");
        project.write("design/themes/brand.theme.json", &theme);
        let second = read_named(&mut events, "models")?;
        assert_eq!(second["written"], json!([]), "a theme is not a design to follow");
        let brand = find(&second["themes"], "design/themes/brand.theme.json");
        assert!(brand["errors"].as_u64().unwrap() > 0, "{brand}");
        assert!(brand["problems"].to_string().contains("color-nowhere"), "{brand}");

        project.write("design/themes/brand.theme.json", "{\n  \"format\": 3,");
        let third = read_named(&mut events, "models")?;
        let brand = find(&third["themes"], "design/themes/brand.theme.json");
        assert_eq!((brand["unreadable"].clone(), brand["problems"][0]["rule"].clone()), (json!(true), json!("json")), "{brand}");
        assert_eq!(brand["problems"][0]["line"], 2);
        Ok(())
    }

    /// UI-10 groups a theme's values by the token set's groups in the file's
    /// order, which only arrays keep through JSON.
    #[test]
    fn s2_the_token_set_lists_its_groups_in_file_order() -> Result<()> {
        let set = r#"{"format":3,"kind":"tokens","name":"T","groups":{
            "type":{"size_md":"length"},"color":{"surface":"color","accent":"color"}}}"#;
        let project = Project::new(&[("design/tokens.json", set.to_string())]);
        let first = read_named(&mut project.events_at("/live/project"), "models")?;
        assert_eq!(
            find(&first["themes"], "design/tokens.json")["groups"],
            json!([{"name":"type","tokens":["type-size-md"]},{"name":"color","tokens":["color-surface","color-accent"]}]),
        );
        Ok(())
    }

    /// S-3: an upload gives every offered theme's values per mode, a derived
    /// value's formula and the theme that set each.
    #[test]
    fn s3_an_upload_gives_each_themes_values_with_formula_and_source() {
        let mut files = showcase();
        files.retain(|(p, _)| *p != "design/showcase.app.json");
        let night = json!({"format": 3, "kind": "theme", "name": "night", "extends": "brand",
            "modes": {"light": {"tokens": {"color-surface": {"color": "#EEEEEE"}}}},
            "derive": {"color-text-muted": "mix(color-text, color-surface, 50%)"}});
        files.push(("design/themes/night.theme.json", night.to_string()));
        // The formula computes a token the base leaves unset.
        let mut brand: Json = serde_json::from_str(&files[1].1).unwrap();
        for mode in brand["modes"].as_object_mut().unwrap().values_mut() {
            mode["tokens"].as_object_mut().unwrap().remove("color-text-muted");
        }
        files[1].1 = brand.to_string();
        let tokens: Json = serde_json::from_str(&files[0].1).unwrap();
        assert!(tokens["groups"]["color"]["text_muted"].is_string(), "the fixture's token: {tokens}");

        let project = Project::new(&files);
        let source = source3(project.dir.path(), "design/card.component.json", &Default::default()).unwrap();
        let u: Json = serde_json::from_str(&source).unwrap();
        let themes = u["resolved"].as_array().unwrap();
        assert_eq!(themes.iter().map(|t| t["name"].clone()).collect::<Vec<_>>(), [json!("brand"), json!("night")]);
        let night = &themes[1];
        assert_eq!(night["extends"], "brand");
        let light = night["modes"].as_array().unwrap().iter().find(|m| m["name"] == "light").unwrap();
        let values = &light["values"];
        assert_eq!(values["color-surface"], json!({"value": {"color": "#EEEEEE"}, "theme": "night"}));
        assert_eq!(values["color-text"]["theme"], "brand");
        assert_eq!(values["color-text-muted"]["derive"], "mix(color-text, color-surface, 50%)");
        assert_eq!(values["color-text-muted"]["theme"], "night");
        assert!(values["color-text-muted"]["value"]["color"].as_str().unwrap().starts_with('#'));
    }

    /// S-4: a warning and an error arrive as two records.
    #[test]
    fn s4_a_warning_and_an_error_arrive_as_two_records() -> Result<()> {
        let bad = json!({"format": 3, "kind": "component", "name": "Bad",
            "body": [{"id": "root", "c": "view", "children": [
                {"id": "words", "c": "text", "props": {"content": {"text": "Typed in"}}},
                {"id": "gone", "c": "no_such_primitive"}]}]});
        let mut files = showcase();
        files.push(("design/bad.component.json", bad.to_string()));
        let project = Project::new(&files);
        let (name, event) = read_event(&mut project.events("design/bad.component.json"))?;
        assert_eq!(name, "problem", "{event}");
        let problems = event["problems"].as_array().unwrap();
        let of = |severity: &str| problems.iter().find(|p| p["severity"] == severity).unwrap_or_else(|| panic!("a {severity}: {event}"));
        for p in [of("error"), of("warning")] {
            assert_eq!(p["file"], "design/bad.component.json", "{p}");
            assert!(p["rule"].as_str().is_some_and(|r| !r.is_empty()) && p["message"].is_string(), "{p}");
        }
        assert_eq!((of("error")["node"].clone(), of("warning")["node"].clone()), (json!("gone"), json!("words")), "{event}");
        assert!(event["error"].as_str().unwrap().contains("no_such_primitive"), "the text stays: {event}");

        project.write("design/bad.component.json", "{\n  oops");
        let (_, event) = read_event(&mut project.events("design/bad.component.json"))?;
        let p = &event["problems"][0];
        assert_eq!((p["line"].clone(), p["rule"].clone()), (json!(2), json!("json")), "{event}");
        Ok(())
    }

    /// S-8: the studio's upload seats a component; `design_preview`'s upload
    /// and a screen's don't.
    #[test]
    fn s8_only_the_studios_component_upload_has_a_seat() -> Result<()> {
        let project = Project::new(&showcase());
        let seat = |path: &str| -> Result<Json> {
            let (_, event) = read_event(&mut project.events(path))?;
            Ok(upload(&event)["seat"].clone())
        };
        assert_eq!(seat("design/card.component.json")?, 24);
        assert_eq!(seat("design/home.screen.json")?, Json::Null);
        assert_eq!(seat("design/showcase.app.json")?, Json::Null);
        let still = source3(project.dir.path(), "design/card.component.json", &Default::default()).map_err(anyhow::Error::msg)?;
        assert_eq!(serde_json::from_str::<Json>(&still)?["seat"], Json::Null);
        Ok(())
    }

    #[test]
    fn project_stream_lists_designs_and_names_the_file_just_written() -> Result<()> {
        let project = Project::new(&[("design/settings.screen.json", settings("Settings")), ("package.json", "{}".into())]);
        let mut events = project.events_at("/live/project");
        let (name, first) = read_event(&mut events)?;
        assert_eq!(name, "models", "the design list comes first");
        let listed: Vec<_> = first["models"].as_array().unwrap().iter().map(|m| (m["path"].clone(), m["kind"].clone())).collect();
        assert_eq!(listed, [(json!("design/settings.screen.json"), json!("screen"))], "JSON that isn't a design is left out");
        assert_eq!(first["written"], json!([]));

        project.write("design/profile.screen.json", &settings("Profile"));
        let second = read_named(&mut events, "models")?;
        assert_eq!(second["models"].as_array().unwrap().len(), 2);
        assert_eq!(second["written"], json!(["design/profile.screen.json"]));

        project.write("design/settings.screen.json", &settings("Changed"));
        let third = read_named(&mut events, "models")?;
        assert_eq!(third["written"], json!(["design/settings.screen.json"]));

        // A save that breaks a design keeps it in the list, marked.
        project.write("design/settings.screen.json", "{\"format\":3,");
        let broken = read_named(&mut events, "models")?;
        let entry = find(&broken["models"], "design/settings.screen.json");
        assert_eq!((entry["kind"].clone(), entry["errors"].clone()), (json!("unreadable"), json!(1)), "{broken}");
        Ok(())
    }

    /// LumiTask #4147 bug 12: the studio listed `*.screen.json` files
    /// anywhere in the project, so fixtures and build output sat beside the
    /// project's designs. Only `design/` is listed.
    #[test]
    fn regression_studio_lists_only_design_dir() -> Result<()> {
        let project = Project::new(&[
            ("design/settings.screen.json", settings("Settings")),
            ("tests/fixtures/other.screen.json", settings("Other")),
            ("stray.app.json", "{\"format\":3,".into()),
        ]);
        let mut events = project.events_at("/live/project");
        let first = read_named(&mut events, "models")?;
        let paths: Vec<_> = first["models"].as_array().unwrap().iter().map(|m| m["path"].clone()).collect();
        assert_eq!(paths, [json!("design/settings.screen.json")], "{first}");

        let mut list = String::new();
        project.request("/live", None).read_to_string(&mut list).ok();
        assert!(list.contains("design/settings.screen.json") && !list.contains("other.screen.json") && !list.contains("stray.app.json"), "{list}");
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

    /// A 1×1 PNG a browser decodes.
    pub(crate) const PIXEL: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";

    pub(crate) fn pixel() -> Vec<u8> {
        use base64::Engine as _;
        base64::engine::general_purpose::STANDARD.decode(PIXEL).unwrap()
    }

    /// T-23 (website builder API-11, BR-15): an upload needs this run's
    /// token, and only the studio page carries it.
    #[test]
    fn upload_without_the_token_is_refused_and_writes_nothing() -> Result<()> {
        let project = Project::new(&[]);
        let (status, body) = project.upload("hero.png", &pixel(), None);
        assert_eq!(status, 403, "{body}");
        let (status, _) = project.upload("hero.png", &pixel(), Some("0123456789abcdef0123456789abcdef"));
        assert_eq!(status, 403, "a wrong token");
        assert!(project.stored().is_empty());

        // The page at / carries a fresh token per run, never cached.
        let token = project.token();
        assert_eq!(token.len(), TOKEN_BYTES * 2);
        assert_ne!(token, Project::new(&[]).token(), "another run, another token");
        let head = project.raw("/");
        assert!(head.contains("Cache-Control: no-store"), "{head}");
        Ok(())
    }

    #[test]
    fn upload_with_the_token_stores_the_image_and_reports_it() -> Result<()> {
        let project = Project::new(&[("design/settings.screen.json", settings("Settings"))]);
        let mut events = project.events_at("/live/project");
        assert_eq!(read_named(&mut events, "assets")?, json!({"assets": []}), "the first assets event lists what's there");

        let (status, body) = project.upload("Hero Photo.PNG", &pixel(), Some(&project.token()));
        assert_eq!(status, 200, "{body}");
        let stored: Json = serde_json::from_str(&body)?;
        assert_eq!(stored, json!({"path":"/assets/hero-photo.png","width":1,"height":1,"bytes":pixel().len(),"format":"png"}));
        assert_eq!(std::fs::read(project.dir.path().join("assets/hero-photo.png"))?, pixel());

        // Every open studio hears of it, and the list reports it.
        let event = read_named(&mut events, "assets")?;
        assert_eq!(event["assets"][0]["path"], "/assets/hero-photo.png", "{event}");
        let (status, list) = project.send("GET", "/assets?list", &[], b"");
        assert_eq!(status, 200);
        let list: Json = serde_json::from_str(&list)?;
        assert_eq!(list["assets"][0]["path"], "/assets/hero-photo.png");
        assert_eq!(list["assets"][0]["references"], json!([]));

        // It is served back at its path, typed by content.
        let answer = project.raw("/assets/hero-photo.png");
        assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
        assert!(answer.contains("Content-Type: image/png") && answer.contains("X-Content-Type-Options: nosniff"), "{answer}");
        Ok(())
    }

    #[test]
    fn upload_refuses_text_and_oversize_files() -> Result<()> {
        let project = Project::new(&[]);
        let token = project.token();
        let (status, body) = project.upload("notes.png", b"just some text", Some(&token));
        assert_eq!(status, 415, "{body}");
        assert!(body.contains("not an image"), "{body}");

        // Declared too large: refused before the body is read.
        let max = design_mcp::assets::MAX_BYTES;
        let headers = [(TOKEN_HEADER, token.clone()), ("Content-Length", (max + 1).to_string())];
        let (status, body) = project.send("POST", "/assets?name=big.png", &headers, b"");
        assert_eq!(status, 413, "{body}");

        // Undeclared (chunked) and too large: refused once the limit passes.
        let mut big = pixel();
        big.resize(max + 1, 0);
        let mut chunked = format!("{:x}\r\n", big.len()).into_bytes();
        chunked.extend(&big);
        chunked.extend(b"\r\n0\r\n\r\n");
        let headers = [(TOKEN_HEADER, token.clone()), ("Transfer-Encoding", "chunked".into())];
        let (status, body) = project.send("POST", "/assets?name=big.png", &headers, &chunked);
        assert_eq!(status, 413, "{body}");
        assert!(project.stored().is_empty(), "{:?}", project.stored());
        Ok(())
    }

    #[test]
    fn upload_from_another_origin_is_refused() -> Result<()> {
        let project = Project::new(&[]);
        let headers = [(TOKEN_HEADER, project.token()), ("Origin", "https://attacker.example".into())];
        let (status, body) = project.send("POST", "/assets?name=x.png", &headers, &pixel());
        assert_eq!(status, 403, "{body}");
        assert!(project.stored().is_empty());
        // The studio's own origin passes.
        let headers = [(TOKEN_HEADER, project.token()), ("Origin", format!("http://127.0.0.1:{}", project.live.port()))];
        assert_eq!(project.send("POST", "/assets?name=x.png", &headers, &pixel()).0, 200);
        Ok(())
    }

    #[test]
    fn upload_and_serving_stay_inside_assets() -> Result<()> {
        let project = Project::new(&[("design/settings.screen.json", settings("Settings"))]);
        let (status, body) = project.upload("../../design/evil.png", &pixel(), Some(&project.token()));
        assert_eq!(status, 200, "{body}");
        assert_eq!(serde_json::from_str::<Json>(&body)?["path"], "/assets/design-evil.png");
        assert_eq!(project.stored(), ["design-evil.png"]);
        assert!(!project.dir.path().join("design/evil.png").exists());
        // Reading out of the folder: 404, however it's spelled.
        for target in ["/assets/../design/settings.screen.json", "/assets/%2e%2e/design/settings.screen.json", "/assets/..%2fdesign%2fsettings.screen.json", "/assets/"] {
            let answer = project.raw(target);
            assert!(answer.starts_with("HTTP/1.1 404"), "{target}: {answer}");
        }
        Ok(())
    }

    /// A Cargo project beside a design: its own component, and a dependency
    /// `kit` it calls `ui`, whose panel places a component private to it. Its
    /// macros crate is a stand-in: what a source is read with is this binary's.
    fn rust_project() -> Project {
        Project::new(&rust_files())
    }

    /// [`rust_project`]'s files.
    pub(crate) fn rust_files() -> Vec<(&'static str, String)> {
        let package = |name: &str, deps: &str| format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[dependencies]\n{deps}\n");
        let macros = "runtime-macros = { path = \"../macros\" }";
        let app = package("my-app", "ui = { package = \"kit\", path = \"kit\" }\nruntime-macros = { path = \"macros\" }") + "[workspace]\n";
        vec![
            ("Cargo.toml", app),
            ("src/lib.rs", "mod badge;\n".into()),
            ("src/badge.rs", BADGE.into()),
            ("macros/Cargo.toml", package("runtime-macros", "")),
            ("macros/src/lib.rs", String::new()),
            ("kit/Cargo.toml", package("kit", macros)),
            ("kit/src/lib.rs", "mod panel;\nmod rule;\nmod chart;\npub use panel::Panel;\npub use chart::Chart;\n".into()),
            ("kit/src/panel.rs", "use crate::rule::Rule;\n/// A box.\n#[component(declarative)]\npub fn Panel(children: Children) -> Element {\n    ui! { view { Rule() children } }\n}\n".into()),
            ("kit/src/rule.rs", "#[component(declarative)]\npub fn Rule() -> Element { ui! { view() } }\n".into()),
            ("kit/src/chart.rs", "#[component]\npub fn Chart(title: String, on_pick: Rc<dyn Fn(String)>, paint: Painter) -> Element { draw() }\n".into()),
            (
                "design/home.screen.json",
                json!({"format": 3, "kind": "screen", "name": "Home", "body": [
                    {"id": "panel", "c": "ui::Panel", "children": [{"id": "badge", "c": "app::Badge", "props": {"label": {"text": "New"}}}]},
                    {"id": "chart", "c": "ui::Chart", "native": true, "props": {"title": {"text": "Sales"}}},
                ]})
                .to_string(),
            ),
        ]
    }

    pub(crate) const BADGE: &str = "/// A count.\n#[component(declarative)]\npub fn Badge(label: String) -> Element {\n    ui! { text { label } }\n}\n";

    /// The upload of a `revision` event.
    fn next_upload(events: &mut BufReader<TcpStream>) -> Result<Json> {
        let event = read_named(events, "revision")?;
        Ok(serde_json::from_str(event["source"].as_str().context("a source")?)?)
    }

    /// T-29 points 4 and 5: a drawing carries every definition it reaches,
    /// the Rust ones read from source, and a saved `.rs` file draws again
    /// with no build.
    #[test]
    fn a_saved_rust_component_is_a_new_revision() -> Result<()> {
        let project = rust_project();
        let mut events = project.events("design/home.screen.json");
        let first = next_upload(&mut events)?;
        let keys: Vec<&String> = first["definitions"].as_object().context("definitions")?.keys().collect();
        assert_eq!(keys, ["app::Badge", "design/home.screen.json", "ui::Panel", "ui::Rule"]);
        assert_eq!(first["natives"], json!({"ui::Chart": ["title", "on_pick", "paint"]}));
        assert_eq!(first["crates"], json!({"app": "my_app", "ui": "kit"}), "the renderer knows each crate by its own name");
        assert_eq!(first["rust"], Json::Null);

        // The project's own file, then a path dependency's.
        project.write("src/badge.rs", &BADGE.replace("text { label }", "view { text { label } }"));
        let second = next_upload(&mut events)?;
        assert_eq!(second["definitions"]["app::Badge"]["body"][0]["c"], "view");
        project.write("kit/src/rule.rs", "#[component(declarative)]\npub fn Rule() -> Element { ui! { text { \"-\" } } }\n");
        assert_eq!(next_upload(&mut events)?["definitions"]["ui::Rule"]["body"][0]["c"], "text");

        // One that doesn't parse says where; the next good save draws.
        project.write("src/badge.rs", &BADGE.replace("-> Element {", "-> Element {{"));
        let problem = read_named(&mut events, "problem")?;
        let found = problem["problems"].as_array().context("problems")?;
        let at = found.iter().find(|p| p["severity"] == "error").context("an error")?;
        assert_eq!((at["rule"].as_str(), at["file"].as_str(), at["severity"].as_str()), (Some("rust-source"), Some("src/badge.rs"), Some("error")), "{problem}");
        assert!(at["line"].as_u64().is_some_and(|line| line > 0), "{problem}");
        project.write("src/badge.rs", &BADGE.replace("label } }", "label } text { \"!\" } }"));
        assert_eq!(next_upload(&mut events)?["definitions"]["app::Badge"]["body"].as_array().map(Vec::len), Some(2));
        Ok(())
    }

    /// D-83 and T-29 point 9: a component written in Rust opens by itself. A
    /// declarative one draws from its definition, another from a definition
    /// that only places it.
    #[test]
    fn a_rust_component_opens_by_itself() -> Result<()> {
        let project = rust_project();
        for path in ["app::Badge", "src/badge.rs::Badge"] {
            let badge = next_upload(&mut project.events(path))?;
            assert_eq!((badge["kind"].as_str(), badge["root"].as_str()), (Some("component"), Some("app::Badge")), "{path}");
            assert_eq!(badge["definitions"]["app::Badge"]["body"][0]["c"], "text");
            assert_eq!(badge["rust"], json!({"path": "app::Badge", "declarative": true, "file": "src/badge.rs", "line": 2, "rust_props": []}));
            assert_eq!(badge["seat"], SEAT);
        }
        let panel = next_upload(&mut project.events("ui::Panel"))?;
        assert_eq!(panel["definitions"].as_object().map(|d| d.len()), Some(2), "with what it places: {panel}");

        let chart = next_upload(&mut project.events("ui::Chart"))?;
        let def = &chart["definitions"]["ui::Chart"];
        let props: Vec<(&str, bool)> = def["props"].as_array().unwrap().iter().map(|p| (p["name"].as_str().unwrap(), p["optional"] == true)).collect();
        assert_eq!(props, [("title", true), ("on_pick", false)]);
        let node = &def["body"][0];
        assert_eq!((node["c"].as_str(), node["native"].as_bool()), (Some("ui::Chart"), Some(true)));
        assert_eq!(node["props"], json!({"title": {"prop": "title"}, "on_pick": {"emit": "on_pick"}}));
        assert_eq!(chart["rust"]["rust_props"], json!(["paint"]));
        assert_eq!(chart["rust"]["declarative"], json!(false));

        let missing = read_named(&mut project.events("ui::Gauge"), "problem")?;
        assert!(missing["error"].as_str().unwrap().contains("no component `ui::Gauge`"), "{missing}");
        Ok(())
    }

    /// A component the file list names is the design file's when both have
    /// it (D-82).
    #[test]
    fn a_design_file_is_drawn_before_the_rust_of_its_name() -> Result<()> {
        let project = rust_project();
        project.write("design/badge.component.json", &json!({"format": 3, "kind": "component", "name": "Badge",
            "props": [{"name": "label", "type": "text", "default": {"text": ""}}], "body": [{"id": "own", "c": "view"}]}).to_string());
        for path in ["design/home.screen.json", "app::Badge"] {
            let drawn = next_upload(&mut project.events(path))?;
            assert_eq!(drawn["definitions"]["app::Badge"]["body"][0]["id"], "own", "{path}");
        }
        Ok(())
    }

    /// S-9: the studio's crate groups, by the names the project places from.
    /// A save in one sends the list again and is nobody's edit to follow.
    #[test]
    fn the_project_stream_lists_the_dependency_crates() -> Result<()> {
        let project = rust_project();
        let mut events = project.events_at("/live/project");
        let first = read_named(&mut events, "models")?;
        let krate = &first["crates"][0];
        assert_eq!(first["crates"].as_array().map(Vec::len), Some(1), "the project's own aren't a group: {first}");
        assert_eq!((krate["name"].as_str(), krate["package"].as_str(), krate["version"].as_str()), (Some("ui"), Some("kit"), Some("0.1.0")));
        let rows: Vec<(&str, bool)> = krate["components"].as_array().unwrap().iter().map(|c| (c["path"].as_str().unwrap(), c["declarative"] == true)).collect();
        assert_eq!(rows, [("ui::Chart", false), ("ui::Panel", true)], "a private one isn't listed");
        assert!(krate["components"][1]["file"].as_str().unwrap().ends_with("kit/src/panel.rs"));

        project.write("kit/src/panel.rs", "/// A box.\n#[component(declarative)]\npub fn Panel( -> Element {}\n");
        let second = read_named(&mut events, "models")?;
        assert_eq!(second["written"], json!([]));
        assert!(second["crates"][0]["components"][1]["errors"][0].as_str().is_some_and(|e| e.contains("panel.rs:")), "{second}");
        Ok(())
    }

    /// T-31, S-10: the studio is told what each renderer it can use draws,
    /// by the paths a placement uses. With no build there is no project one.
    #[test]
    fn the_project_stream_lists_the_native_node_catalog() -> Result<()> {
        let project = rust_project();
        let mut vocab = kit_vocabulary();
        vocab.components.push(design_model::vocab::ComponentSpec {
            path: "idea_ui::Divider".into(),
            name: "Divider".into(),
            module_path: "idea_ui::components::divider".into(),
            file: String::new(),
            tier: design_model::vocab::Tier::Kit,
            doc: String::new(),
            fields: Vec::new(),
        });
        let service = DesignService::with_vocab(project.dir.path().to_owned(), vocab);
        let mut watch = ProjectWatch::new(service, Renderer::with_command(project.dir.path().to_owned(), "/nowhere".into()));
        let sent: std::collections::BTreeMap<_, _> = std::iter::from_fn(|| watch.poll()).collect();
        let renderer: Json = serde_json::from_str(sent.get("renderer").context("a renderer event")?)?;
        let expected = json!({"state": "none", "id": null, "first": true, "error": null, "problems": [], "old_inside": [],
            "natives": {"stock": ["idea_ui::Divider"], "project": []}});
        assert_eq!(renderer, expected);
        Ok(())
    }

    /// A project whose panel places a hand-written counter, with a stand-in
    /// for the `idealyst` command: it logs each build and copies `staged/`
    /// out, waits while `hold` exists, and fails with `fail`'s events and
    /// message. `fw` is as much of a framework checkout as cargo asks about.
    struct Building(Project);

    const COUNTER: &str = "/// Counts.\n#[component]\npub fn Counter(start: f64) -> Element { count(start) }\n";
    const PANEL: &str = "/// A panel.\n#[component(declarative)]\npub fn Panel() -> Element {\n    ui! { view { Counter(start = 1.0) } }\n}\n";

    impl Building {
        fn new() -> Building {
            let mut files = rust_files();
            let manifest = &mut files.iter_mut().find(|(path, _)| *path == "Cargo.toml").unwrap().1;
            // A package of its own: CARGO_TARGET_DIR gives every project of the
            // tests one target directory, which its builds are named under.
            static MADE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            let package = format!("my-app-{}-{}", std::process::id(), MADE.fetch_add(1, Ordering::Relaxed));
            *manifest = manifest
                .replace("name = \"my-app\"", &format!("name = \"{package}\""))
                .replace("[workspace]", "runtime-core = { path = \"fw/crates/runtime/core\" }\n[workspace]\n[lib]\nname = \"my_app\"");
            files.extend([
                ("fw/crates/runtime/core/Cargo.toml", "[package]\nname = \"runtime-core\"\nversion = \"0.1.0\"\nedition = \"2021\"\n".into()),
                ("fw/crates/runtime/core/src/lib.rs", String::new()),
                ("src/lib.rs", "mod badge;\nmod counter;\nmod panel;\n".into()),
                ("src/counter.rs", COUNTER.into()),
                ("src/panel.rs", PANEL.into()),
                (
                    "design/plain.screen.json",
                    json!({"format": 3, "kind": "screen", "name": "Plain", "body": [{"id": "badge", "c": "app::Badge", "props": {"label": {"text": "New"}}}]}).to_string(),
                ),
                ("staged/index.html", "<html><head><base href=\"/\" /></head><script>\"/pkg/a.js\"</script></html>".into()),
                ("staged/pkg/a.js", "init()".into()),
            ]);
            // Later entries of the same path win.
            let building = Building(Project::new(&files));
            // One export: the counter's preview.
            let name = "__idealyst_table_preview__0a__my_app::counter::Counter";
            let mut wasm = b"\0asm\x01\0\0\0\x07".to_vec();
            wasm.extend([name.len() as u8 + 4, 1, name.len() as u8]);
            wasm.extend(name.as_bytes());
            wasm.extend([0, 1]);
            std::fs::write(building.path("staged/pkg/a_bg.wasm"), wasm).unwrap();
            building
        }

        fn path(&self, path: &str) -> PathBuf {
            self.0.dir.path().join(path)
        }

        /// Put the stand-in where the server looks for the command.
        fn install(&self) {
            let script = format!(
                "#!/bin/sh\ncd '{}' || exit 1\necho \"$@\" >> builds\n\
                 while [ $# -gt 0 ]; do case $1 in --events-file) events=$2; shift;; --out-dir) out=$2; shift;; esac; shift; done\n\
                 while [ -e hold ]; do sleep 0.02; done\n\
                 if [ -e fail ]; then cat fail > \"$events\"; cat fail >&2; exit 1; fi\ncp -R staged \"$out\"\n",
                self.0.dir.path().display()
            );
            std::fs::write(self.path("idealyst"), script).unwrap();
            #[cfg(unix)]
            std::fs::set_permissions(self.path("idealyst"), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        }

        /// Where the finished builds are.
        fn kept(&self) -> PathBuf {
            design_mcp::project::Project::find_renderers(self.0.dir.path()).unwrap()
        }

        /// The builds started so far, each its arguments.
        fn builds(&self) -> Vec<String> {
            std::fs::read_to_string(self.path("builds")).unwrap_or_default().lines().map(str::to_owned).collect()
        }

        /// Wait until `n` builds have started.
        fn started(&self, n: usize) {
            let since = Instant::now();
            while self.builds().len() < n {
                assert!(since.elapsed() < Duration::from_secs(10), "{:?} builds, not {n}", self.builds());
                std::thread::sleep(Duration::from_millis(20));
            }
        }

        /// Long enough for each open stream to look several times.
        fn settle(&self) {
            std::thread::sleep(PROJECT_POLL * 3);
        }

        /// Press **Build**.
        fn press(&self) -> Json {
            let (status, body) = self.0.send("POST", "/renderer/build", &[(TOKEN_HEADER, self.0.token())], b"");
            assert_eq!(status, 200, "{body}");
            serde_json::from_str(&body).unwrap()
        }

        fn hold(&self, hold: bool) {
            match hold {
                true => std::fs::write(self.path("hold"), "").unwrap(),
                false => std::fs::remove_file(self.path("hold")).unwrap(),
            }
        }
    }

    impl Drop for Building {
        fn drop(&mut self) {
            // Outside the temporary directory when CARGO_TARGET_DIR is set.
            if let Some(own) = self.kept().ancestors().nth(2) {
                let _ = std::fs::remove_dir_all(own);
            }
        }
    }

    /// The next `renderer` event in `state`.
    fn renderer_in(events: &mut BufReader<TcpStream>, state: &str) -> Json {
        loop {
            let event = read_named(events, "renderer").unwrap_or_else(|e| panic!("no renderer event says {state}: {e:#}"));
            if event["state"] == state {
                return event;
            }
        }
    }

    const PANEL_PATH: &str = "app::Panel";

    /// T-34, BR-13: nothing is built until someone asks, however much a
    /// design needs it, and two people asking get one build.
    #[cfg(unix)]
    #[test]
    fn t34_the_first_build_waits_for_a_click_and_two_clicks_are_one_build() -> Result<()> {
        let site = Building::new();
        site.install();
        let mut project = site.0.events_at("/live/project");
        let mut panel = site.0.events(PANEL_PATH);
        assert_eq!(read_named(&mut panel, "revision")?["renderer"], "project");
        assert_eq!(read_named(&mut site.0.events("design/plain.screen.json"), "revision")?["renderer"], "stock");
        let none = renderer_in(&mut project, "none");
        assert_eq!((&none["first"], &none["id"], &none["natives"]["project"]), (&json!(true), &Json::Null, &json!([])));
        site.0.write("src/counter.rs", &COUNTER.replace("count(start)", "count(start + 1.0)"));
        site.settle();
        assert_eq!(site.builds(), [""; 0], "a save starts no first build");

        site.hold(true);
        assert_eq!(site.press()["state"], "building");
        assert_eq!(site.press()["state"], "building");
        let building = renderer_in(&mut project, "building");
        assert_eq!((&building["first"], &building["id"]), (&json!(true), &Json::Null));
        site.started(1);
        site.hold(false);
        let ready = renderer_in(&mut project, "ready");
        assert_eq!(site.builds().len(), 1);
        assert!(site.builds()[0].starts_with("build --web --no-split --debuginfo none"), "{:?}", site.builds());
        assert_eq!(ready["first"], false);
        assert_eq!(ready["natives"]["project"], json!(["app::Counter"]), "from the module, not the source");
        Ok(())
    }

    /// T-34, BR-13: later builds start by themselves, only while a stream
    /// shows a design that needs one, and never for data. A save during a
    /// build is one more build after it.
    #[cfg(unix)]
    #[test]
    fn t34_later_builds_follow_the_rust_while_a_stream_needs_them() -> Result<()> {
        let site = Building::new();
        site.install();
        site.press();
        let mut project = site.0.events_at("/live/project");
        let first = renderer_in(&mut project, "ready")["id"].clone();
        let edit = |n: usize| site.0.write("src/counter.rs", &COUNTER.replace("count(start)", &format!("count(start + {n}.0)")));

        // Only a design that draws with the stock renderer is open.
        let mut plain = site.0.events("design/plain.screen.json");
        read_named(&mut plain, "revision")?;
        edit(1);
        let behind = renderer_in(&mut project, "behind");
        assert_eq!(behind["id"], first, "the old one still draws, and says it is behind");
        site.settle();
        assert_eq!(site.builds().len(), 1);

        // One that needs it is opened.
        site.hold(true);
        let mut panel = site.0.events(PANEL_PATH);
        read_named(&mut panel, "revision")?;
        site.started(2);
        assert_eq!(renderer_in(&mut project, "building")["id"], first);
        edit(2);
        edit(3);
        site.settle();
        assert_eq!(site.builds().len(), 2, "a running build isn't stopped or doubled");
        site.hold(false);
        site.started(3);
        let ready = renderer_in(&mut project, "ready");
        assert_ne!(ready["id"], first);
        site.settle();
        assert_eq!(site.builds().len(), 3, "exactly one more");

        // The panel is data: it draws again and nothing is built.
        site.0.write("src/panel.rs", &PANEL.replace("1.0", "5.0"));
        read_named(&mut panel, "revision")?;
        site.settle();
        assert_eq!(site.builds().len(), 3);
        // Of three builds, two are kept.
        let kept = std::fs::read_dir(site.kept())?.count();
        assert_eq!(kept, renderer::KEPT);
        assert_eq!(site.0.send("GET", &format!("/renderer/{}/render.html", first.as_str().unwrap()), &[], b"").0, 404);
        Ok(())
    }

    /// T-34, BR-14: a failure keeps what was served and lists the errors, and
    /// the next save that changes Rust tries again.
    #[cfg(unix)]
    #[test]
    fn t34_a_failed_build_keeps_the_last_one_and_lists_its_errors() -> Result<()> {
        let site = Building::new();
        site.install();
        site.press();
        let mut project = site.0.events_at("/live/project");
        let id = renderer_in(&mut project, "ready")["id"].as_str().context("an id")?.to_owned();
        let mut panel = site.0.events(PANEL_PATH);
        read_named(&mut panel, "revision")?;

        let at = site.path("src/counter.rs").canonicalize()?;
        let error = json!({"type": "diagnostic", "diagnostic": {"level": "error", "code": "E0425", "message": "cannot find value `x`", "file": at, "line": 3, "column": 49}});
        std::fs::write(site.path("fail"), format!("{error}\n"))?;
        site.0.write("src/counter.rs", &COUNTER.replace("count(start)", "count(x)"));
        let failed = renderer_in(&mut project, "failed");
        assert_eq!((failed["id"].as_str(), &failed["first"]), (Some(id.as_str()), &json!(false)));
        let problem = &failed["problems"][0];
        assert_eq!((&problem["severity"], &problem["rule"], &problem["file"], &problem["line"]), (&json!("error"), &json!("E0425"), &json!("src/counter.rs"), &json!(3)), "{failed}");
        assert_eq!(site.0.send("GET", &format!("/renderer/{id}/render.html"), &[], b"").0, 200);
        site.settle();
        assert_eq!(site.builds().len(), 2, "the same source isn't tried again");

        std::fs::remove_file(site.path("fail"))?;
        site.0.write("src/counter.rs", COUNTER);
        // Back to the source the good build was made from: nothing to build.
        let ready = renderer_in(&mut project, "ready");
        assert_eq!((ready["id"].as_str(), &ready["error"]), (Some(id.as_str()), &Json::Null));
        assert_eq!(site.builds().len(), 2);
        Ok(())
    }

    /// T-34, UC-1: what this machine lacks is said with what fixes it.
    #[cfg(unix)]
    #[test]
    fn t34_a_machine_that_cannot_build_says_what_to_install() -> Result<()> {
        let site = Building::new();
        let mut project = site.0.events_at("/live/project");
        site.press();
        let missing = renderer_in(&mut project, "unavailable");
        assert!(missing["error"].as_str().is_some_and(|e| e.contains("cargo install idealyst-cli")), "{missing}");

        site.install();
        std::fs::write(site.path("fail"), "error[E0463]: can't find crate for `core`\n = note: the `wasm32-unknown-unknown` target may not be installed\n")?;
        site.press();
        let target = renderer_in(&mut project, "unavailable");
        assert!(target["error"].as_str().is_some_and(|e| e.contains("rustup target add wasm32-unknown-unknown")), "{target}");
        Ok(())
    }

    /// T-34, UC-5: a node that no build can add asks for one build, not one
    /// after another.
    #[cfg(unix)]
    #[test]
    fn t34_a_node_no_build_can_add_asks_for_one_build() -> Result<()> {
        let site = Building::new();
        site.install();
        let mut project = site.0.events_at("/live/project");
        site.press();
        renderer_in(&mut project, "ready");
        // The stand-in's module never has the gauge.
        site.0.write("src/counter.rs", &format!("{COUNTER}#[component]\npub fn Gauge(of: f64) -> Element {{ dial(of) }}\n"));
        let mut gauge = site.0.events("app::Gauge");
        assert_eq!(read_named(&mut gauge, "revision")?["renderer"], "project");
        site.started(2);
        let ready = renderer_in(&mut project, "ready");
        assert_eq!(ready["natives"]["project"], json!(["app::Counter"]));
        site.settle();
        assert_eq!(site.builds().len(), 2);
        Ok(())
    }

    /// T-34, BR-15: a build is asked for by the studio's page alone, and is
    /// served with the stock renderer's policy, inside its own directory.
    #[cfg(unix)]
    #[test]
    fn t34_the_build_route_is_guarded_and_the_page_has_the_stock_policy() -> Result<()> {
        let site = Building::new();
        site.install();
        assert_eq!(site.0.send("POST", "/renderer/build", &[], b"").0, 403);
        let foreign = [(TOKEN_HEADER, site.0.token()), ("Origin", "https://example.com".to_owned())];
        assert_eq!(site.0.send("POST", "/renderer/build", &foreign, b"").0, 403);
        site.settle();
        assert_eq!(site.builds(), [""; 0]);

        let mut project = site.0.events_at("/live/project");
        site.press();
        let id = renderer_in(&mut project, "ready")["id"].as_str().context("an id")?.to_owned();
        let get = |path: &str| site.0.send("GET", &format!("/renderer/{path}"), &[], b"");
        let (status, page) = get(&format!("{id}/render.html?mode=dark"));
        assert_eq!(status, 200);
        let policy = |html: &str| html.split_once("http-equiv=\"Content-Security-Policy\" content=\"").map(|(_, rest)| rest.split('"').next().unwrap().to_owned());
        assert!(policy(&page).is_some_and(|p| p.starts_with("default-src 'none'")), "{page}");
        assert_eq!(policy(&page), policy(include_str!("../page/render-head.html")));
        assert_eq!(get(&format!("{id}/frame.js")), (200, renderer::FRAME_JS.to_owned()));
        assert_eq!(get(&format!("{id}/pkg/a.js")).1, "init()");
        for outside in [format!("{id}/../../../../../Cargo.toml"), "nothing/render.html".to_owned(), "../studio/Cargo.toml".to_owned(), id.clone()] {
            assert_eq!(get(&outside).0, 404, "{outside}");
        }

        // A folder with no Cargo project has nothing to build.
        let plain = Project::new(&[]);
        assert_eq!(plain.send("POST", "/renderer/build", &[(TOKEN_HEADER, plain.token())], b"").0, 400);
        Ok(())
    }

    /// A server that starts finds the builds of the one before, so nothing is
    /// "first" again.
    #[cfg(unix)]
    #[test]
    fn t34_a_restarted_server_has_the_build_of_the_one_before() -> Result<()> {
        let site = Building::new();
        site.install();
        let mut project = site.0.events_at("/live/project");
        site.press();
        let id = renderer_in(&mut project, "ready")["id"].clone();
        let dir = site.0.dir.path().to_owned();
        let service = DesignService::with_vocab(dir.clone(), kit_vocabulary());
        let mut watch = ProjectWatch::new(service, Renderer::with_command(dir.clone(), dir.join("idealyst")));
        let renderer = std::iter::from_fn(|| watch.poll()).find(|(name, _)| *name == "renderer").context("a renderer event")?.1;
        let renderer: Json = serde_json::from_str(&renderer)?;
        assert_eq!((&renderer["state"], &renderer["id"], &renderer["first"]), (&json!("ready"), &id, &json!(false)));
        Ok(())
    }

    #[test]
    fn query_values_round_trip() {
        let path = "design/my screen+1.json";
        let url = format!("x?path={}", query_escape(path));
        assert_eq!(query_param(url.split_once('?').unwrap().1, "path").as_deref(), Some(path));
    }
}
