//! `screenshot` source `cdp` against a real headless Chromium: the browser
//! writes `DevToolsActivePort` into its profile (as the dev session's
//! headless client does), a plain page dials the relay with a pairing
//! nonce, and the relay captures that page over CDP. Pins the parts the
//! fake-DevTools test (`cdp_screenshot.rs`) assumes: the port file's shape,
//! `/json/list`, a WebSocket opened with no `Origin`, `Runtime.evaluate`
//! of the nonce, and `Page.captureScreenshot`.
//!
//! Skips (and says so) when no Chromium-family browser is installed;
//! `IDEALYST_BROWSER` picks one explicitly.

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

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

#[test]
fn cdp_captures_a_real_headless_tab_by_its_nonce() {
    let Some(browser) = browser() else {
        eprintln!("cdp_real_browser: no Chromium-family browser found; skipped");
        return;
    };
    let root = std::env::temp_dir().join(format!("relay_cdp_real_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let profiles = root.join(".idealyst");
    let profile = profiles.join("headless-client-profile-1");
    std::fs::create_dir_all(&profile).unwrap();

    let relay = robot_relay::start(robot_relay::RelayConfig {
        register: false,
        screenshot_dir: Some(root.join("shots")),
        cdp_profiles_dir: Some(profiles.clone()),
        ..Default::default()
    })
    .unwrap();

    // What the wasm robot transport does on open, in plain JS.
    let page = format!(
        r#"<!doctype html><body style="margin:0;background:rgb(255,0,0)"><script>
        window.{global} = "real-nonce";
        var ws = new WebSocket("ws://127.0.0.1:{port}/");
        ws.onopen = function () {{
          ws.send(JSON.stringify({{ hello: {{ platform: "web", label: "test", nonce: "real-nonce" }} }}));
        }};
        </script></body>"#,
        global = robot_relay::cdp::NONCE_GLOBAL,
        port = relay.ws_addr.port(),
    );
    // Served on loopback, as a dev server serves the app: the relay refuses
    // a `file:` page, whose `Origin` is `null` like a sandboxed frame's.
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("http://127.0.0.1:{}", server.local_addr().unwrap().port());
    std::thread::spawn(move || {
        let seen = std::sync::Mutex::new(Vec::new());
        for stream in server.incoming().flatten() {
            serve_one(stream, &page, &seen);
        }
    });

    let _browser = Kill(
        Command::new(&browser)
            .args(["--headless=new", "--remote-debugging-port=0", "--window-size=640,480", "--no-first-run"])
            .args(["--no-default-browser-check", "--disable-gpu", "--force-device-scale-factor=1"])
            .arg(format!("--user-data-dir={}", profile.display()))
            .arg(format!("{origin}/"))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn the browser"),
    );

    let mut paired = false;
    for _ in 0..150 {
        if relay.apps().iter().any(|a| a.label.as_deref() == Some("test")) {
            paired = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(paired, "the page never dialed the relay");

    let mut stream = TcpStream::connect(relay.tcp_addr).unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    writeln!(stream, "{}", json!({ "id": 1, "cmd": "screenshot", "args": { "source": "cdp" } })).unwrap();
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line).unwrap();
    let resp: Value = serde_json::from_str(&line).unwrap();

    assert_eq!(resp["ok"]["source"], "cdp", "{}", &line[..line.len().min(400)]);
    assert_eq!(resp["ok"]["width"], 640, "the viewport's width at scale 1");
    let path = resp["ok"]["path"].as_str().expect("saved host-side");
    let png = std::fs::read(path).unwrap();
    assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
    std::fs::remove_dir_all(&root).ok();
}

/// One request/response on `stream`: `page` for any path, the request's
/// head pushed onto `seen`.
fn serve_one(stream: TcpStream, page: &str, seen: &std::sync::Mutex<Vec<String>>) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut head = String::new();
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
            break;
        }
        head.push_str(&line);
    }
    seen.lock().unwrap().push(head);
    let mut out = stream;
    let _ = write!(
        out,
        "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{page}",
        page.len()
    );
}

/// One request to the relay's TCP bridge.
fn call(relay: &robot_relay::RelayHandle, cmd: &str, args: Value) -> Value {
    let mut stream = TcpStream::connect(relay.tcp_addr).unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    writeln!(stream, "{}", json!({ "id": 1, "cmd": cmd, "args": args, "timeout_ms": 20000 })).unwrap();
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line).unwrap();
    serde_json::from_str(&line).unwrap()
}

/// CrewForge E2E report B4: an app that picks its screen from the URL it
/// boots at (`/fill/<token>`), and a kiosk that signs in with an HttpOnly
/// `device` cookie, could not be reached — no verb booted the app at a URL
/// or set a cookie. Against a real headless Chromium over plain HTTP: the
/// relay sets an HttpOnly and a script-visible cookie on the driven tab,
/// lists both, then `load_url` boots a NEW page at a path — the server
/// receives both cookies, the new page reads its path and the visible
/// cookie and dials the relay, and the call returns once it has.
#[test]
fn regression_load_url_and_cookies_drive_a_real_headless_tab() {
    let Some(browser) = browser() else {
        eprintln!("cdp_real_browser: no Chromium-family browser found; skipped");
        return;
    };
    let root = std::env::temp_dir().join(format!("relay_cdp_load_url_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let profiles = root.join(".idealyst");
    let profile = profiles.join("test-browser-profile");
    std::fs::create_dir_all(&profile).unwrap();

    let relay = robot_relay::start(robot_relay::RelayConfig {
        register: false,
        cdp_profiles_dir: Some(profiles.clone()),
        ..Default::default()
    })
    .unwrap();
    // Each page load is a new app instance: a fresh nonce, and a label
    // carrying what it booted with.
    let page = format!(
        r#"<!doctype html><body><script>
        var nonce = "n" + Math.random();
        window.{global} = nonce;
        var ws = new WebSocket("ws://127.0.0.1:{port}/");
        ws.onopen = function () {{
          ws.send(JSON.stringify({{ hello: {{ platform: "web", nonce: nonce,
            label: location.pathname + " | " + document.cookie }} }}));
        }};
        </script></body>"#,
        global = robot_relay::cdp::NONCE_GLOBAL,
        port = relay.ws_addr.port(),
    );
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("http://127.0.0.1:{}", server.local_addr().unwrap().port());
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    {
        let seen = seen.clone();
        std::thread::spawn(move || {
            for stream in server.incoming().flatten() {
                serve_one(stream, &page, &seen);
            }
        });
    }

    let _browser = Kill(
        Command::new(&browser)
            .args(["--headless=new", "--remote-debugging-port=0", "--no-first-run"])
            .args(["--no-default-browser-check", "--disable-gpu"])
            .arg(format!("--user-data-dir={}", profile.display()))
            .arg(format!("{origin}/start"))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn the browser"),
    );
    let active_label = || relay.apps().into_iter().find(|a| a.active).and_then(|a| a.label);
    let mut booted = false;
    for _ in 0..150 {
        if active_label().is_some_and(|l| l.starts_with("/start")) {
            booted = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(booted, "the page never dialed the relay");

    let r = call(&relay, "set_cookie", json!({ "name": "device", "value": "kiosk-1", "http_only": true }));
    assert_eq!(r["ok"]["name"], "device", "{r}");
    let r = call(&relay, "set_cookie", json!({ "name": "theme", "value": "dark" }));
    assert!(r.get("err").is_none(), "{r}");
    let r = call(&relay, "get_cookies", json!({}));
    let cookies = r["ok"].as_array().unwrap_or_else(|| panic!("{r}"));
    let device = cookies.iter().find(|c| c["name"] == "device").expect("device cookie listed");
    assert_eq!((device["value"].as_str(), device["http_only"].as_bool()), (Some("kiosk-1"), Some(true)));

    let r = call(&relay, "load_url", json!({ "url": "/fill/abc?x=1" }));
    assert_eq!(r["ok"]["url"], format!("{origin}/fill/abc?x=1"), "{r}");
    let label = active_label().expect("the new page dialed in");
    assert_eq!(label, "/fill/abc | theme=dark", "the new page booted at the path; HttpOnly stays out of document.cookie");
    let request = seen.lock().unwrap().iter().find(|h| h.starts_with("GET /fill/abc")).cloned().expect("served");
    assert!(request.contains("device=kiosk-1") && request.contains("theme=dark"), "{request}");

    let r = call(&relay, "clear_cookies", json!({ "name": "theme" }));
    assert!(r.get("err").is_none(), "{r}");
    let names: Vec<Value> = call(&relay, "get_cookies", json!({}))["ok"].as_array().unwrap().iter().map(|c| c["name"].clone()).collect();
    assert_eq!(names, [json!("device")]);
    call(&relay, "clear_cookies", json!({}));
    assert_eq!(call(&relay, "get_cookies", json!({}))["ok"], json!([]));
    drop(_browser);
    std::fs::remove_dir_all(&root).ok();
}

/// want_3393e6c1 (CrewForge): on a debug build a `load_url` took longer
/// than the relay's 3 s DevTools read timeout to commit, failed with
/// `Page.navigate: … Resource temporarily unavailable`, and `load_url`s
/// after it failed with "the driven tab is not in a browser this dev
/// session launched (1 tab(s) searched)" while the app itself kept
/// answering: the check of the tab's nonce runs on the page's main
/// thread, which a debug app kept busy past 3 s, and a check that timed
/// out read as "not this tab". Here the server holds `/slow`'s response
/// for 5 s, and the page at `/busy` blocks its main thread for 5 s after
/// it has dialed: both `load_url`s must wait as long as `load_url` does.
#[test]
fn regression_a_slow_load_url_waits_and_the_next_one_finds_the_tab() {
    let Some(browser) = browser() else {
        eprintln!("cdp_real_browser: no Chromium-family browser found; skipped");
        return;
    };
    let root = std::env::temp_dir().join(format!("relay_cdp_slow_load_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let profiles = root.join(".idealyst");
    let profile = profiles.join("test-browser-profile");
    std::fs::create_dir_all(&profile).unwrap();
    let relay = robot_relay::start(robot_relay::RelayConfig {
        register: false,
        cdp_profiles_dir: Some(profiles.clone()),
        ..Default::default()
    })
    .unwrap();
    let page = format!(
        r#"<!doctype html><body><script>
        var nonce = "n" + Math.random();
        window.{global} = nonce;
        var ws = new WebSocket("ws://127.0.0.1:{port}/");
        ws.onopen = function () {{
          ws.send(JSON.stringify({{ hello: {{ platform: "web", nonce: nonce, label: location.pathname }} }}));
          if (location.pathname === "/busy") {{
            var until = Date.now() + 5000;
            while (Date.now() < until) {{}}
          }}
        }};
        </script></body>"#,
        global = robot_relay::cdp::NONCE_GLOBAL,
        port = relay.ws_addr.port(),
    );
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("http://127.0.0.1:{}", server.local_addr().unwrap().port());
    std::thread::spawn(move || {
        let seen = std::sync::Mutex::new(Vec::new());
        let seen = std::sync::Arc::new(seen);
        for stream in server.incoming().flatten() {
            let (page, seen) = (page.clone(), seen.clone());
            std::thread::spawn(move || {
                let mut peek = [0u8; 16];
                let n = stream.peek(&mut peek).unwrap_or(0);
                if String::from_utf8_lossy(&peek[..n]).starts_with("GET /slow") {
                    std::thread::sleep(Duration::from_secs(5));
                }
                serve_one(stream, &page, &seen);
            });
        }
    });
    let _browser = Kill(
        Command::new(&browser)
            .args(["--headless=new", "--remote-debugging-port=0", "--no-first-run"])
            .args(["--no-default-browser-check", "--disable-gpu"])
            .arg(format!("--user-data-dir={}", profile.display()))
            .arg(format!("{origin}/start"))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn the browser"),
    );
    let active_label = || relay.apps().into_iter().find(|a| a.active).and_then(|a| a.label);
    let booted = (0..150).any(|_| {
        std::thread::sleep(Duration::from_millis(100));
        active_label().as_deref() == Some("/start")
    });
    assert!(booted, "the page never dialed the relay");

    let r = call(&relay, "load_url", json!({ "url": "/slow" }));
    assert_eq!(r["ok"]["url"], format!("{origin}/slow"), "a navigation slower than 3 s still loads: {r}");
    assert_eq!(active_label().as_deref(), Some("/slow"));
    let r = call(&relay, "load_url", json!({ "url": "/busy" }));
    assert_eq!(r["ok"]["url"], format!("{origin}/busy"), "{r}");
    // The page has dialed and is now blocked: finding it waits.
    let r = call(&relay, "load_url", json!({ "url": "/after" }));
    assert_eq!(r["ok"]["url"], format!("{origin}/after"), "a busy tab is waited for, not reported missing: {r}");
    assert_eq!(active_label().as_deref(), Some("/after"));
    drop(_browser);
    std::fs::remove_dir_all(&root).ok();
}

/// want_b853a728 (CrewForge): the two-supervisor claim needs the same web
/// app open twice, signed in as two users. `open_page` opens a second tab
/// in its own browser context: it does not see the first tab's cookies, it
/// joins as a secondary app (listed, not the default, so the first tab's
/// driver keeps its tab), and the call returns its id once it has dialed in.
#[test]
fn regression_open_page_opens_an_isolated_second_tab_beside_the_first() {
    let Some(browser) = browser() else {
        eprintln!("cdp_real_browser: no Chromium-family browser found; skipped");
        return;
    };
    let root = std::env::temp_dir().join(format!("relay_open_page_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let profiles = root.join(".idealyst");
    let profile = profiles.join("headless-client-profile-1");
    std::fs::create_dir_all(&profile).unwrap();
    let relay = robot_relay::start(robot_relay::RelayConfig {
        register: false,
        cdp_profiles_dir: Some(profiles.clone()),
        ..Default::default()
    })
    .unwrap();

    // Every page: its own nonce, and a label naming its path and the cookies it sees.
    let page = format!(
        r#"<!doctype html><body><script>
        var n = "n" + Math.random();
        window.{global} = n;
        var ws = new WebSocket("ws://127.0.0.1:{port}/");
        ws.onopen = function () {{
          ws.send(JSON.stringify({{ hello: {{ platform: "web", nonce: n,
            label: location.pathname + "|" + document.cookie }} }}));
        }};
        </script></body>"#,
        global = robot_relay::cdp::NONCE_GLOBAL,
        port = relay.ws_addr.port(),
    );
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("http://{}", server.local_addr().unwrap());
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    {
        let (page, seen) = (page.clone(), seen.clone());
        std::thread::spawn(move || {
            for stream in server.incoming().flatten() {
                serve_one(stream, &page, &seen);
            }
        });
    }
    let _browser = Kill(
        Command::new(&browser)
            .args(["--headless=new", "--remote-debugging-port=0", "--no-first-run", "--disable-gpu"])
            .arg(format!("--user-data-dir={}", profile.display()))
            .arg(format!("{origin}/first"))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn the browser"),
    );
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    while !relay.apps().iter().any(|a| a.label.as_deref().is_some_and(|l| l.starts_with("/first"))) {
        assert!(std::time::Instant::now() < deadline, "the first page never dialed the relay");
        std::thread::sleep(Duration::from_millis(100));
    }
    // The first user's session.
    let set = call(&relay, "set_cookie", json!({ "name": "who", "value": "alice" }));
    assert!(set.get("err").is_none(), "{set}");

    let opened = call(&relay, "open_page", json!({ "url": "/second" }));
    let second = opened["ok"]["app"].as_u64().unwrap_or_else(|| panic!("{opened}"));
    let apps = relay.apps();
    let second_app = apps.iter().find(|a| a.id == second).expect("listed");
    assert_eq!(second_app.label.as_deref(), Some("/second|"), "its own context: no cookie of the first's");
    assert!(!second_app.active, "a secondary app, not the default");
    assert!(
        apps.iter().any(|a| a.active && a.label.as_deref().is_some_and(|l| l.starts_with("/first"))),
        "the first tab is still the default: {apps:?}"
    );

    // Not isolated: the same context, the first tab's cookie with it.
    let shared = call(&relay, "open_page", json!({ "url": "/third", "isolated": false }));
    let third = shared["ok"]["app"].as_u64().unwrap_or_else(|| panic!("{shared}"));
    let label = relay.apps().into_iter().find(|a| a.id == third).and_then(|a| a.label);
    assert_eq!(label.as_deref(), Some("/third|who=alice"));
    std::fs::remove_dir_all(&root).ok();
}

/// A page that answers the relay like a web app's robot transport does for
/// the window verbs: `get_viewport` is its inner size, and `set_viewport` /
/// `set_orientation` are refused, as `robot.rs` refuses them where the app
/// cannot size its own window. Every load is a new instance (a new nonce).
fn window_page(relay_ws_port: u16) -> String {
    format!(
        r#"<!doctype html><body><script>
        var nonce = "n" + Math.random();
        window.{global} = nonce;
        var ws = new WebSocket("ws://127.0.0.1:{relay_ws_port}/");
        ws.onopen = function () {{
          ws.send(JSON.stringify({{ hello: {{ platform: "web", nonce: nonce, label: location.pathname + "|" + nonce }} }}));
        }};
        ws.onmessage = function (m) {{
          var req = JSON.parse(m.data), reply;
          if (req.cmd === "get_viewport") {{
            reply = {{ id: req.id, ok: {{ width: innerWidth, height: innerHeight, breakpoint: "xs" }} }};
          }} else {{
            reply = {{ id: req.id, err: req.cmd + " is unsupported on this platform" }};
          }}
          ws.send(JSON.stringify(reply));
        }};
        </script></body>"#,
        global = robot_relay::cdp::NONCE_GLOBAL,
    )
}

/// Serve `page` at every path; returns the origin.
fn serve_page(page: String) -> String {
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("http://127.0.0.1:{}", server.local_addr().unwrap().port());
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    std::thread::spawn(move || {
        for stream in server.incoming().flatten() {
            serve_one(stream, &page, &seen);
        }
    });
    origin
}

/// Start a headless browser profiled under `profiles` at `url`, and wait
/// until a page whose label starts with `label` has dialed `relay`.
fn launch_at(browser: &str, profiles: &std::path::Path, url: &str, relay: &robot_relay::RelayHandle, label: &str) -> Kill {
    let profile = profiles.join("headless-client-profile-window");
    std::fs::create_dir_all(&profile).unwrap();
    let child = Kill(
        Command::new(browser)
            .args(["--headless=new", "--remote-debugging-port=0", "--no-first-run", "--window-size=1000,700"])
            .args(["--no-default-browser-check", "--disable-gpu", "--force-device-scale-factor=1"])
            .arg(format!("--user-data-dir={}", profile.display()))
            .arg(url)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn the browser"),
    );
    wait_for_active(relay, label);
    child
}

fn wait_for_active(relay: &robot_relay::RelayHandle, label: &str) {
    for _ in 0..150 {
        let active = relay.apps().into_iter().find(|a| a.active && a.platform.is_some());
        if active.and_then(|a| a.label).is_some_and(|l| l.starts_with(label)) {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("no page at {label} dialed the relay");
}

/// The page's viewport once it reads `want`, or the last it read.
fn viewport_reaches(relay: &robot_relay::RelayHandle, want: (u64, u64)) -> (u64, u64) {
    let mut last = (0, 0);
    for _ in 0..50 {
        let v = call(relay, "get_viewport", json!({}));
        last = (v["ok"]["width"].as_u64().unwrap_or(0), v["ok"]["height"].as_u64().unwrap_or(0));
        if last == want {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    last
}

/// The MCP `viewport` tool sends `set_viewport` / `set_orientation` to the
/// relay. On a plain `idealyst dev --web --headless-client` session the
/// page refused them and nothing else answered, so an agent could not
/// resize or turn a web app it was driving. The relay now resizes the tab
/// itself over a DevTools session it keeps open, and the size holds
/// through `load_url`, which boots a new page in the same tab.
#[test]
fn regression_mcp_viewport_resizes_a_web_dev_session() {
    let Some(browser) = browser() else {
        eprintln!("cdp_real_browser: no Chromium-family browser found; skipped");
        return;
    };
    let root = std::env::temp_dir().join(format!("relay_cdp_viewport_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let profiles = root.join(".idealyst");
    let relay = robot_relay::start(robot_relay::RelayConfig {
        register: false,
        cdp_profiles_dir: Some(profiles.clone()),
        ..Default::default()
    })
    .unwrap();
    let origin = serve_page(window_page(relay.ws_addr.port()));
    let _browser = launch_at(&browser, &profiles, &format!("{origin}/start"), &relay, "/start");

    let r = call(&relay, "set_viewport", json!({ "width": 390, "height": 844 }));
    assert_eq!(r["ok"], "ok", "{r}");
    assert_eq!(viewport_reaches(&relay, (390, 844)), (390, 844));

    let r = call(&relay, "set_orientation", json!({ "orientation": "landscape" }));
    assert_eq!(r["ok"], "ok", "{r}");
    assert_eq!(viewport_reaches(&relay, (844, 390)), (844, 390));
    // Asked again, it is already landscape: no turn back.
    call(&relay, "set_orientation", json!({ "orientation": "landscape" }));
    assert_eq!(viewport_reaches(&relay, (844, 390)), (844, 390));

    // A new page in the same tab keeps the size: the session holding the
    // override stayed open.
    let r = call(&relay, "load_url", json!({ "url": "/next" }));
    assert!(r.get("ok").is_some(), "{r}");
    wait_for_active(&relay, "/next");
    assert_eq!(viewport_reaches(&relay, (844, 390)), (844, 390));
    std::fs::remove_dir_all(&root).ok();
}

/// Why the relay holds its session: Chrome drops a metrics override when
/// the DevTools session that set it detaches, so one set from a
/// per-request connection (`cdp::with_page`) is gone by the next request.
#[test]
fn a_viewport_set_from_a_connection_that_closes_does_not_hold() {
    let Some(browser) = browser() else {
        eprintln!("cdp_real_browser: no Chromium-family browser found; skipped");
        return;
    };
    let root = std::env::temp_dir().join(format!("relay_cdp_unheld_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let profiles = root.join(".idealyst");
    let relay = robot_relay::start(robot_relay::RelayConfig {
        register: false,
        cdp_profiles_dir: Some(profiles.clone()),
        ..Default::default()
    })
    .unwrap();
    let origin = serve_page(window_page(relay.ws_addr.port()));
    let _browser = launch_at(&browser, &profiles, &format!("{origin}/start"), &relay, "/start");
    let reach = robot_relay::cdp::profile_reach(&profiles);
    // The page says its nonce in its label (`window_page`).
    let label = relay.apps().into_iter().find(|a| a.active).and_then(|a| a.label).unwrap();
    let nonce = label.split('|').nth(1).unwrap().to_string();
    let inner = |reach: &[robot_relay::cdp::Reach]| {
        robot_relay::cdp::with_page(reach, &nonce, Duration::from_secs(5), |p| p.evaluate("innerWidth"))
            .unwrap()
            .as_u64()
            .unwrap()
    };
    let before = inner(&reach);
    assert_ne!(before, 390);
    let during = robot_relay::cdp::with_page(&reach, &nonce, Duration::from_secs(5), |p| {
        p.call("Emulation.setDeviceMetricsOverride", robot_relay::cdp::viewport_override(390, 844))?;
        p.evaluate("innerWidth")
    })
    .unwrap();
    assert_eq!(during.as_u64(), Some(390), "the override applies while its session is open");
    let mut after = 0;
    for _ in 0..30 {
        after = inner(&reach);
        if after == before {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(after, before, "the override went with the connection that set it");
    std::fs::remove_dir_all(&root).ok();
}
