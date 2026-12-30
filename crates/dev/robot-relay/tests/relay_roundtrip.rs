//! End-to-end relay test with NO browser: a Rust "fake web app" dials the
//! relay's WebSocket and services verbs (standing in for the wasm robot
//! transport), while a plain TCP client drives the relay's bridge exactly as
//! the MCP server / arena evaluator would. Proves request/response forwarding,
//! id remapping, and subscribe→push fan-out.

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;
use tungstenite::Message;

/// A minimal valid 1×1 PNG, base64 — stands in for a backend's capture.
const PNG_1X1: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAAC0lEQVR4nGNgAAIAAAUAAen63NgAAAAASUVORK5CYII=";

/// A fake web app: connect to the relay over WS, announce identity, then answer
/// forwarded verbs the way the wasm robot transport will.
fn spawn_fake_app(ws_addr: SocketAddr) {
    std::thread::spawn(move || {
        let url = format!("ws://{ws_addr}/");
        let (mut ws, _) = tungstenite::connect(url).expect("app dials relay");
        ws.send(Message::Text(
            json!({ "hello": { "name": "todo", "platform": "web", "project_root": "/tmp/p" } })
                .to_string()
                .into(),
        ))
        .unwrap();
        ws.flush().unwrap();

        loop {
            let msg = match ws.read() {
                Ok(m) => m,
                Err(_) => break,
            };
            let text = match msg {
                Message::Text(t) => t.as_str().to_string(),
                Message::Binary(b) => String::from_utf8_lossy(&b).to_string(),
                Message::Close(_) => break,
                _ => continue,
            };
            let v: Value = match serde_json::from_str(&text) {
                Ok(v) => v,
                Err(_) => continue,
            };
            let id = v.get("id").cloned().unwrap_or(json!(0));
            let cmd = v.get("cmd").and_then(|c| c.as_str()).unwrap_or("");
            let args = v.get("args").cloned().unwrap_or(json!({}));
            let reply = match cmd {
                "ping" => Some(json!({ "id": id, "ok": "pong" })),
                "find_element" => {
                    let want = args.get("label_contains").and_then(|x| x.as_str());
                    if want == Some("Buy milk") {
                        Some(json!({ "id": id, "ok": { "id": "e1", "label": "Buy milk" } }))
                    } else {
                        Some(json!({ "id": id, "ok": Value::Null }))
                    }
                }
                // A busy app: answers after 300 ms.
                "slow" => {
                    std::thread::sleep(Duration::from_millis(300));
                    Some(json!({ "id": id, "ok": "done" }))
                }
                // Ack; the push is emitted just below (exercises fan-out).
                "subscribe" => Some(json!({ "id": id, "ok": "subscribed" })),
                // A 1×1 PNG, like a real backend's capture — the relay should
                // decode + save it host-side and inject a `path`.
                "screenshot" => Some(json!({ "id": id, "ok": {
                    "png_base64": PNG_1X1, "width": 1, "height": 1
                }})),
                _ => Some(json!({ "id": id, "err": "unknown" })),
            };
            if let Some(r) = reply {
                ws.send(Message::Text(r.to_string().into())).unwrap();
                ws.flush().unwrap();
                if cmd == "subscribe" {
                    std::thread::sleep(Duration::from_millis(100));
                    ws.send(Message::Text(
                        json!({ "event": "changed", "rev": 42 }).to_string().into(),
                    ))
                    .unwrap();
                    ws.flush().unwrap();
                }
            }
        }
    });
}

/// Minimal NDJSON TCP client, like the evaluator's RobotClient.
struct TcpBridge {
    reader: BufReader<TcpStream>,
    writer: TcpStream,
    id: u64,
}
impl TcpBridge {
    fn connect(addr: SocketAddr) -> Self {
        let s = TcpStream::connect(addr).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(8))).unwrap();
        Self {
            reader: BufReader::new(s.try_clone().unwrap()),
            writer: s,
            id: 1,
        }
    }
    fn call(&mut self, cmd: &str, args: Value) -> Value {
        let id = self.id;
        self.id += 1;
        let mut line = json!({ "id": id, "cmd": cmd, "args": args }).to_string();
        line.push('\n');
        self.writer.write_all(line.as_bytes()).unwrap();
        self.writer.flush().unwrap();
        self.read_frame()
    }
    fn read_frame(&mut self) -> Value {
        let mut line = String::new();
        self.reader.read_line(&mut line).unwrap();
        serde_json::from_str(line.trim()).unwrap()
    }
}

fn start_relay() -> robot_relay::RelayHandle {
    robot_relay::start(robot_relay::RelayConfig {
        ws_port: 0,
        tcp_port: 0,
        register: false, // don't touch ~/.idealyst/apps in tests
        identity: None,
        screenshot_dir: None,
        ..Default::default()
    })
    .expect("relay starts")
}

#[test]
fn forwards_requests_and_preserves_caller_ids() {
    let relay = start_relay();
    spawn_fake_app(relay.ws_addr);
    // Give the app a moment to dial in.
    std::thread::sleep(Duration::from_millis(200));

    let mut bridge = TcpBridge::connect(relay.tcp_addr);

    let pong = bridge.call("ping", json!({}));
    assert_eq!(pong["id"], 1, "caller's id is restored, not the relay's");
    assert_eq!(pong["ok"], "pong");

    let found = bridge.call("find_element", json!({ "label_contains": "Buy milk" }));
    assert_eq!(found["id"], 2);
    assert_eq!(found["ok"]["label"], "Buy milk");

    let missing = bridge.call("find_element", json!({ "label_contains": "nope" }));
    assert!(missing["ok"].is_null());
}

#[test]
fn subscribe_acks_and_pushes_fan_out() {
    let relay = start_relay();
    spawn_fake_app(relay.ws_addr);
    std::thread::sleep(Duration::from_millis(200));

    let mut bridge = TcpBridge::connect(relay.tcp_addr);
    let ack = bridge.call("subscribe", json!({}));
    assert_eq!(ack["ok"], "subscribed");

    // The fake app emits a changed push ~100ms after subscribe.
    let push = bridge.read_frame();
    assert_eq!(push["event"], "changed");
    assert_eq!(push["rev"], 42);
}

/// A request's `timeout_ms` sets how long the relay waits for the app, and
/// when the relay gives up its error says the APP did not answer (the relay
/// itself is fine) — robot-test retries that as "busy", and tells it apart
/// from its own read timing out. Before, the wait was a fixed 5 s and the
/// error a bare "app response timed out".
#[test]
fn a_request_sets_how_long_the_relay_waits_and_the_timeout_names_the_app() {
    let relay = start_relay();
    spawn_fake_app(relay.ws_addr);
    let mut bridge = TcpBridge::connect(relay.tcp_addr);
    eventually("the app connects", || bridge.call("ping", json!({}))["ok"] == "pong");

    let mut send = |timeout_ms: u64| {
        let line = json!({ "id": 77, "cmd": "slow", "args": {}, "timeout_ms": timeout_ms }).to_string() + "\n";
        bridge.writer.write_all(line.as_bytes()).unwrap();
        bridge.read_frame()
    };
    let resp = send(50);
    assert_eq!(resp["id"], 77);
    let err = resp["err"].as_str().unwrap_or_else(|| panic!("a timeout, got {resp}"));
    assert!(err.starts_with("app response timed out"), "{err}");
    assert!(err.contains("50 ms") && err.contains("`slow`"), "names the wait and the verb: {err}");

    // Long enough: the answer arrives (the timed-out one's late reply is
    // dropped, not delivered in its place).
    std::thread::sleep(Duration::from_millis(400));
    let resp = send(2_000);
    assert_eq!(resp, json!({ "id": 77, "ok": "done" }));
}

#[test]
fn errors_when_no_app_is_connected() {
    let relay = start_relay();
    // No app dials in.
    let mut bridge = TcpBridge::connect(relay.tcp_addr);
    let resp = bridge.call("ping", json!({}));
    assert!(
        resp.get("err").is_some(),
        "should report no-app, got: {resp}"
    );
}

#[test]
fn screenshot_response_is_saved_to_the_configured_dir() {
    // Exercise the CLI-supplied directory (e.g. a project-local path).
    let dir = std::env::temp_dir().join("relay_shot_test_dir");
    let _ = std::fs::remove_dir_all(&dir);
    let relay = robot_relay::start(robot_relay::RelayConfig {
        ws_port: 0,
        tcp_port: 0,
        register: false,
        identity: Some(robot_relay::Identity {
            name: "relayshottest".into(),
            bundle_id: None,
            project_root: None,
        }),
        screenshot_dir: Some(dir.clone()),
        ..Default::default()
    })
    .expect("relay starts");
    spawn_fake_app(relay.ws_addr);
    std::thread::sleep(Duration::from_millis(200));

    let mut bridge = TcpBridge::connect(relay.tcp_addr);
    let resp = bridge.call("screenshot", json!({}));
    let path = resp["ok"]["path"]
        .as_str()
        .expect("relay injects a `path` into the screenshot response");
    assert!(
        path.starts_with(dir.to_str().unwrap()),
        "saved into the configured dir: {path}"
    );
    assert!(path.contains("relayshottest"), "filename uses the app label: {path}");
    assert!(resp["ok"]["png_base64"].is_string(), "base64 kept for inline use");

    let bytes = std::fs::read(path).expect("the screenshot file was written");
    assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n", "saved file is the decoded PNG");
    std::fs::remove_dir_all(&dir).ok();
}

/// Regression: a web app redials the relay when its socket drops (the
/// same-origin `/__idealyst/relay` proxy goes away with a restarting app
/// server). The new session takes over while the old one may still be
/// noticing its dead socket. If the old session's teardown cleared the
/// app channel unconditionally it would unplug the NEW app: every verb
/// then fails "no app connected to the relay" with the page connected.
#[test]
fn regression_an_old_session_closing_does_not_unplug_the_redialed_app() {
    let relay = start_relay();
    // The stale session: connected, never answers, closed after the new
    // app is in.
    let (mut stale, _) = tungstenite::connect(format!("ws://{}/", relay.ws_addr)).unwrap();
    std::thread::sleep(Duration::from_millis(100));
    spawn_fake_app(relay.ws_addr);
    std::thread::sleep(Duration::from_millis(200));
    stale.close(None).unwrap();
    let _ = stale.flush();
    drop(stale);
    // Several relay poll slices: the stale session has seen the close.
    std::thread::sleep(Duration::from_millis(200));

    let mut bridge = TcpBridge::connect(relay.tcp_addr);
    let pong = bridge.call("ping", json!({}));
    assert_eq!(pong["ok"], "pong", "the redialed app still serves verbs: {pong}");
}

/// A redialed app inherits its predecessor's subscribers: it is told to
/// push, so a subscribed inspector keeps getting `changed` events.
#[test]
fn a_redialed_app_is_resubscribed_for_existing_subscribers() {
    let relay = start_relay();
    let (mut first, _) = tungstenite::connect(format!("ws://{}/", relay.ws_addr)).unwrap();
    std::thread::sleep(Duration::from_millis(100));
    let mut bridge = TcpBridge::connect(relay.tcp_addr);
    let mut line = json!({ "id": 1, "cmd": "subscribe", "args": {} }).to_string();
    line.push('\n');
    bridge.writer.write_all(line.as_bytes()).unwrap();
    assert_eq!(bridge.read_frame()["ok"], "subscribed");
    // The first app got its subscribe; it goes away.
    let _ = first.read().unwrap();
    first.close(None).unwrap();
    let _ = first.flush();
    drop(first);
    std::thread::sleep(Duration::from_millis(100));

    // The redialed app is told to subscribe (the fake app pushes rev 42
    // on its `subscribe`), and the push reaches the old subscriber.
    spawn_fake_app(relay.ws_addr);
    let push = bridge.read_frame();
    assert_eq!(push["event"], "changed", "{push}");
    assert_eq!(push["rev"], 42);
}

/// #4248: any web page can make the browser `fetch` the relay's TCP port.
/// The relay skipped the HTTP request line and headers, which are not
/// JSON, and ran the body as a verb for the page. A line that isn't JSON
/// now closes the connection, unanswered.
#[test]
fn regression_a_browser_post_to_the_bridge_is_closed_unanswered() {
    use std::io::Read;
    let relay = start_relay();
    spawn_fake_app(relay.ws_addr);
    eventually("the app connects", || relay.apps().len() == 1);
    let mut s = TcpStream::connect(relay.tcp_addr).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    s.write_all(
        b"POST / HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: text/plain\r\n\r\n\
          {\"id\":1,\"cmd\":\"ping\",\"args\":{}}\n",
    )
    .unwrap();
    let mut reply = Vec::new();
    match s.read_to_end(&mut reply) {
        // Closed: cleanly, or reset over bytes it never read.
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset => {}
        Err(e) => panic!("the relay closes the connection, not the read timeout: {e}"),
    }
    assert!(reply.is_empty(), "no reply: {:?}", String::from_utf8_lossy(&reply));
}

/// #4248: a page on another site could dial the relay's WebSocket, become
/// the default app, and read and answer every forwarded verb. It is now
/// closed with 1008 before it is an app; a page on loopback still joins.
#[test]
fn regression_a_page_from_another_origin_never_becomes_an_app() {
    use tungstenite::client::IntoClientRequest;
    use tungstenite::protocol::frame::coding::CloseCode;
    let relay = start_relay();
    let dial = |origin: &str| {
        let mut req = format!("ws://{}/", relay.ws_addr).into_client_request().unwrap();
        req.headers_mut().insert("Origin", origin.parse().unwrap());
        tungstenite::connect(req).expect("handshake").0
    };
    let mut evil = dial("https://evil.test");
    match evil.read() {
        Ok(Message::Close(Some(frame))) => {
            assert_eq!(frame.code, CloseCode::Policy);
            assert_eq!(frame.reason, robot_relay::REFUSED_REASON);
        }
        other => panic!("expected a 1008 close, got {other:?}"),
    }
    assert!(relay.apps().is_empty(), "{:?}", relay.apps());
    let mut bridge = TcpBridge::connect(relay.tcp_addr);
    let resp = bridge.call("ping", json!({}));
    assert!(resp["err"].as_str().is_some_and(|e| e.contains("no app")), "{resp}");

    let _page = dial("http://localhost:3100");
    eventually("the loopback page is an app", || relay.apps().len() == 1);
}

/// Poll `cond` until it holds or a few seconds pass; relay threads notice
/// connects and closes on their own poll slices.
fn eventually(what: &str, mut cond: impl FnMut() -> bool) {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while !cond() {
        assert!(std::time::Instant::now() < deadline, "timed out waiting for: {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// An app that only says hello (and never answers a verb).
fn dial_with_hello(relay: &robot_relay::RelayHandle, hello: Value) -> tungstenite::WebSocket<tungstenite::stream::MaybeTlsStream<TcpStream>> {
    let (mut ws, _) = tungstenite::connect(format!("ws://{}/", relay.ws_addr)).unwrap();
    ws.send(Message::Text(json!({ "hello": hello }).to_string().into())).unwrap();
    ws.flush().unwrap();
    ws
}

/// CrewForge's iOS run reported its app "busy or hung" when the app had
/// opened a PDF in Safari and iOS had suspended it. An app that says it
/// went to the background gets a timeout naming that; back in front, the
/// old wording returns.
#[test]
fn regression_a_timeout_on_a_backgrounded_app_says_it_is_in_the_background() {
    let relay = start_relay();
    let mut app = dial_with_hello(&relay, json!({ "platform": "ios" }));
    let mut bridge = TcpBridge::connect(relay.tcp_addr);
    let mut timeout_reason = || {
        let line = json!({ "id": 5, "cmd": "ping", "args": {}, "timeout_ms": 50 }).to_string() + "\n";
        bridge.writer.write_all(line.as_bytes()).unwrap();
        bridge.read_frame()["err"].as_str().unwrap_or_default().to_string()
    };
    let mut push = |visible: bool| {
        app.send(Message::Text(json!({ "event": "visibility", "visible": visible }).to_string().into())).unwrap();
        app.flush().unwrap();
    };

    push(false);
    eventually("a backgrounded timeout", || timeout_reason().contains("in the background"));
    push(true);
    eventually("the plain timeout again", || timeout_reason().contains("busy or hung"));
}

/// The dev panel's robot column is built from these: every open
/// connection is listed with what its `hello` said, the newest is the
/// active one, and the observer's latest call always equals the present.
#[test]
fn every_connected_app_is_listed_and_the_observer_sees_each_change() {
    use std::sync::{Arc, Mutex};
    let seen: Arc<Mutex<Vec<Vec<robot_relay::AppInfo>>>> = Arc::default();
    let sink = seen.clone();
    let relay = robot_relay::start(robot_relay::RelayConfig {
        register: false,
        on_apps: Some(robot_relay::OnApps(Arc::new(move |apps| sink.lock().unwrap().push(apps.to_vec())))),
        ..Default::default()
    })
    .unwrap();
    let platforms = |relay: &robot_relay::RelayHandle| {
        relay
            .apps()
            .into_iter()
            .map(|a| (a.platform, a.label, a.active))
            .collect::<Vec<_>>()
    };

    let tab = dial_with_hello(&relay, json!({ "platform": "web", "label": "Chrome 131" }));
    eventually("the tab's hello", || relay.apps().first().is_some_and(|a| a.platform.is_some()));
    let mut desktop = dial_with_hello(&relay, json!({ "platform": "macos" }));
    eventually("both apps", || relay.apps().iter().filter(|a| a.platform.is_some()).count() == 2);
    assert_eq!(
        platforms(&relay),
        vec![
            (Some("web".into()), Some("Chrome 131".into()), false),
            (Some("macos".into()), None, true),
        ],
        "both are listed; the newest is the one driven"
    );

    desktop.close(None).unwrap();
    let _ = desktop.flush();
    eventually("the desktop app's close", || relay.apps().len() == 1);
    assert_eq!(
        platforms(&relay),
        vec![(Some("web".into()), Some("Chrome 131".into()), true)],
        "the tab that is left becomes the active one"
    );
    let last = seen.lock().unwrap().last().cloned().unwrap();
    assert_eq!(last, relay.apps(), "the observer's latest call is the present");
    drop(tab);
}

/// Regression: with two apps connected (two browser tabs), the newer one
/// closing left the relay routing to nothing — every verb failed "no app
/// connected to the relay" while the older tab sat connected. Requests
/// now fall back to the newest app still connected.
#[test]
fn regression_requests_fall_back_to_an_older_app_when_the_active_one_leaves() {
    let relay = start_relay();
    spawn_fake_app(relay.ws_addr);
    eventually("the serving app", || relay.apps().len() == 1);
    // A newer app that takes over, then leaves without answering anything.
    let mut newer = dial_with_hello(&relay, json!({ "platform": "web" }));
    eventually("the newer app", || relay.apps().len() == 2);
    newer.close(None).unwrap();
    let _ = newer.flush();
    eventually("the newer app's close", || relay.apps().len() == 1);

    let mut bridge = TcpBridge::connect(relay.tcp_addr);
    let pong = bridge.call("ping", json!({}));
    assert_eq!(pong["ok"], "pong", "the older app serves verbs again: {pong}");
}

/// `--robot-port`: the TCP bridge binds the asked-for port, on the asked-for
/// interface (every interface, in a container whose port is forwarded).
#[test]
fn a_pinned_tcp_port_is_bound_on_the_asked_for_interface() {
    let free = std::net::TcpListener::bind("0.0.0.0:0").unwrap().local_addr().unwrap().port();
    let relay = robot_relay::start(robot_relay::RelayConfig {
        tcp_port: free,
        tcp_host: std::net::Ipv4Addr::UNSPECIFIED.into(),
        register: false,
        ..Default::default()
    })
    .unwrap();
    assert_eq!(relay.tcp_addr.port(), free);
    assert!(relay.tcp_addr.ip().is_unspecified(), "{}", relay.tcp_addr);
    assert!(relay.ws_addr.ip().is_loopback(), "the WebSocket side stays on loopback");
    // And it is taken: a second relay asking for it fails loudly rather
    // than quietly landing somewhere else.
    let again = robot_relay::start(robot_relay::RelayConfig {
        tcp_port: free,
        tcp_host: std::net::Ipv4Addr::UNSPECIFIED.into(),
        register: false,
        ..Default::default()
    });
    assert!(again.is_err());
}

/// The project-local registration an MCP server on the host finds a
/// container's relay by: it names the bridge port, and it goes away
/// with the relay.
#[test]
fn the_project_registration_names_the_bridge_port_and_goes_with_the_relay() {
    let dir = std::env::temp_dir().join(format!("relay_project_reg_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join(".idealyst").join("robot.json");
    let relay = robot_relay::start(robot_relay::RelayConfig {
        register: false,
        identity: Some(robot_relay::Identity {
            name: "todo".into(),
            bundle_id: None,
            project_root: Some(dir.display().to_string()),
        }),
        project_registration: Some(path.clone()),
        ..Default::default()
    })
    .unwrap();
    let body: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(body["port"], relay.tcp_addr.port());
    assert_eq!(body["name"], "todo");
    assert_eq!(body["proto"], 1);
    assert_eq!(relay.registration_files(), vec![path.clone()], "for a session that exits without dropping it");
    drop(relay);
    assert!(!path.exists(), "removed with the relay");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A relay whose registration can't be written still serves, but says so.
/// The registration error used to be discarded, so a dev session advertised
/// MCP discovery for an app no MCP server could find, and `wait_for_app`
/// ran to its timeout with nothing to explain why.
#[test]
fn regression_an_unwritable_registration_is_reported_not_swallowed() {
    let dir = std::env::temp_dir().join(format!("relay_unwritable_reg_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    // `.idealyst` is a file, so `.idealyst/robot.json` can't be created.
    std::fs::write(dir.join(".idealyst"), "not a dir").unwrap();
    let path = dir.join(".idealyst").join("robot.json");
    let relay = robot_relay::start(robot_relay::RelayConfig {
        register: false,
        identity: Some(robot_relay::Identity {
            name: "todo".into(),
            bundle_id: None,
            project_root: Some(dir.display().to_string()),
        }),
        project_registration: Some(path.clone()),
        ..Default::default()
    })
    .expect("the relay itself still starts");
    assert!(relay.registration_files().is_empty());
    let errors = relay.registration_errors();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].contains(&dir.join(".idealyst").display().to_string()), "{errors:?}");
    drop(relay);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The median round trip of `n` pings through the relay, `gap` apart.
fn median_ping(bridge: &mut TcpBridge, n: usize, gap: Duration) -> (Duration, Vec<Duration>) {
    let mut times: Vec<Duration> = (0..n)
        .map(|_| {
            std::thread::sleep(gap);
            let t = std::time::Instant::now();
            assert_eq!(bridge.call("ping", json!({}))["ok"], "pong");
            t.elapsed()
        })
        .collect();
    times.sort();
    (times[n / 2], times)
}

/// Regression (#3284): the relay sent a queued request to the app only once
/// its WebSocket read slice (20 ms) ran out, so a call made just after the
/// previous reply waited out the whole slice — a ~20 ms floor on every
/// robot call, whatever the app did. A request goes out as it is queued.
#[test]
fn regression_relay_forwards_a_request_without_waiting_out_its_read_poll() {
    let relay = start_relay();
    spawn_fake_app(relay.ws_addr);
    let mut bridge = TcpBridge::connect(relay.tcp_addr);
    eventually("the app connects", || bridge.call("ping", json!({}))["ok"] == "pong");

    // Back to back (a chain of calls), and 50 ms apart (robot-test's poll
    // between a wait's attempts). The fake app answers at once, so what is
    // left is the relay's own latency: well under a millisecond on loopback;
    // 5 ms leaves room for a loaded machine and still fails the 20 ms floor.
    for gap in [Duration::ZERO, Duration::from_millis(50)] {
        let (median, all) = median_ping(&mut bridge, 30, gap);
        eprintln!("ping through the relay, {gap:?} apart: median {median:?}");
        assert!(median < Duration::from_millis(5), "{gap:?} apart: median {median:?}, all {all:?}");
    }
}
