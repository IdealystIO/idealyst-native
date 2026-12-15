//! `idealyst test --workers` runs every worker's page in ONE headless
//! Chromium, each worker in its own browser context, and tells each
//! worker's relay its context with `runner_control {devtools: {port,
//! context}}`. Against a real headless Chromium: two relays share one
//! browser, and each one's browser verbs (`get_cookies`, `set_cookie`,
//! `clear_cookies`, `load_url`, `open_page`, `screenshot`) reach only its
//! own context — never the other worker's tab or cookie jar.
//!
//! Neither relay has a profiles directory to scan: the runner's word is the
//! only way either finds its tab.
//!
//! Skips (and says so) when no Chromium-family browser is installed;
//! `IDEALYST_BROWSER` picks one explicitly.

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpStream};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const BROWSERS: &[&str] = &[
    "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
    "/usr/bin/google-chrome-stable",
    "/usr/bin/google-chrome",
    "/usr/bin/chromium",
    "/usr/bin/chromium-browser",
];

fn browser() -> Option<String> {
    if let Ok(p) = std::env::var("IDEALYST_BROWSER") {
        return Some(p);
    }
    BROWSERS.iter().find(|p| std::path::Path::new(p).exists()).map(|p| p.to_string())
}

struct Kill(Child);
impl Drop for Kill {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// One connection to a relay's bridge, kept so a `select_app` holds.
struct Bridge {
    reader: BufReader<TcpStream>,
    writer: TcpStream,
}

impl Bridge {
    fn connect(addr: SocketAddr) -> Bridge {
        let s = TcpStream::connect(addr).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
        Bridge { reader: BufReader::new(s.try_clone().unwrap()), writer: s }
    }

    fn call(&mut self, cmd: &str, args: Value) -> Value {
        writeln!(self.writer, "{}", json!({ "id": 1, "cmd": cmd, "args": args, "timeout_ms": 20000 })).unwrap();
        let mut line = String::new();
        self.reader.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
    }
}

fn call(relay: &robot_relay::RelayHandle, cmd: &str, args: Value) -> Value {
    Bridge::connect(relay.tcp_addr).call(cmd, args)
}

/// A page that dials the relay whose WebSocket port is its `?relay=`, with
/// a fresh nonce, labelled `<path>|<cookies>|<visibility>`.
const PAGE: &str = r#"<!doctype html><body><script>
var n = "n" + Math.random();
window.__idealyst_robot_nonce = n;
var port = new URLSearchParams(location.search).get("relay");
var ws = new WebSocket("ws://127.0.0.1:" + port + "/");
ws.onopen = function () {
  ws.send(JSON.stringify({ hello: { platform: "web", nonce: n,
    label: location.pathname + "|" + document.cookie + "|" + document.visibilityState } }));
};
</script></body>"#;

/// Serve [`PAGE`] at every path; returns the origin.
fn serve() -> String {
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("http://{}", server.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in server.incoming().flatten() {
            std::thread::spawn(move || {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                }
                let mut out = stream;
                let _ = write!(
                    out,
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{PAGE}",
                    PAGE.len()
                );
            });
        }
    });
    origin
}

/// A browser-wide DevTools call (a new connection each time).
fn browser_call(port: u16, method: &str, params: Value) -> Value {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    write!(s, "GET /json/version HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").unwrap();
    let mut reader = BufReader::new(s);
    let mut length = 0;
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        if line.trim().is_empty() {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            if k.eq_ignore_ascii_case("content-length") {
                length = v.trim().parse().unwrap();
            }
        }
    }
    let mut body = vec![0u8; length];
    std::io::Read::read_exact(&mut reader, &mut body).unwrap();
    let version: Value = serde_json::from_slice(&body).unwrap();
    let ws_url = version["webSocketDebuggerUrl"].as_str().unwrap().to_string();
    let stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let (mut ws, _) = tungstenite::client(ws_url.as_str(), stream).unwrap();
    ws.send(tungstenite::Message::text(json!({ "id": 1, "method": method, "params": params }).to_string())).unwrap();
    loop {
        if let tungstenite::Message::Text(t) = ws.read().unwrap() {
            let v: Value = serde_json::from_str(t.as_str()).unwrap();
            if v["id"] == 1 {
                assert!(v.get("error").is_none(), "{method}: {v}");
                return v["result"].clone();
            }
        }
    }
}

/// The label of the newest app on `relay` whose label starts with
/// `prefix`, once one has dialed in.
fn wait_for_label(relay: &robot_relay::RelayHandle, prefix: &str) -> String {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if let Some(label) = relay
            .apps()
            .into_iter()
            .rev()
            .filter_map(|a| a.label)
            .find(|l| l.starts_with(prefix))
        {
            return label;
        }
        assert!(Instant::now() < deadline, "no page at {prefix} dialed the relay: {:?}", relay.apps());
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn regression_two_workers_in_one_browser_each_reach_only_their_own_context() {
    let Some(chrome) = browser() else {
        eprintln!("shared_browser: no Chromium-family browser found; skipped");
        return;
    };
    let root = std::env::temp_dir().join(format!("relay_shared_browser_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let profile = root.join("chrome");
    std::fs::create_dir_all(&profile).unwrap();
    let _browser = Kill(
        Command::new(&chrome)
            .args(["--headless=new", "--remote-debugging-port=0", "--no-first-run", "--disable-gpu"])
            .args([
                "--no-default-browser-check",
                "--disable-background-timer-throttling",
                "--disable-renderer-backgrounding",
                "--disable-backgrounding-occluded-windows",
            ])
            .arg(format!("--user-data-dir={}", profile.display()))
            .arg("about:blank")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn the browser"),
    );
    let deadline = Instant::now() + Duration::from_secs(20);
    let port: u16 = loop {
        if let Some(p) = std::fs::read_to_string(profile.join("DevToolsActivePort"))
            .ok()
            .and_then(|s| s.lines().next()?.trim().parse().ok())
        {
            break p;
        }
        assert!(Instant::now() < deadline, "the browser never opened DevTools");
        std::thread::sleep(Duration::from_millis(100));
    };
    let origin = serve();

    // Two workers: a relay each, a context each, a tab each — what the
    // runner sets up.
    let mut workers = Vec::new();
    for name in ["a", "b"] {
        let relay = robot_relay::start(robot_relay::RelayConfig { register: false, ..Default::default() }).unwrap();
        let ctx = browser_call(port, "Target.createBrowserContext", json!({}))["browserContextId"]
            .as_str()
            .unwrap()
            .to_string();
        let url = format!("{origin}/{name}?relay={}", relay.ws_addr.port());
        browser_call(port, "Target.createTarget", json!({ "url": url, "browserContextId": ctx }));
        wait_for_label(&relay, &format!("/{name}"));
        let told = call(
            &relay,
            "runner_control",
            json!({ "addr": "127.0.0.1:9", "engine": "chromium", "devtools": { "port": port, "context": ctx } }),
        );
        assert_eq!(told["ok"], true, "{told}");
        workers.push(relay);
    }
    let (a, b) = (&workers[0], &workers[1]);

    // Every worker's page is a foreground page: a hidden one would clamp
    // its timers to 1 s and stop its animation frames.
    for (relay, name) in [(a, "/a"), (b, "/b")] {
        let label = wait_for_label(relay, name);
        assert!(label.ends_with("|visible"), "{label}");
    }

    // Cookies: each worker's jar is its own.
    let r = call(a, "set_cookie", json!({ "name": "who", "value": "alice" }));
    assert!(r.get("err").is_none(), "{r}");
    let r = call(b, "set_cookie", json!({ "name": "who", "value": "bob" }));
    assert!(r.get("err").is_none(), "{r}");
    let cookies = |relay| -> Vec<(String, String)> {
        let r = call(relay, "get_cookies", json!({}));
        r["ok"]
            .as_array()
            .unwrap_or_else(|| panic!("{r}"))
            .iter()
            .map(|c| (c["name"].as_str().unwrap().into(), c["value"].as_str().unwrap().into()))
            .collect()
    };
    assert_eq!(cookies(a), [("who".to_string(), "alice".to_string())]);
    assert_eq!(cookies(b), [("who".to_string(), "bob".to_string())]);

    // `load_url` reloads this worker's tab, under its own cookies.
    let r = call(b, "load_url", json!({ "url": format!("/b2?relay={}", b.ws_addr.port()) }));
    assert!(r.get("ok").is_some(), "{r}");
    assert_eq!(wait_for_label(b, "/b2"), "/b2|who=bob|visible");
    assert!(a.apps().iter().all(|app| !app.label.as_deref().unwrap_or("").starts_with("/b")), "{:?}", a.apps());

    // Clearing every cookie clears this worker's jar only.
    call(a, "clear_cookies", json!({}));
    assert_eq!(cookies(a), []);
    assert_eq!(cookies(b), [("who".to_string(), "bob".to_string())]);

    // `open_page` without isolation opens in the worker's own context —
    // its cookie comes along, not the other worker's, nor the browser's
    // default context's empty jar.
    let r = call(b, "open_page", json!({ "url": format!("/b-shared?relay={}", b.ws_addr.port()), "isolated": false }));
    assert!(r["ok"]["app"].as_u64().is_some(), "{r}");
    assert_eq!(wait_for_label(b, "/b-shared"), "/b-shared|who=bob|visible");

    // An isolated `open_page` gets a context of its own, which the relay
    // then reaches too: a connection that selects the new page can read
    // its cookies and capture it.
    let r = call(b, "open_page", json!({ "url": format!("/b-iso?relay={}", b.ws_addr.port()) }));
    let iso = r["ok"]["app"].as_u64().unwrap_or_else(|| panic!("{r}"));
    assert_eq!(wait_for_label(b, "/b-iso"), "/b-iso||visible");
    let mut on_iso = Bridge::connect(b.tcp_addr);
    let sel = on_iso.call("select_app", json!({ "app": iso }));
    assert!(sel.get("err").is_none(), "{sel}");
    let r = on_iso.call("get_cookies", json!({}));
    assert_eq!(r["ok"], json!([]), "{r}");
    let shot = on_iso.call("screenshot", json!({ "source": "cdp" }));
    assert_eq!(shot["ok"]["source"], "cdp", "{shot}");

    // And worker A still finds only its own tab.
    let shot = call(a, "screenshot", json!({ "source": "cdp" }));
    assert_eq!(shot["ok"]["source"], "cdp", "{shot}");
    std::fs::remove_dir_all(&root).ok();
}
