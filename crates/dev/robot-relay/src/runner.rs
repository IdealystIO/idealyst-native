//! The `idealyst test` runner's control socket, as the relay reaches it.
//!
//! A run's runner owns what the app cannot drive itself: the browser a web
//! row runs in (its one DevTools / WebDriver BiDi / WebDriver session), and
//! a phone or tablet row's screen (adb, Simulator.app). It serves those
//! over a control socket (`robot_test::browser_control`). Once it knows
//! the socket and the row's engine it tells the relay with
//! `runner_control {addr, engine?}` (`{addr: null}` forgets it), and from
//! then on the relay forwards to it:
//!
//! - `set_viewport` and `set_orientation`, when the app refuses them (a
//!   page cannot resize or turn its own window; an Android app cannot turn
//!   its display). Both carry the size in whole CSS px; `set_orientation`
//!   also the orientation, and its size is the turned one
//!   ([`turned_size`]), which a page's runner applies as a resize.
//! - On a Firefox or WebKit page, the browser verbs the relay otherwise
//!   serves over DevTools (`load_url`, the cookie verbs, `open_page`,
//!   `screenshot`): a WebDriver session has one client, and the runner is
//!   it.
//!
//! On a Chromium page the runner also says where the page is:
//! `runner_control {addr, engine, devtools: {port, context}}`, the run's
//! one Chromium's DevTools port and the browser context it gave this
//! relay's worker. The relay then serves the browser verbs over DevTools
//! inside that context only ([`crate::cdp::Reach`]), whichever browser
//! profiles sit in its state directory.
//!
//! So a call reaches the same answerer whoever makes it — a suite through
//! robot-test, or an agent through the MCP.
//!
//! The protocol is one request per connection, one JSON line each way:
//! `{"<verb>": args}` → `{"ok": …}` or `{"err": "…"}`.

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

/// How long connecting to the runner's socket may take: it is on loopback,
/// so a refusal is immediate and a stall means the runner is gone.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

/// The shortest wait for the runner's answer. A Firefox relaunch or a
/// Simulator.app rotation outlasts the relay's default 5 s response wait.
const MIN_ANSWER_WAIT: Duration = Duration::from_secs(120);

/// The runner's control socket and the engine of the row it runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunnerControl {
    pub addr: SocketAddr,
    /// `chromium`, `firefox`, `webkit` on a web row; `None` on a device row.
    pub engine: Option<String>,
    /// On a Chromium row: the browser and context the page is in. The relay
    /// adds the contexts an isolated `open_page` makes to it.
    pub devtools: Option<crate::cdp::Reach>,
}

impl RunnerControl {
    /// Whether the runner, not the relay's DevTools, answers the browser
    /// verbs: a Firefox or WebKit page.
    pub fn answers_browser_verbs(&self) -> bool {
        matches!(self.engine.as_deref(), Some("firefox" | "webkit"))
    }
}

/// Parse `runner_control`'s arguments: `{addr, engine?, devtools?: {port,
/// context}}`, or `{addr: null}` to forget the runner.
pub fn parse(args: &Value) -> Result<Option<RunnerControl>, String> {
    let addr = match args.get("addr") {
        None => return Err("runner_control needs `addr` (host:port, or null)".into()),
        Some(Value::Null) => return Ok(None),
        Some(v) => v
            .as_str()
            .and_then(|s| s.parse::<SocketAddr>().ok())
            .ok_or_else(|| format!("runner_control: `addr` is host:port, got {v}"))?,
    };
    let engine = args.get("engine").and_then(|e| e.as_str()).map(str::to_string);
    let devtools = match args.get("devtools") {
        None | Some(Value::Null) => None,
        Some(d) => {
            let port = d
                .get("port")
                .and_then(|p| p.as_u64())
                .and_then(|p| u16::try_from(p).ok())
                .ok_or_else(|| format!("runner_control: `devtools.port` is a port number, got {d}"))?;
            let context = d
                .get("context")
                .and_then(|c| c.as_str())
                .ok_or_else(|| format!("runner_control: `devtools.context` is a browser context id, got {d}"))?;
            Some(crate::cdp::Reach::context(port, context))
        }
    };
    Ok(Some(RunnerControl { addr, engine, devtools }))
}

/// One request to the runner: `{verb: args}` → its `ok` value, or its
/// `err`.
pub fn request(addr: SocketAddr, verb: &str, args: &Value, wait: Duration) -> Result<Value, String> {
    let mut stream = TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT)
        .map_err(|e| format!("the test runner's control socket at {addr}: {e}"))?;
    stream.set_read_timeout(Some(wait.max(MIN_ANSWER_WAIT))).map_err(|e| e.to_string())?;
    writeln!(stream, "{}", json!({ verb: args })).map_err(|e| format!("the test runner at {addr}: {e}"))?;
    let mut line = String::new();
    BufReader::new(stream)
        .read_line(&mut line)
        .map_err(|e| format!("the test runner did not answer `{verb}`: {e}"))?;
    let v: Value =
        serde_json::from_str(line.trim()).map_err(|e| format!("the test runner's answer {line:?}: {e}"))?;
    match v.get("err") {
        Some(e) => Err(e.as_str().map(str::to_string).unwrap_or_else(|| e.to_string())),
        None => Ok(v.get("ok").cloned().unwrap_or(Value::Null)),
    }
}

/// The size a page with `viewport` (`get_viewport`'s answer) has once
/// turned to `orientation`: its long side across for `landscape`, down for
/// `portrait`. A page already that way keeps its size, so asking twice
/// turns it once. `None` when the viewport has no size to turn, or the
/// orientation is neither.
pub fn turned_size(orientation: &str, viewport: &Value) -> Option<(u32, u32)> {
    let side = |k: &str| viewport.get(k).and_then(|v| v.as_f64()).filter(|v| *v > 0.0).map(|v| v.round() as u32);
    let (w, h) = (side("width")?, side("height")?);
    let (long, short) = (w.max(h), w.min(h));
    match orientation {
        "landscape" => Some((long, short)),
        "portrait" => Some((short, long)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runner_control_parses_an_address_an_engine_and_a_reset() {
        let rc = parse(&json!({ "addr": "127.0.0.1:4100", "engine": "firefox" })).unwrap().unwrap();
        assert_eq!(rc.addr, "127.0.0.1:4100".parse().unwrap());
        assert!(rc.answers_browser_verbs());
        let device = parse(&json!({ "addr": "127.0.0.1:4100" })).unwrap().unwrap();
        assert!(!device.answers_browser_verbs());
        let chromium = parse(&json!({ "addr": "127.0.0.1:4100", "engine": "chromium" })).unwrap().unwrap();
        assert!(!chromium.answers_browser_verbs(), "the relay's own DevTools serves Chromium");
        assert_eq!(parse(&json!({ "addr": null })).unwrap(), None);
        assert!(parse(&json!({})).is_err());
        assert!(parse(&json!({ "addr": "nope" })).is_err());
    }

    #[test]
    fn runner_control_carries_the_pages_browser_context() {
        let rc = parse(&json!({ "addr": "127.0.0.1:4100", "engine": "chromium",
                                "devtools": { "port": 9222, "context": "CTX1" } }))
        .unwrap()
        .unwrap();
        assert_eq!(rc.devtools, Some(crate::cdp::Reach::context(9222, "CTX1")));
        assert_eq!(parse(&json!({ "addr": "127.0.0.1:4100" })).unwrap().unwrap().devtools, None);
        assert!(parse(&json!({ "addr": "127.0.0.1:4100", "devtools": { "port": 9222 } })).is_err());
        assert!(parse(&json!({ "addr": "127.0.0.1:4100", "devtools": { "port": 70000, "context": "c" } })).is_err());
    }

    #[test]
    fn a_page_turns_to_its_viewport_with_the_sides_swapped() {
        let phone = json!({ "width": 390.0, "height": 844.0, "breakpoint": "xs" });
        assert_eq!(turned_size("landscape", &phone), Some((844, 390)));
        // Already portrait: asking for portrait keeps the size, so a
        // repeated turn (an agent asking twice) is not a turn back.
        assert_eq!(turned_size("portrait", &phone), Some((390, 844)));
        assert_eq!(turned_size("sideways", &phone), None);
        assert_eq!(turned_size("landscape", &json!({ "width": 0.0, "height": 844.0 })), None);
        assert_eq!(turned_size("landscape", &Value::Null), None);
    }
}
