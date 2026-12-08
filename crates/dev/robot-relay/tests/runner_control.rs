//! The relay forwards window verbs to the `idealyst test` runner once the
//! runner said `runner_control` (`robot_relay::runner`), so a call reaches
//! the same answerer from robot-test and from the MCP. No browser: a fake
//! page dials the relay (refusing to resize or turn its own window, as a
//! web page does), and a fake runner serves the control socket's protocol
//! (one JSON line each way), recording what reached it.

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tungstenite::Message;

const PNG_PATH: &str = "/tmp/runner-shot.png";

/// A fake web page: says `hello` with a pairing nonce, answers
/// `get_viewport` with 390 × 844, refuses `set_viewport` /
/// `set_orientation` the way `robot.rs` does without a resizable window,
/// and accepts both when `resizable`.
fn spawn_page(ws_addr: SocketAddr, nonce: &'static str, resizable: bool) {
    std::thread::spawn(move || {
        let (mut ws, _) = tungstenite::connect(format!("ws://{ws_addr}/")).expect("page dials relay");
        let hello = json!({ "hello": { "platform": "web", "label": "test", "nonce": nonce } });
        ws.send(Message::Text(hello.to_string().into())).unwrap();
        ws.flush().unwrap();
        while let Ok(msg) = ws.read() {
            let Message::Text(text) = msg else { continue };
            let Ok(v) = serde_json::from_str::<Value>(text.as_str()) else { continue };
            let id = v["id"].clone();
            let reply = match v["cmd"].as_str().unwrap_or("") {
                "get_viewport" => json!({ "id": id, "ok": { "width": 390.0, "height": 844.0, "breakpoint": "xs" } }),
                "set_viewport" | "set_orientation" if resizable => json!({ "id": id, "ok": "ok" }),
                "set_viewport" => json!({ "id": id, "err": "set_viewport is unsupported on this platform" }),
                "set_orientation" => json!({ "id": id, "err": "set_orientation is unsupported on this platform" }),
                _ => json!({ "id": id, "err": "unknown" }),
            };
            ws.send(Message::Text(reply.to_string().into())).unwrap();
            ws.flush().unwrap();
        }
    });
}

/// A fake runner control socket: records each request and answers it.
/// `load_url` and `open_page` also have the "browser" boot a new page, as
/// the real runner's navigation does.
struct Runner {
    addr: SocketAddr,
    seen: Arc<Mutex<Vec<(String, Value)>>>,
}

fn spawn_runner(ws_addr: SocketAddr) -> Runner {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut line = String::new();
            BufReader::new(&stream).read_line(&mut line).unwrap();
            let req: Value = serde_json::from_str(line.trim()).unwrap();
            let (verb, args) = req.as_object().unwrap().iter().next().map(|(k, v)| (k.clone(), v.clone())).unwrap();
            log.lock().unwrap().push((verb.clone(), args.clone()));
            let reply = match verb.as_str() {
                "get_cookies" => json!({ "ok": [{ "name": "device", "value": "k1" }] }),
                "screenshot" => json!({ "ok": { "path": PNG_PATH, "width": 390, "height": 844 } }),
                "load_url" => {
                    spawn_page(ws_addr, "after-load", false);
                    json!({ "ok": { "url": "http://127.0.0.1:1/next" } })
                }
                "open_page" => {
                    spawn_page(ws_addr, "second-tab", false);
                    json!({ "ok": true })
                }
                // As strict as the real runner (`browser_verb`): whole px.
                "set_viewport" | "set_orientation" if !(args["width"].is_u64() && args["height"].is_u64()) => {
                    json!({ "err": format!("{verb} needs a positive width and height, got {args}") })
                }
                "set_viewport" if args["width"] == 1 => json!({ "err": "the browser refused 1 px" }),
                _ => json!({ "ok": true }),
            };
            writeln!(&stream, "{reply}").unwrap();
        }
    });
    Runner { addr, seen }
}

struct Bridge {
    reader: BufReader<TcpStream>,
    writer: TcpStream,
    id: u64,
}

impl Bridge {
    fn connect(addr: SocketAddr) -> Bridge {
        let s = TcpStream::connect(addr).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        Bridge { reader: BufReader::new(s.try_clone().unwrap()), writer: s, id: 1 }
    }

    fn call(&mut self, cmd: &str, args: Value) -> Value {
        self.id += 1;
        let line = json!({ "id": self.id, "cmd": cmd, "args": args, "timeout_ms": 10_000 });
        writeln!(self.writer, "{line}").unwrap();
        let mut answer = String::new();
        self.reader.read_line(&mut answer).unwrap();
        serde_json::from_str(answer.trim()).unwrap()
    }

    /// Wait until the page has said `hello` (the relay lists its platform).
    fn wait_for_page(&mut self) {
        for _ in 0..200 {
            let apps = self.call("apps", json!({}));
            if apps["ok"].as_array().is_some_and(|a| a.iter().any(|a| a["platform"] == "web")) {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("the page never said hello");
    }
}

fn relay() -> robot_relay::RelayHandle {
    robot_relay::start(robot_relay::RelayConfig { register: false, ..Default::default() }).unwrap()
}

#[test]
fn without_a_runner_the_pages_refusal_stands() {
    let relay = relay();
    spawn_page(relay.ws_addr, "n1", false);
    let mut bridge = Bridge::connect(relay.tcp_addr);
    bridge.wait_for_page();
    let r = bridge.call("set_viewport", json!({ "width": 800, "height": 600 }));
    assert!(r["err"].as_str().unwrap().contains("unsupported"), "{r}");
}

#[test]
fn regression_mcp_set_viewport_reaches_the_test_runner_on_web() {
    // Before the relay forwarded, an MCP `viewport` on an `idealyst test`
    // web run got the page's refusal; only robot-test knew the runner.
    let relay = relay();
    spawn_page(relay.ws_addr, "n1", false);
    let runner = spawn_runner(relay.ws_addr);
    let mut bridge = Bridge::connect(relay.tcp_addr);
    bridge.wait_for_page();
    let told = bridge.call("runner_control", json!({ "addr": runner.addr.to_string(), "engine": "chromium" }));
    assert_eq!(told["ok"], true, "{told}");

    // Floats, as robot-test and the MCP send them.
    let r = bridge.call("set_viewport", json!({ "width": 800.0, "height": 600.0 }));
    assert_eq!(r["ok"], "ok", "{r}");
    let r = bridge.call("set_orientation", json!({ "orientation": "landscape" }));
    assert_eq!(r["ok"], "ok", "{r}");
    assert_eq!(
        *runner.seen.lock().unwrap(),
        vec![
            ("set_viewport".to_string(), json!({ "width": 800, "height": 600 })),
            // The page's 390 × 844, turned.
            ("set_orientation".to_string(), json!({ "width": 844, "height": 390, "orientation": "landscape" })),
        ]
    );

    // The runner's refusal names both sides.
    let r = bridge.call("set_viewport", json!({ "width": 1, "height": 1 }));
    let err = r["err"].as_str().unwrap();
    assert!(err.contains("unsupported") && err.contains("refused 1 px"), "{err}");

    // Chromium: the relay's own DevTools serves the browser verbs, so they
    // never reach the runner (and fail here: no CDP in this relay).
    let r = bridge.call("get_cookies", json!({}));
    assert!(r["err"].as_str().unwrap().contains("CDP"), "{r}");
    assert_eq!(runner.seen.lock().unwrap().len(), 3);

    // `{addr: null}` forgets it.
    bridge.call("runner_control", json!({ "addr": null }));
    let r = bridge.call("set_viewport", json!({ "width": 800, "height": 600 }));
    assert!(r["err"].as_str().unwrap().contains("unsupported"), "{r}");
}

#[test]
fn an_app_that_resizes_itself_is_never_sent_to_the_runner() {
    let relay = relay();
    spawn_page(relay.ws_addr, "n1", true);
    let runner = spawn_runner(relay.ws_addr);
    let mut bridge = Bridge::connect(relay.tcp_addr);
    bridge.wait_for_page();
    bridge.call("runner_control", json!({ "addr": runner.addr.to_string() }));
    assert_eq!(bridge.call("set_viewport", json!({ "width": 800, "height": 600 }))["ok"], "ok");
    assert!(runner.seen.lock().unwrap().is_empty());
}

#[test]
fn a_firefox_or_webkit_page_gets_its_browser_verbs_from_the_runner() {
    for engine in ["firefox", "webkit"] {
        let relay = relay();
        spawn_page(relay.ws_addr, "n1", false);
        let runner = spawn_runner(relay.ws_addr);
        let mut bridge = Bridge::connect(relay.tcp_addr);
        bridge.wait_for_page();
        bridge.call("runner_control", json!({ "addr": runner.addr.to_string(), "engine": engine }));

        assert_eq!(bridge.call("set_cookie", json!({ "name": "device", "value": "k1" }))["ok"], true);
        assert_eq!(bridge.call("get_cookies", json!({}))["ok"], json!([{ "name": "device", "value": "k1" }]));
        assert_eq!(bridge.call("clear_cookies", json!({ "name": "device" }))["ok"], true);
        let shot = bridge.call("screenshot", json!({}));
        assert_eq!(shot["ok"]["path"], PNG_PATH, "{shot}");
        // `load_url` answers once the page the navigation booted said hello.
        let loaded = bridge.call("load_url", json!({ "url": "/next" }));
        assert_eq!(loaded["ok"]["url"], "http://127.0.0.1:1/next", "{loaded}");
        // `open_page`'s tab joins as a secondary app, never the default.
        let opened = bridge.call("open_page", json!({ "url": "/other", "isolated": true }));
        let id = opened["ok"]["app"].as_u64().unwrap_or_else(|| panic!("{engine}: {opened}"));
        let apps = bridge.call("apps", json!({}));
        let tab = apps["ok"].as_array().unwrap().iter().find(|a| a["id"] == id).unwrap().clone();
        assert_eq!(tab["active"], false, "{engine}: {apps}");

        let verbs: Vec<String> = runner.seen.lock().unwrap().iter().map(|(v, _)| v.clone()).collect();
        assert_eq!(
            verbs,
            ["set_cookie", "get_cookies", "clear_cookies", "screenshot", "load_url", "open_page"],
            "{engine}"
        );
        let (_, open_args) = runner.seen.lock().unwrap()[5].clone();
        assert_eq!(open_args, json!({ "url": "/other", "isolated": true }));
    }
}

#[test]
fn a_runner_that_is_gone_says_so_beside_the_pages_refusal() {
    let relay = relay();
    spawn_page(relay.ws_addr, "n1", false);
    // A port nothing listens on.
    let dead = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
    let mut bridge = Bridge::connect(relay.tcp_addr);
    bridge.wait_for_page();
    bridge.call("runner_control", json!({ "addr": dead.to_string() }));
    let r = bridge.call("set_viewport", json!({ "width": 800, "height": 600 }));
    let err = r["err"].as_str().unwrap();
    assert!(err.contains("unsupported") && err.contains("control socket"), "{err}");
}
