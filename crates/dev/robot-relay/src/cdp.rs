//! `screenshot` — and the browser controls `load_url` / `set_cookie` /
//! `get_cookies` / `clear_cookies` ([`crate::browser`]) — over the Chrome
//! DevTools Protocol, for a tab in a browser the dev session (or an
//! `idealyst test` run) launched.
//!
//! A page can only rasterize itself by copying its DOM into an SVG
//! `<foreignObject>` (`backend-web`'s `robot_screenshot`), which drops
//! canvas pixels, plugin content (a PDF viewer) and some font rendering.
//! A browser the CLI launched with `--remote-debugging-port=0` (the
//! headless web client) also answers CDP, and `Page.captureScreenshot`
//! returns the compositor's own pixels. The relay is on the host, so it
//! can reach that endpoint where the page cannot.
//!
//! ## Finding the tab
//!
//! The relay knows the app by its WebSocket session, not by tab. Each page
//! puts a random nonce in its `hello` and on `window.__idealyst_robot_nonce`
//! ([`NONCE_GLOBAL`]); the relay evaluates that global in every page target
//! of every browser it can reach and captures the one that matches. Two
//! tabs of the same URL stay apart, and a tab that is not the driven app is
//! never captured.
//!
//! ## Held sessions
//!
//! Most commands open a connection, act, and close it. An emulation
//! cannot: Chrome ties a metrics override (`set_viewport`,
//! `set_orientation`) to the DevTools session that set it, and when that
//! session detaches the page snaps back to the window's own size. So the
//! relay keeps one session open per tab it resized ([`HeldSessions`]),
//! keyed by the tab's target id, which survives navigations (the nonce
//! changes with every page load; the target does not). The override then
//! outlasts `load_url` and reloads, as it does under the test runner,
//! which holds its own session the same way.
//!
//! ## Finding the browser
//!
//! Where the relay looks is a list of [`Reach`]es: a browser's DevTools
//! port, and optionally the browser contexts in it that are this relay's.
//!
//! - A dev session: Chromium given `--remote-debugging-port=0` picks a port
//!   and writes it to `<user-data-dir>/DevToolsActivePort` (first line: the
//!   port). The relay scans the immediate subdirectories of one directory
//!   for that file ([`profile_reach`]) — the CLI points it at
//!   `<project>/.idealyst`, where every headless profile lives — and
//!   searches every page of those browsers. A file left by a browser that
//!   is gone points at a port nobody answers, and is skipped.
//! - An `idealyst test` run: one Chromium serves every worker of the run,
//!   each worker in its own browser context (its own cookies and storage).
//!   The runner tells each worker's relay its port and context
//!   (`runner_control {devtools: {port, context}}`, [`crate::runner`]),
//!   and the relay searches only the pages of that context, plus the
//!   contexts it made itself for an isolated `open_page`. A relay never
//!   sees, or opens a tab in, another worker's context.

use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tungstenite::Message;

/// The page global holding its pairing nonce. `backend-web`'s
/// `robot_transport::ROBOT_NONCE_GLOBAL` writes it; a test there holds the
/// two names together.
pub const NONCE_GLOBAL: &str = "__idealyst_robot_nonce";

/// Per-socket I/O bound for reaching DevTools (connecting, `/json/list`, the
/// WebSocket handshake). A stale `DevToolsActivePort` can name a port some
/// other process now holds; this keeps one such endpoint from stalling a
/// request. A command on a page waits as long as its request does
/// ([`with_page`]'s `wait`): a navigation commits only once the new
/// document starts to arrive, which on a debug build took far longer.
const IO_TIMEOUT: Duration = Duration::from_secs(3);

/// A captured frame: PNG bytes and its pixel size.
pub struct Shot {
    pub png: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

/// Where the relay looks for its tab: the browser on `port`, and the
/// browser contexts in it that are the relay's (see the module docs).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reach {
    pub port: u16,
    /// `None`: every page of the browser (a dev session's own browser).
    /// `Some`: only pages in these contexts, the first being the one a
    /// non-isolated `open_page` opens its tab in.
    pub contexts: Option<Vec<String>>,
}

impl Reach {
    /// Every page of the browser on `port`.
    pub fn browser(port: u16) -> Reach {
        Reach { port, contexts: None }
    }

    /// The pages of `context` in the browser on `port`.
    pub fn context(port: u16, context: impl Into<String>) -> Reach {
        Reach { port, contexts: Some(vec![context.into()]) }
    }
}

/// Every page of the browsers whose profiles sit directly under `dir`
/// ([`browser_ports`]).
pub fn profile_reach(dir: &Path) -> Vec<Reach> {
    browser_ports(dir).into_iter().map(Reach::browser).collect()
}

/// The DevTools HTTP ports of the browsers whose profiles sit directly
/// under `dir`, in directory order.
pub fn browser_ports(dir: &Path) -> Vec<u16> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut profiles: Vec<PathBuf> = entries.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
    profiles.sort();
    profiles
        .iter()
        .filter_map(|p| std::fs::read_to_string(p.join("DevToolsActivePort")).ok())
        .filter_map(|text| text.lines().next()?.trim().parse().ok())
        .collect()
}

/// Capture the page target whose [`NONCE_GLOBAL`] is `nonce`, searching
/// `reach`. `Err` says what was searched, for the agent to read.
pub fn capture(reach: &[Reach], nonce: &str, wait: Duration) -> Result<Shot, String> {
    with_page(reach, nonce, wait, Page::screenshot)
}

/// Run `f` on the page target whose [`NONCE_GLOBAL`] is `nonce`, searching
/// `reach` — the driven tab, whatever else the browsers hold. Every command on a page, the nonce check included, waits up to
/// `wait`. `Err` says what each tab searched answered, so a tab that was
/// too slow to say its nonce reads as that, never as "no tab".
pub fn with_page<T>(
    reach: &[Reach],
    nonce: &str,
    wait: Duration,
    f: impl FnOnce(&mut Page) -> Result<T, String>,
) -> Result<T, String> {
    if reach.is_empty() {
        return Err("no browser launched by this dev session answers CDP".into());
    }
    let mut misses = Vec::new();
    for r in reach {
        let Ok(pages) = page_targets(r) else { continue };
        for (_, ws_url) in pages {
            let mut page = match Page::connect(&ws_url) {
                Ok(p) => p,
                Err(e) => {
                    misses.push(format!("could not attach ({e})"));
                    continue;
                }
            };
            page.wait = wait;
            match page.nonce() {
                Ok(Some(n)) if n == nonce => return f(&mut page),
                Ok(Some(_)) => misses.push("another page of the app".to_string()),
                Ok(None) => misses.push("a page with no robot client (yet)".to_string()),
                Err(e) => misses.push(e),
            }
        }
    }
    Err(format!(
        "the driven tab is not in a browser this dev session launched ({} tab(s) searched{}{})",
        misses.len(),
        if misses.is_empty() { "" } else { ": " },
        misses.join("; ")
    ))
}

/// Open a new tab at `url` in the first browser of `reach` that answers:
/// in a fresh browser context (its own cookies and storage, so a second
/// user can sign in beside the first) when `isolated`, else in the reach's
/// own context (the browser's default one for a [`Reach::browser`]).
/// Returns the new target's id and, when `isolated`, the context made for
/// it, which the caller adds to its reach so it finds the new tab.
pub fn open_target(reach: &[Reach], url: &str, isolated: bool) -> Result<(String, Option<String>), String> {
    let mut last = "no browser launched by this dev session answers CDP".to_string();
    for r in reach {
        let attempt = (|| {
            let mut browser = Page::connect(&browser_ws_url(r.port)?)?;
            let mut params = json!({ "url": url });
            let mut made = None;
            if isolated {
                let ctx = browser.call("Target.createBrowserContext", json!({}))?;
                let id = ctx["browserContextId"].as_str().ok_or("Target.createBrowserContext: no id")?;
                params["browserContextId"] = json!(id);
                made = Some(id.to_string());
            } else if let Some(own) = r.contexts.as_ref().and_then(|c| c.first()) {
                params["browserContextId"] = json!(own);
            }
            let target = browser.call("Target.createTarget", params)?;
            let id = target["targetId"].as_str().ok_or("Target.createTarget: no targetId")?;
            Ok::<_, String>((id.to_string(), made))
        })();
        match attempt {
            Ok(opened) => return Ok(opened),
            Err(e) => last = e,
        }
    }
    Err(last)
}

/// The browser-wide DevTools socket of the browser on `port`
/// (`/json/version`'s `webSocketDebuggerUrl`).
fn browser_ws_url(port: u16) -> Result<String, String> {
    let body = http_get(port, "/json/version")?;
    let version: Value = serde_json::from_slice(&body).map_err(|e| format!("/json/version: {e}"))?;
    version["webSocketDebuggerUrl"]
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| "/json/version: no webSocketDebuggerUrl".into())
}

/// DevTools sessions kept open on the tabs the relay emulated a size on,
/// by target id (see the module docs).
#[derive(Default)]
pub struct HeldSessions {
    pages: Mutex<HashMap<String, Page>>,
}

impl HeldSessions {
    /// How many sessions are held.
    pub fn len(&self) -> usize {
        self.pages.lock().unwrap().len()
    }

    /// Whether none is.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// [`with_page`] through a session that stays open after `f` returns: the
/// one already held on the tab whose nonce is `nonce`, else a new one,
/// which is then held. A held session whose socket died (its tab closed,
/// the browser gone) is dropped on the way.
pub fn with_held_page<T>(
    held: &HeldSessions,
    reach: &[Reach],
    nonce: &str,
    wait: Duration,
    f: impl FnOnce(&mut Page) -> Result<T, String>,
) -> Result<T, String> {
    let mut pages = held.pages.lock().unwrap();
    let mut found = None;
    let mut dead = Vec::new();
    for (target, page) in pages.iter_mut() {
        page.wait = wait;
        match page.nonce() {
            Ok(Some(n)) if n == nonce => {
                found = Some(target.clone());
                break;
            }
            Ok(_) => {}
            Err(_) => dead.push(target.clone()),
        }
    }
    for target in dead {
        pages.remove(&target);
    }
    if let Some(target) = found {
        let page = pages.get_mut(&target).expect("found above");
        return f(page);
    }
    if reach.is_empty() {
        return Err("no browser launched by this dev session answers CDP".into());
    }
    let mut misses = Vec::new();
    for r in reach {
        let Ok(targets) = page_targets(r) else { continue };
        for (target, ws_url) in targets {
            if pages.contains_key(&target) {
                continue; // held, and not this nonce's tab
            }
            let mut page = match Page::connect(&ws_url) {
                Ok(p) => p,
                Err(e) => {
                    misses.push(format!("could not attach ({e})"));
                    continue;
                }
            };
            page.wait = wait;
            match page.nonce() {
                Ok(Some(n)) if n == nonce => {
                    let out = f(&mut page);
                    pages.insert(target, page);
                    return out;
                }
                Ok(Some(_)) => misses.push("another page of the app".to_string()),
                Ok(None) => misses.push("a page with no robot client (yet)".to_string()),
                Err(e) => misses.push(e),
            }
        }
    }
    Err(format!(
        "the driven tab is not in a browser this dev session launched ({} tab(s) searched{}{})",
        misses.len(),
        if misses.is_empty() { "" } else { ": " },
        misses.join("; ")
    ))
}

/// The DevTools parameters that size a page's viewport to `width` x
/// `height` CSS px, as a window of that size shows it. The pixel ratio is
/// left to the browser (`deviceScaleFactor` 0 is no override) and the
/// layout stays a desktop one: a dev session's headless client is a plain
/// desktop browser, with no device emulation to keep.
pub fn viewport_override(width: u32, height: u32) -> Value {
    json!({
        "width": width,
        "height": height,
        "deviceScaleFactor": 0,
        "mobile": false,
        "screenWidth": width,
        "screenHeight": height,
    })
}

/// The id and `webSocketDebuggerUrl` of every `page` target in `reach`:
/// `GET /json/list` for a whole browser; for some of its contexts, the
/// browser's `Target.getTargets` (which, unlike `/json/list`, names each
/// target's context), filtered to them.
fn page_targets(reach: &Reach) -> Result<Vec<(String, String)>, String> {
    let port = reach.port;
    let Some(contexts) = &reach.contexts else {
        let body = http_get(port, "/json/list")?;
        let targets: Value = serde_json::from_slice(&body).map_err(|e| format!("/json/list: {e}"))?;
        return Ok(targets
            .as_array()
            .into_iter()
            .flatten()
            .filter(|t| t["type"] == "page")
            .filter_map(|t| Some((t["id"].as_str()?.to_string(), t["webSocketDebuggerUrl"].as_str()?.to_string())))
            .collect());
    };
    let mut browser = Page::connect(&browser_ws_url(port)?)?;
    let list = browser.call("Target.getTargets", json!({}))?;
    Ok(pages_in_contexts(&list, contexts)
        .into_iter()
        .map(|id| {
            let ws = format!("ws://127.0.0.1:{port}/devtools/page/{id}");
            (id, ws)
        })
        .collect())
}

/// The ids of the `page` targets in `Target.getTargets`' answer `list`
/// whose browser context is one of `contexts`.
fn pages_in_contexts(list: &Value, contexts: &[String]) -> Vec<String> {
    list["targetInfos"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|t| t["type"] == "page")
        .filter(|t| t["browserContextId"].as_str().is_some_and(|c| contexts.iter().any(|own| own == c)))
        .filter_map(|t| t["targetId"].as_str().map(str::to_string))
        .collect()
}

/// A minimal HTTP/1.1 GET to loopback, read by its `Content-Length`: DevTools
/// keeps the connection open after the body despite `Connection: close`,
/// so reading to end-of-stream would wait out the timeout.
fn http_get(port: u16, path: &str) -> Result<Vec<u8>, String> {
    let mut stream = connect(port)?;
    let request = format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n");
    stream.write_all(request.as_bytes()).map_err(|e| e.to_string())?;
    let mut raw = Vec::new();
    let mut chunk = [0u8; 8192];
    let head_end = loop {
        if let Some(at) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            break at;
        }
        let n = stream.read(&mut chunk).map_err(|e| e.to_string())?;
        if n == 0 {
            return Err("DevTools answered without an HTTP head".into());
        }
        raw.extend_from_slice(&chunk[..n]);
    };
    let head = String::from_utf8_lossy(&raw[..head_end]).into_owned();
    if !head.starts_with("HTTP/1.1 200") && !head.starts_with("HTTP/1.0 200") {
        return Err(format!("DevTools {path}: {}", head.lines().next().unwrap_or("")));
    }
    let length = head
        .lines()
        .filter_map(|l| l.split_once(':'))
        .find(|(k, _)| k.trim().eq_ignore_ascii_case("content-length"))
        .and_then(|(_, v)| v.trim().parse::<usize>().ok())
        .ok_or_else(|| format!("DevTools {path}: no Content-Length"))?;
    let mut body = raw.split_off(head_end + 4);
    while body.len() < length {
        let n = stream.read(&mut chunk).map_err(|e| e.to_string())?;
        if n == 0 {
            return Err(format!("DevTools {path}: body cut short"));
        }
        body.extend_from_slice(&chunk[..n]);
    }
    body.truncate(length);
    Ok(body)
}

fn connect(port: u16) -> Result<TcpStream, String> {
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    let stream = TcpStream::connect_timeout(&addr, IO_TIMEOUT).map_err(|e| e.to_string())?;
    stream.set_read_timeout(Some(IO_TIMEOUT)).map_err(|e| e.to_string())?;
    stream.set_write_timeout(Some(IO_TIMEOUT)).map_err(|e| e.to_string())?;
    Ok(stream)
}

/// One page target's CDP socket.
pub struct Page {
    ws: tungstenite::WebSocket<TcpStream>,
    next_id: u64,
    /// How long a command waits for its answer.
    wait: Duration,
}

impl Page {
    fn connect(ws_url: &str) -> Result<Page, String> {
        let port = ws_url
            .strip_prefix("ws://")
            .and_then(|rest| rest.split('/').next())
            .and_then(|host| host.rsplit(':').next())
            .and_then(|p| p.parse().ok())
            .ok_or_else(|| format!("not a loopback DevTools URL: {ws_url}"))?;
        // No `Origin` header: DevTools rejects a WebSocket whose origin it
        // was not told to allow (`--remote-allow-origins`), and tungstenite
        // sends none.
        let (ws, _) = tungstenite::client(ws_url, connect(port)?).map_err(|e| e.to_string())?;
        Ok(Page { ws, next_id: 1, wait: IO_TIMEOUT })
    }

    /// Send one command and wait for its reply — up to the page's wait —
    /// skipping the events the target interleaves.
    pub fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let id = self.next_id;
        self.next_id += 1;
        let frame = json!({ "id": id, "method": method, "params": params }).to_string();
        self.ws.send(Message::Text(frame.into())).map_err(|e| e.to_string())?;
        let deadline = Instant::now() + self.wait;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(format!("{method}: the tab gave no answer within {} ms", self.wait.as_millis()));
            }
            // The socket's own timeout is the time left (it rejects zero),
            // so a slow answer is waited for and a missing one ends here.
            self.ws.get_mut().set_read_timeout(Some(left)).map_err(|e| format!("{method}: {e}"))?;
            let msg = match self.ws.read() {
                Ok(msg) => msg,
                Err(tungstenite::Error::Io(e))
                    if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) =>
                {
                    continue
                }
                Err(e) => return Err(format!("{method}: {e}")),
            };
            let Message::Text(text) = msg else { continue };
            let Ok(v) = serde_json::from_str::<Value>(text.as_str()) else { continue };
            if v["id"].as_u64() != Some(id) {
                continue;
            }
            if let Some(err) = v.get("error") {
                return Err(format!("{method}: {}", err["message"].as_str().unwrap_or("error")));
            }
            return Ok(v["result"].clone());
        }
    }

    /// The page's pairing nonce, `None` for a page that has none (not an
    /// idealyst app, or one whose robot client has not started).
    fn nonce(&mut self) -> Result<Option<String>, String> {
        let result = self.call(
            "Runtime.evaluate",
            json!({ "expression": format!("globalThis.{NONCE_GLOBAL}"), "returnByValue": true }),
        )?;
        Ok(result["result"]["value"].as_str().map(str::to_string))
    }

    /// Evaluate `expression` in the page and return its value (JSON).
    pub fn evaluate(&mut self, expression: &str) -> Result<Value, String> {
        let result = self.call("Runtime.evaluate", json!({ "expression": expression, "returnByValue": true }))?;
        if let Some(e) = result.get("exceptionDetails") {
            return Err(format!("{expression}: {}", e["exception"]["description"].as_str().unwrap_or("threw")));
        }
        Ok(result["result"]["value"].clone())
    }

    fn screenshot(&mut self) -> Result<Shot, String> {
        let result = self.call("Page.captureScreenshot", json!({ "format": "png" }))?;
        let data = result["data"].as_str().ok_or("Page.captureScreenshot returned no data")?;
        use base64::Engine as _;
        let png = base64::engine::general_purpose::STANDARD
            .decode(data)
            .map_err(|e| format!("Page.captureScreenshot: {e}"))?;
        let (width, height) = png_size(&png).ok_or("Page.captureScreenshot returned a non-PNG")?;
        Ok(Shot { png, width, height })
    }
}

/// Width and height from a PNG's IHDR chunk, which the format puts first.
pub fn png_size(png: &[u8]) -> Option<(u32, u32)> {
    const SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
    if png.len() < 24 || &png[..8] != SIGNATURE || &png[12..16] != b"IHDR" {
        return None;
    }
    let be = |at: usize| u32::from_be_bytes([png[at], png[at + 1], png[at + 2], png[at + 3]]);
    Some((be(16), be(20)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_viewport_override_sizes_the_page_and_its_screen_and_keeps_the_pixel_ratio() {
        assert_eq!(
            viewport_override(390, 844),
            json!({ "width": 390, "height": 844, "deviceScaleFactor": 0, "mobile": false,
                    "screenWidth": 390, "screenHeight": 844 })
        );
    }

    /// A worker's relay, in a browser the run's other workers share, sees
    /// only the pages of its own contexts: never another worker's tab, nor
    /// the browser's own blank start page.
    #[test]
    fn a_context_reach_sees_only_its_own_contexts_pages() {
        let list = json!({ "targetInfos": [
            { "targetId": "start", "type": "page", "browserContextId": "DEFAULT" },
            { "targetId": "w0", "type": "page", "browserContextId": "CTX0" },
            { "targetId": "w0-worker", "type": "service_worker", "browserContextId": "CTX0" },
            { "targetId": "w1", "type": "page", "browserContextId": "CTX1" },
            { "targetId": "w0-isolated", "type": "page", "browserContextId": "CTX0B" },
        ]});
        assert_eq!(pages_in_contexts(&list, &["CTX0".into()]), ["w0"]);
        assert_eq!(pages_in_contexts(&list, &["CTX0".into(), "CTX0B".into()]), ["w0", "w0-isolated"]);
        assert_eq!(pages_in_contexts(&list, &["CTX1".into()]), ["w1"]);
        assert!(pages_in_contexts(&list, &["GONE".into()]).is_empty());
    }

    #[test]
    fn png_size_reads_the_ihdr_chunk() {
        let mut png = b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0dIHDR".to_vec();
        png.extend_from_slice(&1280u32.to_be_bytes());
        png.extend_from_slice(&720u32.to_be_bytes());
        assert_eq!(png_size(&png), Some((1280, 720)));
        assert_eq!(png_size(b"GIF89a not a png at all......"), None);
    }

    #[test]
    fn browser_ports_reads_each_profiles_devtools_port_file() {
        let dir = tempdir("browser_ports");
        std::fs::create_dir_all(dir.join("headless-client-profile-3000")).unwrap();
        std::fs::write(dir.join("headless-client-profile-3000/DevToolsActivePort"), "41234\n/devtools/browser/x\n")
            .unwrap();
        // A profile with no browser running, and a plain file: neither is a port.
        std::fs::create_dir_all(dir.join("screenshots")).unwrap();
        std::fs::write(dir.join("robot.json"), "{}").unwrap();
        assert_eq!(browser_ports(&dir), vec![41234]);
        assert_eq!(browser_ports(&dir.join("missing")), Vec::<u16>::new());
    }

    fn tempdir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("robot_relay_cdp_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }
}
