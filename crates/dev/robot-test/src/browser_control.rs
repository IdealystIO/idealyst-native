//! The `idealyst test` runner's control socket: the browser a web row
//! runs in, or a phone or tablet row's screen.
//!
//! A page cannot resize or turn its own window, and an Android app cannot
//! turn its display, so the runner, which holds the browser's one control
//! session (DevTools, WebDriver BiDi or WebDriver) or reaches the device
//! (adb, Simulator.app), serves this socket for the length of a run. It
//! tells the run's robot relay with `runner_control {addr, engine?}`, and
//! the relay forwards to it (`robot_relay::runner`): `set_viewport` and
//! `set_orientation` when the app refuses them, and on a Firefox or WebKit
//! page the browser verbs the relay answers over DevTools for Chromium. So
//! a suite and an MCP client reach the same answerer through the relay;
//! the suite is also told the socket in [`ENV`] and the engine in
//! [`ENGINE_ENV`]. One request per connection, one JSON line each way:
//!
//! ```text
//! → {"set_viewport":{"width":1100,"height":900}}   ← {"ok":true}  or  {"err":"…"}
//! → {"set_orientation":{"orientation":"landscape","width":844,"height":390}}
//! → {"load_url":{"url":"/x"}}           ← {"ok":{"url":"http://…/x"}}
//! → {"set_cookie":{"name":…,…}}         ← {"ok":true}
//! → {"get_cookies":{}}                  ← {"ok":[{"name":…,…}]}
//! → {"clear_cookies":{"name"?:…}}       ← {"ok":true}
//! → {"open_page":{"url":…,"isolated":…}}← {"ok":true}
//! → {"screenshot":{}}                   ← {"ok":{"path":…,"width":…,"height":…}}
//! ```
//!
//! The resize goes through the runner's own DevTools session because
//! Chrome ties a metrics override to the session that set it: one set from
//! a short-lived connection is dropped when that connection closes.

use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

use serde_json::{json, Value};

/// Names the control socket (`host:port`) in a suite's environment.
pub const ENV: &str = "IDEALYST_TEST_BROWSER_CONTROL";

/// The web engine a suite's page runs in: `chromium`, `firefox`, `webkit`.
pub const ENGINE_ENV: &str = "IDEALYST_TEST_ENGINE";

/// The runner's control socket when it, not the relay, answers the browser
/// verbs: a Firefox or WebKit page.
pub fn runner_answers_browser_verbs() -> Option<SocketAddr> {
    let engine = std::env::var(ENGINE_ENV).ok()?;
    (engine == "firefox" || engine == "webkit").then(from_env).flatten()
}

/// One request: `{verb: args}` → the reply's `ok` value, or its `err`.
pub fn request(addr: SocketAddr, verb: &str, args: Value) -> Result<Value, String> {
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(5))
        .map_err(|e| format!("the test runner's browser control at {addr}: {e}"))?;
    stream.set_read_timeout(Some(Duration::from_secs(120))).map_err(|e| e.to_string())?;
    writeln!(stream, "{}", json!({ verb: args })).map_err(|e| e.to_string())?;
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line).map_err(|e| format!("the test runner did not answer: {e}"))?;
    let v: Value = serde_json::from_str(line.trim()).map_err(|e| format!("the test runner's answer {line:?}: {e}"))?;
    match v.get("err").and_then(|e| e.as_str()) {
        Some(e) => Err(e.to_string()),
        None => Ok(v.get("ok").cloned().unwrap_or(Value::Null)),
    }
}

/// A request line's verb and arguments.
pub fn parse_request(line: &str) -> Option<(String, Value)> {
    let v: Value = serde_json::from_str(line).ok()?;
    let (verb, args) = v.as_object()?.iter().next()?;
    Some((verb.clone(), args.clone()))
}

/// A reply line carrying a value.
pub fn reply_value(result: Result<Value, String>) -> String {
    match result {
        Ok(v) => json!({ "ok": v }).to_string(),
        Err(e) => json!({ "err": e }).to_string(),
    }
}

/// The control socket this suite was given, if any.
pub fn from_env() -> Option<SocketAddr> {
    std::env::var(ENV).ok()?.parse().ok()
}

/// A request's line.
pub fn set_viewport_request(width: u32, height: u32) -> String {
    json!({ "set_viewport": { "width": width, "height": height } }).to_string()
}

/// The size a request line asks for; `None` for anything else.
pub fn parse_set_viewport(line: &str) -> Option<(u32, u32)> {
    let v: Value = serde_json::from_str(line).ok()?;
    let size = v.get("set_viewport")?;
    let dim = |k: &str| size.get(k)?.as_u64().and_then(|n| u32::try_from(n).ok()).filter(|n| *n > 0);
    Some((dim("width")?, dim("height")?))
}

/// A reply's line.
pub fn reply(result: Result<(), String>) -> String {
    match result {
        Ok(()) => json!({ "ok": true }).to_string(),
        Err(e) => json!({ "err": e }).to_string(),
    }
}

/// Ask the runner at `addr` to resize the page.
pub fn set_viewport(addr: SocketAddr, width: u32, height: u32) -> Result<(), String> {
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(5))
        .map_err(|e| format!("the test runner's browser control at {addr}: {e}"))?;
    stream.set_read_timeout(Some(Duration::from_secs(30))).map_err(|e| e.to_string())?;
    writeln!(stream, "{}", set_viewport_request(width, height)).map_err(|e| e.to_string())?;
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line).map_err(|e| format!("the test runner did not answer: {e}"))?;
    let v: Value = serde_json::from_str(line.trim()).map_err(|e| format!("the test runner's answer {line:?}: {e}"))?;
    match v.get("err").and_then(|e| e.as_str()) {
        Some(e) => Err(e.to_string()),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_round_trips() {
        assert_eq!(parse_set_viewport(&set_viewport_request(1100, 900)), Some((1100, 900)));
        assert_eq!(parse_set_viewport(r#"{"set_viewport":{"width":0,"height":900}}"#), None);
        assert_eq!(parse_set_viewport("{}"), None);
    }

    #[test]
    fn the_client_reads_the_servers_reply() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            for answer in [Ok(()), Err("no page".to_string())] {
                let (s, _) = listener.accept().unwrap();
                let mut line = String::new();
                BufReader::new(s.try_clone().unwrap()).read_line(&mut line).unwrap();
                assert_eq!(parse_set_viewport(line.trim()), Some((640, 480)));
                writeln!(&s, "{}", reply(answer)).unwrap();
            }
        });
        assert_eq!(set_viewport(addr, 640, 480), Ok(()));
        assert_eq!(set_viewport(addr, 640, 480), Err("no page".into()));
        server.join().unwrap();
    }
}
